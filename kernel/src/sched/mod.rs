pub mod context;
pub mod fd;
pub mod process;
pub mod round_robin;
pub mod traits;
pub mod user;

pub use fd::FdTable;
pub use traits::{Scheduler, TaskId};

use core::sync::atomic::{AtomicBool, Ordering};

use abi::{Errno, Signal};

use crate::arch::cpu::{InterruptGuard, halt};
use crate::arch::paging::load_page_tables;
use crate::arch::syscall::set_syscall_stack;
use crate::fs::vfs;
use crate::ipc::pipe::pipe_close;
use crate::println;
use crate::sync::{IrqSpinlock, Once};
use context::yield_now;
use fd::FdKind;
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
    println!("[sched] round-robin scheduler initialized");
}

pub fn spawn(name: &'static str, entry_fn: fn() -> !) -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    let mut guard = sched.lock();
    let id = guard.alloc_id();
    let task = Task::new(id, name, entry_fn)?;
    println!("[sched] spawned task {:?} '{}'", id, name);
    guard.add_task(task);
    Some(id)
}

/// Spawn a user-mode process from an ELF binary.
pub fn spawn_user_from_elf(elf_data: &[u8]) -> Option<TaskId> {
    let sched = SCHEDULER.get()?;
    let mut guard = sched.lock();
    let id = guard.alloc_id();
    let task = user::create_user_task_from_elf(id, "user_init", elf_data)?;
    println!("[sched] spawned user task {:?} '{}'", id, task.name);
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

/// End the current task and leave `wait_status` for its parent.
pub fn exit_current(wait_status: i32) -> ! {
    // The task has to be alive for this, because it can be preempted here.
    close_all_files();

    switch_task(|sched| {
        sched.end_current(wait_status);
        true
    });
    // The idle task is always ready to take over, so this is never reached.
    halt()
}

/// Close every file the current task has open.
fn close_all_files() {
    let open_files = with_current_fd_table(|table| Ok(table.drain_all())).unwrap_or_default();
    // Closing a pipe wakes tasks, which needs the scheduler lock to be free.
    for file in open_files {
        match file {
            FdKind::Pipe(handle) => pipe_close(handle),
            FdKind::Vfs(handle) => {
                let _ = vfs::close(handle);
            }
        }
    }
}

/// Block until a child exits, then return `(child_pid, wait_status)`.
///
/// If `child_pid` is `u64::MAX`, waits for any child.
/// Returns `Err(NoChildren)` if the caller has no children.
pub fn wait_for_child(child_pid: u64) -> Result<(u64, i32), Errno> {
    loop {
        if let Some(outcome) = poll_or_block(|sched| sched.poll_child(child_pid))? {
            return outcome;
        }
    }
}

/// Block the current task until it is woken, but only if `should_block`
/// returns true. The caller has to check again what it is waiting for.
///
/// Returns `Err(Interrupted)` instead of blocking if a signal is waiting, so a
/// task that a signal wakes finds out when it tries to block again.
pub fn block_current_if_interruptible(should_block: impl FnOnce() -> bool) -> Result<(), Errno> {
    poll_or_block(|_| (!should_block()).then_some(())).map(|_| ())
}

/// Return what `poll` finds. If that is nothing, block until the current task
/// is woken, or return `Err(Interrupted)` if a signal is waiting.
///
/// All of this happens with the scheduler locked and interrupts off, so
/// neither a wake-up nor a signal can slip in before the task is blocked.
fn poll_or_block<T>(
    poll: impl FnOnce(&mut RoundRobinScheduler) -> Option<T>,
) -> Result<Option<T>, Errno> {
    let mut outcome = Ok(None);
    switch_task(|sched| {
        let found = poll(sched);
        if found.is_none() && !sched.current_has_signal() {
            sched.block_current();
            return true;
        }
        outcome = found.map(Some).ok_or(Errno::Interrupted);
        false
    });
    outcome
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

/// Send a signal to a process. Returns false if there is no such process.
pub fn send_signal_to(tid: TaskId, signal: Signal) -> bool {
    let posted = with_scheduler(|sched| sched.send_signal(tid, signal)).unwrap_or(false);
    if posted {
        NEED_RESCHED.store(true, Ordering::Release);
    }
    posted
}

/// Send the current process a signal that it cannot ignore or put off, because
/// the instruction it is at cannot be completed.
pub fn force_signal(signal: Signal) {
    let _ = with_current_task(|task| {
        if let Some(signals) = task.signals.as_mut() {
            signals.force(signal);
        }
        Ok(())
    });
}

/// Send a signal to the current process. Returns `Err(Interrupted)` if the
/// process has to act on it now, which it does when its system call ends.
pub fn signal_current(signal: Signal) -> Result<(), Errno> {
    with_current_task(|task| {
        let signals = task.signals.as_mut().ok_or(Errno::InvalidArgument)?;
        signals.post(signal);
        if signals.has_deliverable() {
            return Err(Errno::Interrupted);
        }
        Ok(())
    })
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
    set_syscall_stack(switch.new_kstack_top);
    // SAFETY: the tables belong to the incoming task, which is alive, or are
    // the kernel's own. Both map the kernel.
    unsafe { load_page_tables(switch.new_cr3) };
}
