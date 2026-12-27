pub mod context;
pub mod fd;
pub mod process;
pub mod round_robin;
pub mod thread;
pub mod traits;
pub mod user;

pub use fd::FdTable;
pub use traits::{Scheduler, TaskId};

use core::sync::atomic::{AtomicBool, Ordering};

use abi::Errno;

use crate::sync::{InterruptGuard, IrqSpinlock, Once};
use context::yield_now;
use process::Task;
use round_robin::{PendingSwitch, RoundRobinScheduler};

static SCHEDULER: Once<IrqSpinlock<RoundRobinScheduler>> = Once::new();

/// Run a closure with the scheduler lock held (used by fork which needs
/// direct access to the current task's fields).
pub fn with_scheduler<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut RoundRobinScheduler) -> R,
{
    let sched = SCHEDULER.get()?;
    Some(f(&mut sched.lock()))
}

/// Set by the timer IRQ when the current timeslice expires.
/// Cleared and acted on by `check_resched` at the `isr_common` exit.
pub static NEED_RESCHED: AtomicBool = AtomicBool::new(false);

pub fn init() {
    let _ = SCHEDULER.call_once(|| IrqSpinlock::new(RoundRobinScheduler::new()));
    crate::println!("[sched] round-robin scheduler initialized");
}

pub fn spawn(name: &'static str, entry_fn: fn() -> !) -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    let mut guard = sched.lock();
    let id = guard.alloc_id();
    let task = Task::new(id, name, entry_fn)?;
    crate::println!("[sched] spawned task {:?} '{}'", id, name);
    guard.add_task(task);
    Some(id)
}

/// Spawn a user-mode process from an ELF binary.
#[cfg(target_arch = "x86_64")]
pub fn spawn_user_from_elf(elf_data: &[u8]) -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    let mut guard = sched.lock();
    let id = guard.alloc_id();
    let task = user::create_user_task_from_elf(id, "user_init", elf_data)?;
    crate::println!("[sched] spawned user task {:?} '{}'", id, task.name);
    guard.add_task(task);
    Some(id)
}

/// Run a closure with mutable access to the current task's file descriptor table.
///
/// The scheduler lock is held for the duration of the closure. The closure
/// must NOT call back into the scheduler (no blocking, yielding, etc.).
pub fn with_current_fd_table<F, R>(f: F) -> Result<R, Errno>
where
    F: FnOnce(&mut FdTable) -> Result<R, Errno>,
{
    let sched = SCHEDULER.get().ok_or(Errno::Io)?;
    let mut guard = sched.lock();
    let fdt = guard.current_fd_table().ok_or(Errno::InvalidArgument)?;
    f(fdt)
}

/// Called from the timer IRQ handler each tick.
pub fn timer_tick() {
    let Some(sched) = SCHEDULER.get() else {
        return;
    };
    if sched.lock().tick_check() {
        NEED_RESCHED.store(true, Ordering::Release);
    }
}

/// Pick the task to resume at the end of an interrupt.
///
/// Called by `isr_common` with interrupts off and `interrupted_rsp` pointing
/// at the `InterruptFrame` on the current kernel stack. Returns the RSP of the
/// frame to resume, which is the same one unless another task takes over.
pub extern "C" fn check_resched(interrupted_rsp: u64) -> u64 {
    if !NEED_RESCHED.swap(false, Ordering::AcqRel) {
        return interrupted_rsp;
    }
    let Some(switch) = SCHEDULER
        .get()
        .and_then(|sched| sched.lock().switch_to_next())
    else {
        return interrupted_rsp;
    };
    // SAFETY: interrupts are off, so the task has not moved since it was queued.
    unsafe { switch.old_rsp_ptr.write(interrupted_rsp) };
    activate_task(&switch);
    switch.new_rsp
}

/// Switch to the next ready task, unless `prepare` returns false. Returns once
/// the current task is scheduled again.
fn switch_task(prepare: impl FnOnce(&mut RoundRobinScheduler) -> bool) {
    // An interrupt after the scheduler moves on, but before the CPU does, would
    // save this stack as the next task's.
    let _interrupts_off = InterruptGuard::new();
    let Some(sched) = SCHEDULER.get() else {
        return;
    };
    let mut guard = sched.lock();
    if !prepare(&mut guard) {
        return;
    }
    let switch = guard.switch_to_next();
    drop(guard);

    if let Some(switch) = switch {
        activate_task(&switch);
        // SAFETY: interrupts are off, so the task has not moved since it was
        // queued, and `new_rsp` is the frame that the next task stopped at.
        unsafe { yield_now(switch.old_rsp_ptr, switch.new_rsp) };
    }
}

/// The TaskId of the first user process (init). Orphaned children are
/// reparented here.
const INIT_TASK_ID: TaskId = TaskId(2);

/// TaskId of the currently running task.
pub fn current_task_id() -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    sched.lock().current_id()
}

/// Run a closure with mutable access to the current task.
///
/// The scheduler lock is held for the duration of the closure.
pub fn with_current_task<F, R>(f: F) -> Result<R, Errno>
where
    F: FnOnce(&mut process::Task) -> Result<R, Errno>,
{
    let sched = SCHEDULER.get().ok_or(Errno::Io)?;
    let mut guard = sched.lock();
    let task = guard.current_task_mut().ok_or(Errno::InvalidArgument)?;
    f(task)
}

/// Add a pre-built Task to the scheduler queue (used by fork).
pub fn add_task(task: Task) {
    if let Some(sched) = SCHEDULER.get() {
        sched.lock().add_task(task);
    }
}

/// Allocate a new TaskId.
pub fn alloc_id() -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    Some(sched.lock().alloc_id())
}

/// Mark the current task as Dead with the given exit code and yield.
///
/// Encodes the exit code as a standard Unix wait status `(code & 0xFF) << 8`,
/// drains file descriptors (so pipe refcounts are decremented while we can
/// still safely call into the pipe subsystem), reparents children to init,
/// wakes the parent if blocked, then yields.  Does not return.
pub fn exit_current_with_code(code: i32) -> ! {
    use crate::sched::fd::FdKind;

    /// Standard Unix encoding: normal exit status = `(code & 0xFF) << 8`.
    const EXIT_STATUS_SHIFT: i32 = 8;
    const EXIT_CODE_MASK: i32 = 0xFF;

    let status = (code & EXIT_CODE_MASK) << EXIT_STATUS_SHIFT;

    // Phase 1: Under the scheduler lock, drain all fds and mark the task Dead.
    let fds_to_close = {
        // Panic is acceptable: this is only called after scheduler init.
        #[allow(clippy::expect_used)]
        let sched = SCHEDULER.get().expect("scheduler not init");
        let mut guard = sched.lock();

        // Drain all open fds so we can close them outside the lock.
        let fds = guard
            .current_task_mut()
            .and_then(|t| t.fd_table.as_mut())
            .map(fd::FdTable::drain_all)
            .unwrap_or_default();

        // Record exit status.
        guard.kill_current_with_status(status);

        // Reparent all children to init.
        if let Some(my_id) = guard.current_id() {
            guard.reparent_children(my_id, INIT_TASK_ID);
        }

        // Send SIGCHLD to the parent and wake it.
        if let Some(parent_id) = guard.current_parent() {
            let _ = crate::ipc::signal::send_signal_locked(
                &mut guard,
                parent_id,
                crate::ipc::signal::SIGCHLD,
            );
            let _ = guard.wake_task(parent_id);
        }

        fds
    };
    // Scheduler lock is dropped.

    // Phase 2: Close each fd outside the scheduler lock. Pipe closes may
    // wake blocked readers/writers (which acquires the scheduler lock).
    for kind in fds_to_close {
        match kind {
            FdKind::Pipe(h) => crate::ipc::pipe::pipe_close(h),
            FdKind::Vfs(h) => {
                let _ = crate::fs::vfs::close(h);
            }
        }
    }

    yield_cpu();
    loop {
        crate::arch::halt_once();
    }
}

/// Block until a child exits, then return `(child_pid, wait_status)`.
///
/// If `child_pid` is `u64::MAX`, waits for any child.
/// Returns `Err(NoChildren)` if the caller has no children.
pub fn wait_for_child(child_pid: u64) -> Result<(u64, i32), Errno> {
    loop {
        let mut outcome = None;
        switch_task(|sched| {
            outcome = sched.poll_child(child_pid);
            let is_waiting = outcome.is_none();
            if is_waiting {
                sched.block_current();
            }
            is_waiting
        });
        if let Some(outcome) = outcome {
            return outcome;
        }
        if has_pending_signal() {
            return Err(Errno::Interrupted);
        }
    }
}

/// Whether a signal is waiting to be delivered to the current task.
fn has_pending_signal() -> bool {
    with_scheduler(crate::ipc::signal::has_pending_signal_locked).unwrap_or(false)
}

/// Block the current task until it is woken, but only if `should_block`
/// returns true. Returns `Err(Interrupted)` if a signal woke it.
///
/// The condition is checked with the scheduler locked and interrupts off, so
/// an event cannot arrive between the check and the task being marked Blocked.
pub fn block_current_if_interruptible(should_block: impl FnOnce() -> bool) -> Result<(), Errno> {
    let mut has_blocked = false;
    switch_task(|sched| {
        has_blocked = should_block();
        if has_blocked {
            sched.block_current();
        }
        has_blocked
    });
    if has_blocked && has_pending_signal() {
        return Err(Errno::Interrupted);
    }
    Ok(())
}

/// Wake the specific task blocked on serial read. Called from the serial
/// RX and keyboard IRQ handlers.
///
/// Also sets NEED_RESCHED so that `check_resched` switches to the woken
/// task on the very next interrupt return, rather than waiting for a timer tick.
pub fn wake_serial_reader(tid: u64) {
    let Some(sched) = SCHEDULER.get() else {
        return;
    };
    if sched.lock().wake_task(TaskId(tid)) {
        NEED_RESCHED.store(true, Ordering::Release);
    }
}

/// Send a signal to a task by ID. Returns true if the signal was posted.
///
/// Acquires the scheduler lock internally. If the target task is blocked
/// and the signal is not blocked, the task is woken.
pub fn send_signal_to(tid: TaskId, sig: u8) -> bool {
    let Some(sched) = SCHEDULER.get() else {
        return false;
    };
    let mut guard = sched.lock();
    let posted = crate::ipc::signal::send_signal_locked(&mut guard, tid, sig);
    if posted {
        NEED_RESCHED.store(true, Ordering::Release);
    }
    posted
}

/// Wake a task blocked on a pipe read or write. Called from `pipe_close`,
/// `pipe_read`, and `pipe_write` after releasing the PIPES lock.
pub fn wake_pipe_task(tid: u64) {
    let Some(sched) = SCHEDULER.get() else {
        return;
    };
    if sched.lock().wake_task(TaskId(tid)) {
        NEED_RESCHED.store(true, Ordering::Release);
    }
}

/// Cooperatively yield the CPU.
pub fn yield_cpu() {
    switch_task(|_| true);
}

/// Point the CPU at the incoming task's kernel stack and address space.
///
/// Must be called with interrupts off, right before resuming the task.
fn activate_task(switch: &PendingSwitch) {
    crate::arch::set_syscall_stack(switch.new_kstack_top);

    if switch.new_cr3 != 0 {
        unsafe {
            core::arch::asm!("mov cr3, {}", in(reg) switch.new_cr3, options(nostack));
        }
    }
}
