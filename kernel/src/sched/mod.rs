//! Sharing the CPU between tasks.

mod children;
mod scheduler;
mod shortage;
mod slot;
pub mod stack;
mod task;
mod wait_queue;

use core::sync::atomic::{AtomicBool, Ordering};

use abi::{Errno, Signal, WaitStatus};

use crate::arch::context::suspend;
use crate::arch::cpu::{InterruptGuard, halt, wait_for_interrupt};
use crate::arch::trap_frame::TrapFrame;
use crate::process::{Process, ProcessGroup};
use crate::sync::IrqSpinlock;
use scheduler::Scheduler;
use task::{Task, TaskBody};

pub use children::{Child, wait_for_child};
pub use scheduler::Leave;
pub use shortage::end_largest_process;
pub use task::TaskId;
pub use wait_queue::WaitQueue;

static SCHEDULER: IrqSpinlock<Scheduler> = IrqSpinlock::new(Scheduler::new());

/// Whether another task should have the CPU once the running interrupt ends.
static IS_SWITCH_DUE: AtomicBool = AtomicBool::new(false);

fn request_switch() {
    IS_SWITCH_DUE.store(true, Ordering::Release);
}

/// Let the tasks run. The boot code ends here and becomes the idle loop, which
/// pauses the CPU whenever no task can run.
pub fn run_tasks() -> ! {
    request_switch();
    loop {
        wait_for_interrupt();
    }
}

/// Let a new process run, starting with the registers in `first_frame`.
pub fn spawn(process: Process, first_frame: TrapFrame) -> Result<TaskId, Errno> {
    let task = Task::new(process, first_frame)?;
    let id = task.body().id;
    // Dropping a task closes files, so the scheduler must be unlocked by then.
    let added = SCHEDULER.lock().add(task);
    added.map(|()| id).map_err(|_task| Errno::NoMemory)
}

/// Count a timer tick.
pub fn timer_tick() {
    if SCHEDULER.lock().tick() {
        request_switch();
    }
}

/// Pick the task to resume at the end of an interrupt.
///
/// Called by `isr_common` with interrupts off and `interrupted_rsp` pointing
/// at the `TrapFrame` on the current kernel stack. Returns the RSP of the
/// frame to resume, which is the same one unless another task takes over.
pub extern "C" fn check_resched(interrupted_rsp: u64) -> u64 {
    if IS_SWITCH_DUE.swap(false, Ordering::AcqRel) {
        SCHEDULER.lock().switch(interrupted_rsp)
    } else {
        interrupted_rsp
    }
}

/// Give up the CPU. Returns once the current task runs again.
fn leave_current(reason: Leave) {
    // An interrupt after the scheduler moves on, but before the CPU does, would
    // save this stack as the next task's.
    let _interrupts_off = InterruptGuard::new();
    // SAFETY: interrupts are off.
    unsafe { suspend(&raw const reason) };
}

/// Pick the task to resume after the current one, which stopped at `rsp`.
/// Called by `suspend`. Returns the RSP of the frame to resume.
pub extern "C" fn switch_from_current(reason: &Leave, rsp: u64) -> u64 {
    SCHEDULER.lock().leave_current(*reason, rsp)
}

/// ID of the current task.
pub fn current_task_id() -> Result<TaskId, Errno> {
    with_current_task(|task| Ok(task.id))
}

/// Run a closure with mutable access to the current task.
///
/// The scheduler lock is held for the duration of the closure.
pub fn with_current_task<F, R>(f: F) -> Result<R, Errno>
where
    F: FnOnce(&mut TaskBody) -> Result<R, Errno>,
{
    let mut scheduler = SCHEDULER.lock();
    f(scheduler.current().ok_or(Errno::Io)?)
}

/// End the current task and leave `status` for its parent.
pub fn end_current(status: WaitStatus) -> ! {
    leave_current(Leave::End(status));
    // An ended task is never resumed, so this is never reached.
    halt()
}

/// Send a signal to a process. Returns false if there is no such process.
pub fn send_signal_to(id: TaskId, signal: Signal) -> bool {
    let is_sent = SCHEDULER.lock().send_signal(id, signal);
    switch_if(is_sent)
}

/// Send a signal to each process of a group. Returns false if it has none.
pub fn send_signal_to_group(group: ProcessGroup, signal: Signal) -> bool {
    let is_sent = SCHEDULER.lock().send_signal_to_group(group, signal);
    switch_if(is_sent)
}

/// Let the tasks that a signal went to have a turn soon. Returns `is_sent`.
fn switch_if(is_sent: bool) -> bool {
    if is_sent {
        request_switch();
    }
    is_sent
}

/// Move the current process or a child of it to another group.
pub fn set_group(id: TaskId, group: ProcessGroup) -> Result<(), Errno> {
    SCHEDULER.lock().set_group(id, group)
}

/// Whether any process of a group has not ended.
pub fn has_members(group: ProcessGroup) -> bool {
    let mut scheduler = SCHEDULER.lock();
    scheduler.tasks().any(|task| task.process.group == group)
}
