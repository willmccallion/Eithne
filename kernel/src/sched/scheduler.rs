//! Which task runs, and which ones wait for what.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use abi::Signal;

use super::children::Zombie;
use super::stack::TaskStack;
use super::task::{Blocked, Ended, Ready, Running, Task, TaskBody, TaskId};
use super::wait_queue::WaitQueueId;
use crate::arch::paging::{kernel_cr3, load_page_tables};
use crate::arch::trap_frame::TrapFrame;
use crate::process::Process;

/// The first process. Children whose parent ends are handed to it.
pub const FIRST_TASK: TaskId = TaskId(1);

/// Why a task gives up the CPU.
#[derive(Clone, Copy)]
#[repr(C)]
pub enum Leave {
    /// It waits in a queue.
    Block(WaitQueueId),
    /// It never runs again.
    End,
}

/// Lets the ready tasks take turns.
///
/// Its methods that change the current task return the RSP to resume from. The
/// CPU still uses the old task's stack then, so interrupts must stay off until
/// it has switched.
pub struct Scheduler {
    /// `None` while the idle loop runs.
    current: Option<Task<Running>>,
    ready: VecDeque<Task<Ready>>,
    blocked: Vec<Task<Blocked>>,
    /// The task that ended last. A later task frees it: at the next switch, or
    /// before that when its parent collects a child.
    pub(super) ended: Option<Task<Ended>>,
    pub(super) zombies: Vec<Zombie>,
    /// Where the idle loop stopped.
    idle_rsp: u64,
    next_id: TaskId,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            current: None,
            ready: VecDeque::new(),
            blocked: Vec::new(),
            ended: None,
            zombies: Vec::new(),
            idle_rsp: 0,
            next_id: FIRST_TASK,
        }
    }

    pub fn add(&mut self, process: Process, stack: TaskStack, first_frame: TrapFrame) -> TaskId {
        let id = self.next_id;
        self.next_id = TaskId(id.0 + 1);
        self.ready
            .push_back(Task::new(id, process, stack, first_frame));
        id
    }

    /// Count a timer tick. Returns whether another task should have a turn.
    pub fn tick(&mut self) -> bool {
        self.current.as_mut().is_some_and(Task::tick)
    }

    /// Give the next ready task a turn. What ran until now goes on at `rsp`,
    /// right away if nothing else is ready.
    pub fn switch(&mut self, rsp: u64) -> u64 {
        self.ended = None;
        let Some(next) = self.ready.pop_front() else {
            return rsp;
        };
        match self.current.take() {
            Some(task) => self.ready.push_back(task.preempt(rsp)),
            None => self.idle_rsp = rsp,
        }
        self.run(next)
    }

    /// Take the CPU from the current task, which stopped at `rsp`.
    pub fn leave_current(&mut self, reason: Leave, rsp: u64) -> u64 {
        self.ended = None;
        match (self.current.take(), reason) {
            (Some(task), Leave::Block(queue)) => self.blocked.push(task.block(rsp, queue)),
            (Some(task), Leave::End) => self.ended = Some(task.end()),
            (None, _) => self.idle_rsp = rsp,
        }
        match self.ready.pop_front() {
            Some(next) => self.run(next),
            None => self.idle(),
        }
    }

    fn run(&mut self, next: Task<Ready>) -> u64 {
        let (task, rsp) = next.run();
        self.current = Some(task);
        rsp
    }

    fn idle(&self) -> u64 {
        // SAFETY: these tables are never freed.
        unsafe { load_page_tables(kernel_cr3()) };
        self.idle_rsp
    }

    pub fn current(&mut self) -> Option<&mut TaskBody> {
        self.current.as_mut().map(Task::body_mut)
    }

    /// Whether a signal is waiting for the current task to act on it.
    pub fn current_has_signal(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|task| task.body().process.signals.has_deliverable())
    }

    /// Every task that has not ended.
    pub(super) fn tasks(&mut self) -> impl Iterator<Item = &mut TaskBody> {
        let current = self.current.iter_mut().map(Task::body_mut);
        let ready = self.ready.iter_mut().map(Task::body_mut);
        let blocked = self.blocked.iter_mut().map(Task::body_mut);
        current.chain(ready).chain(blocked)
    }

    /// Post a signal to a task, waking it if it is blocked in a system call
    /// that the signal interrupts. Returns false if there is no such task.
    pub fn send_signal(&mut self, id: TaskId, signal: Signal) -> bool {
        let Some(task) = self.tasks().find(|task| task.id == id) else {
            return false;
        };
        let signals = &mut task.process.signals;
        signals.post(signal);
        if signals.has_deliverable() {
            let _ = self.wake(|task| task.body().id == id);
        }
        true
    }

    /// Wake the tasks that wait in `queue`. Returns whether there were any.
    pub fn wake_queue(&mut self, queue: WaitQueueId) -> bool {
        self.wake(|task| task.waits_in(queue))
    }

    fn wake(&mut self, should_wake: impl Fn(&Task<Blocked>) -> bool) -> bool {
        let ready_before = self.ready.len();
        let woken = self.blocked.extract_if(.., |task| should_wake(task));
        self.ready.extend(woken.map(Task::wake));
        self.ready.len() > ready_before
    }
}
