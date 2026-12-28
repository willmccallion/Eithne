//! Which task runs, and which ones wait for what.

use alloc::vec::Vec;

use abi::{Errno, Signal, WaitStatus};
use kernel_core::fallible::try_push;

use super::slot::Slot;
use super::task::{Blocked, Ended, Ready, Running, Task, TaskBody, TaskId};
use super::wait_queue::WaitQueueId;
use crate::arch::paging::{kernel_cr3, load_page_tables};
use crate::process::ProcessGroup;

/// Why a task gives up the CPU.
#[derive(Clone, Copy)]
#[repr(C)]
pub enum Leave {
    /// It waits in a queue.
    Block(WaitQueueId),
    /// It never runs again.
    End(WaitStatus),
}

/// Lets the ready tasks take turns.
///
/// Its methods that change the current task return the RSP to resume from. The
/// CPU still uses the old task's stack then, so interrupts must stay off until
/// it has switched.
pub struct Scheduler {
    pub(super) slots: Vec<Slot>,
    /// The slot whose turn it is. No task is running there while the idle loop
    /// has the CPU.
    pub(super) turn: usize,
    /// The task that ended last. A later task frees it: at the next switch, or
    /// before that when its parent collects a child.
    pub(super) ended: Option<Task<Ended>>,
    /// Where the idle loop stopped.
    idle_rsp: u64,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            turn: 0,
            ended: None,
            idle_rsp: 0,
        }
    }

    /// Give a new task a slot, or else hand it back.
    pub fn add(&mut self, task: Task<Ready>) -> Result<(), Task<Ready>> {
        match self.free_slot() {
            Ok(slot) => {
                *slot = Slot::Ready(task);
                Ok(())
            }
            Err(_) => Err(task),
        }
    }

    fn free_slot(&mut self) -> Result<&mut Slot, Errno> {
        let free = self
            .slots
            .iter()
            .position(|slot| matches!(slot, Slot::Free));
        let index = free.unwrap_or(self.slots.len());
        if free.is_none() {
            try_push(&mut self.slots, Slot::Free)?;
        }
        Ok(&mut self.slots[index])
    }

    /// Count a timer tick. Returns whether another task should have a turn.
    pub fn tick(&mut self) -> bool {
        match self.slots.get_mut(self.turn) {
            Some(Slot::Running(task)) => task.tick(),
            _ => false,
        }
    }

    /// Give the next ready task a turn. What ran until now goes on at `rsp`,
    /// right away if nothing else is ready.
    pub fn switch(&mut self, rsp: u64) -> u64 {
        self.ended = None;
        let Some((turn, next)) = self.take_next() else {
            return rsp;
        };
        match self.take_current() {
            Some(task) => self.slots[self.turn] = Slot::Ready(task.preempt(rsp)),
            None => self.idle_rsp = rsp,
        }
        self.run(turn, next)
    }

    /// Take the CPU from the current task, which stopped at `rsp`.
    pub fn leave_current(&mut self, reason: Leave, rsp: u64) -> u64 {
        self.ended = None;
        match (self.take_current(), reason) {
            (Some(task), Leave::Block(queue)) => {
                self.slots[self.turn] = Slot::Blocked(task.block(rsp, queue));
            }
            (Some(task), Leave::End(status)) => self.end(task, status),
            (None, _) => self.idle_rsp = rsp,
        }
        match self.take_next() {
            Some((turn, next)) => self.run(turn, next),
            None => self.idle(),
        }
    }

    fn take_current(&mut self) -> Option<Task<Running>> {
        self.slots.get_mut(self.turn)?.take_running()
    }

    /// The first ready task after the slot whose turn it is, with its own slot.
    fn take_next(&mut self) -> Option<(usize, Task<Ready>)> {
        let count = self.slots.len();
        (1..=count)
            .map(|step| (self.turn + step) % count)
            .find_map(|index| Some((index, self.slots[index].take_ready()?)))
    }

    fn run(&mut self, turn: usize, next: Task<Ready>) -> u64 {
        let (task, rsp) = next.run();
        self.slots[turn] = Slot::Running(task);
        self.turn = turn;
        rsp
    }

    fn idle(&self) -> u64 {
        // SAFETY: these tables are never freed.
        unsafe { load_page_tables(kernel_cr3()) };
        self.idle_rsp
    }

    pub fn current(&mut self) -> Option<&mut TaskBody> {
        match self.slots.get_mut(self.turn) {
            Some(Slot::Running(task)) => Some(task.body_mut()),
            _ => None,
        }
    }

    /// Whether a signal is waiting for the current task to act on it.
    pub fn current_has_signal(&mut self) -> bool {
        self.current()
            .is_some_and(|task| task.process.signals.has_deliverable())
    }

    /// Every task that has not ended.
    pub(super) fn tasks(&mut self) -> impl Iterator<Item = &mut TaskBody> {
        self.slots.iter_mut().filter_map(Slot::task_mut)
    }

    /// Post a signal to a task. Returns false if there is no such task.
    pub fn send_signal(&mut self, id: TaskId, signal: Signal) -> bool {
        self.send_signal_if(|task| task.id == id, signal)
    }

    /// Post a signal to each task of a group. Returns false if it has none. The
    /// first process never gets such a signal, as it looks after all others.
    pub fn send_signal_to_group(&mut self, group: ProcessGroup, signal: Signal) -> bool {
        self.send_signal_if(
            |task| task.process.group == group && task.id != TaskId::FIRST,
            signal,
        )
    }

    /// Post a signal to some tasks, waking those that are blocked in a system
    /// call that it interrupts. Returns whether there were any.
    fn send_signal_if(&mut self, is_target: impl Fn(&TaskBody) -> bool, signal: Signal) -> bool {
        let mut has_target = false;
        for task in self.tasks().filter(|task| is_target(task)) {
            task.process.signals.post(signal);
            has_target = true;
        }
        let _ = self.wake(|task| {
            let task = task.body();
            is_target(task) && task.process.signals.has_deliverable()
        });
        has_target
    }

    /// Move the current task or a child of it to another group.
    pub fn set_group(&mut self, id: TaskId, group: ProcessGroup) -> Result<(), Errno> {
        let current = self.current().ok_or(Errno::Io)?.id;
        let member = self
            .tasks()
            .find(|task| task.id == id && (id == current || task.process.parent == Some(current)))
            .ok_or(Errno::NotFound)?;
        member.process.group = group;
        Ok(())
    }

    /// Wake the tasks that wait in `queue`. Returns whether there were any.
    pub fn wake_queue(&mut self, queue: WaitQueueId) -> bool {
        self.wake(|task| task.waits_in(queue))
    }

    fn wake(&mut self, should_wake: impl Fn(&Task<Blocked>) -> bool) -> bool {
        let woken = self.slots.iter_mut().map(|slot| slot.wake_if(&should_wake));
        woken.filter(|&has_woken| has_woken).count() > 0
    }
}
