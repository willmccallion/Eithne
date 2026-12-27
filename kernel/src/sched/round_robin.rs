extern crate alloc;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

use abi::{Errno, Signal};
use kernel_core::signal::SignalState;

use crate::arch::x86_64::AddressSpace;
use crate::arch::x86_64::paging::kernel_cr3;
use crate::mm::PhysAddr;

use super::fd::FdTable;
use super::process::{Task, TaskState};
use super::traits::{Scheduler, TaskId};

/// The first user process. Children whose parent ends are handed to it.
const INIT_TASK_ID: TaskId = TaskId(2);

/// What is kept of an ended task until its parent calls waitpid.
struct Zombie {
    id: TaskId,
    parent: TaskId,
    status: i32,
}

pub struct RoundRobinScheduler {
    queue: VecDeque<Task>,
    current: Option<Task>,
    ticks_remaining: usize,
    next_id: u64,
    /// Scratch RSP for the boot context (has no Task struct).
    boot_rsp: u64,
    /// Dead tasks awaiting waitpid from their parent.
    zombies: Vec<Zombie>,
    /// The task that ended last. The CPU uses its stack and page tables until
    /// the switch away from it, so a later task frees it: at the next switch,
    /// or before that when its parent collects a child.
    ended: Option<Task>,
}

const TIMESLICE: usize = 2;

/// What the CPU needs to go from one task to the next.
pub struct PendingSwitch {
    /// Where to write the outgoing task's saved RSP.
    pub old_rsp_ptr: *mut u64,
    /// Incoming task's saved RSP (points at an InterruptFrame).
    pub new_rsp: u64,
    /// Incoming task's kernel stack top (for SYSCALL_KSTACK_TOP).
    pub new_kstack_top: u64,
    /// Incoming task's top-level page table.
    pub new_cr3: PhysAddr,
}

// SAFETY: old_rsp_ptr points into a Task in the VecDeque heap or boot_rsp.
unsafe impl Send for PendingSwitch {}

impl RoundRobinScheduler {
    pub const fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            current: None,
            ticks_remaining: TIMESLICE,
            next_id: 1,
            boot_rsp: 0,
            zombies: Vec::new(),
            ended: None,
        }
    }

    pub const fn alloc_id(&mut self) -> TaskId {
        let id = TaskId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Pop the first `Ready` task from the queue, skipping any `Blocked` tasks.
    fn pop_next_ready(&mut self) -> Option<Task> {
        let pos = self
            .queue
            .iter()
            .position(|t| t.state == TaskState::Ready)?;
        self.queue.remove(pos)
    }

    /// Make the next ready task the current one, if there is one.
    ///
    /// The CPU still runs the previous task then, so interrupts must stay off
    /// until the caller has acted on the returned switch.
    pub fn switch_to_next(&mut self) -> Option<PendingSwitch> {
        self.ended = None;

        let mut next = self.pop_next_ready()?;
        next.state = TaskState::Running;
        self.ticks_remaining = TIMESLICE;
        let new_rsp = next.saved_rsp;
        let new_kstack_top = next.stack.top().as_u64();
        let new_cr3 = next
            .aspace
            .as_ref()
            .map_or_else(kernel_cr3, AddressSpace::cr3);

        let old_rsp_ptr: *mut u64 = if let Some(mut prev) = self.current.take() {
            if prev.state == TaskState::Dead {
                &mut self.ended.insert(prev).saved_rsp as *mut u64
            } else {
                if prev.state == TaskState::Running {
                    prev.state = TaskState::Ready;
                }
                self.queue.push_back(prev);
                // SAFETY: we just pushed, so back_mut() is guaranteed Some.
                unsafe { &mut self.queue.back_mut().unwrap_unchecked().saved_rsp as *mut u64 }
            }
        } else {
            &mut self.boot_rsp as *mut u64
        };

        self.current = Some(next);
        Some(PendingSwitch {
            old_rsp_ptr,
            new_rsp,
            new_kstack_top,
            new_cr3,
        })
    }

    /// Access the current task's file descriptor table mutably.
    ///
    /// Returns `None` if there is no current task or it has no fd table
    /// (kernel threads).
    pub fn current_fd_table(&mut self) -> Option<&mut FdTable> {
        self.current.as_mut().and_then(|t| t.fd_table.as_mut())
    }

    /// Mark the currently running task as Blocked.
    ///
    /// The task will be re-queued but skipped by `pop_next_ready()` until
    /// `wake_task()` sets it back to `Ready`.
    pub const fn block_current(&mut self) {
        if let Some(ref mut cur) = self.current {
            cur.state = TaskState::Blocked;
        }
    }

    /// Decrement timeslice; return true when expired.
    pub const fn tick_check(&mut self) -> bool {
        if self.ticks_remaining > 0 {
            self.ticks_remaining -= 1;
        }
        self.ticks_remaining == 0
    }

    /// TaskId of the currently running task.
    pub fn current_id(&self) -> Option<TaskId> {
        self.current.as_ref().map(|t| t.id)
    }

    /// Mark the current task as Dead, hand its children to init and leave
    /// `status` for its parent.
    pub fn end_current(&mut self, status: i32) {
        let Some(task) = self.current.as_mut() else {
            return;
        };
        task.state = TaskState::Dead;
        let (id, parent) = (task.id, task.parent);
        self.reparent_children(id, INIT_TASK_ID);

        if let Some(parent) = parent {
            self.zombies.push(Zombie { id, parent, status });
            let _ = self.send_signal(parent, Signal::ChildExited);
            let _ = self.wake_task(parent);
        }
    }

    /// Wake a specific Blocked task by TaskId (used to wake a parent waiting
    /// on waitpid).
    pub fn wake_task(&mut self, id: TaskId) -> bool {
        for task in &mut self.queue {
            if task.id == id && task.state == TaskState::Blocked {
                task.state = TaskState::Ready;
                return true;
            }
        }
        false
    }

    /// Collect (reap) a zombie child matching `parent` and optional `child_pid`.
    ///
    /// If `child_pid` is `u64::MAX`, any zombie child of `parent` is accepted.
    /// Returns `(child_tid, wait_status)` and removes the zombie.
    fn collect_zombie(&mut self, parent: TaskId, child_pid: u64) -> Option<(TaskId, i32)> {
        let pos = self
            .zombies
            .iter()
            .position(|z| z.parent == parent && (child_pid == u64::MAX || z.id.0 == child_pid))?;
        let z = self.zombies.swap_remove(pos);
        Some((z.id, z.status))
    }

    /// Look for an ended child of the current task, as `(child_pid, status)`.
    ///
    /// Returns None while the caller has to wait, and an error if it has no
    /// children. `u64::MAX` stands for any child.
    pub fn poll_child(&mut self, child_pid: u64) -> Option<Result<(u64, i32), Errno>> {
        let my_id = self.current_id()?;
        if let Some((child, status)) = self.collect_zombie(my_id, child_pid) {
            self.ended = None;
            return Some(Ok((child.0, status)));
        }
        if self.has_children(my_id) {
            None
        } else {
            Some(Err(Errno::NoChildren))
        }
    }

    /// Check whether `parent` has any living children (in queue or current)
    /// or zombie children.
    fn has_children(&self, parent: TaskId) -> bool {
        if self.zombies.iter().any(|z| z.parent == parent) {
            return true;
        }
        if self.queue.iter().any(|t| t.parent == Some(parent)) {
            return true;
        }
        if let Some(ref cur) = self.current
            && cur.parent == Some(parent)
        {
            return true;
        }
        false
    }

    /// Reparent all children (alive + zombie) of `old_parent` to `new_parent`.
    fn reparent_children(&mut self, old_parent: TaskId, new_parent: TaskId) {
        for task in &mut self.queue {
            if task.parent == Some(old_parent) {
                task.parent = Some(new_parent);
            }
        }
        for z in &mut self.zombies {
            if z.parent == old_parent {
                z.parent = new_parent;
            }
        }
    }

    /// Find any task by ID (current or queued) and return a mutable reference.
    pub fn find_task_mut(&mut self, id: TaskId) -> Option<&mut Task> {
        if let Some(ref mut cur) = self.current
            && cur.id == id
        {
            return Some(cur);
        }
        self.queue.iter_mut().find(|t| t.id == id)
    }

    /// Post a signal to a task, waking it if it is blocked in a system call
    /// that the signal interrupts. Returns false if there is no such process.
    pub fn send_signal(&mut self, id: TaskId, signal: Signal) -> bool {
        let Some(task) = self.find_task_mut(id) else {
            return false;
        };
        let Some(signals) = task.signals.as_mut() else {
            return false;
        };
        signals.post(signal);
        if signals.has_deliverable() && task.state == TaskState::Blocked {
            task.state = TaskState::Ready;
        }
        true
    }

    /// Whether a signal is waiting for the current task to act on it.
    pub fn current_has_signal(&self) -> bool {
        self.current
            .as_ref()
            .and_then(|task| task.signals.as_ref())
            .is_some_and(SignalState::has_deliverable)
    }

    /// Mutable access to the current task (used by fork/exec).
    pub const fn current_task_mut(&mut self) -> Option<&mut Task> {
        self.current.as_mut()
    }

    /// Immutable access to the current task.
    pub const fn current_task(&self) -> Option<&Task> {
        self.current.as_ref()
    }
}

impl Scheduler for RoundRobinScheduler {
    fn add_task(&mut self, task: Task) {
        self.queue.push_back(task);
    }
    fn pick_next(&mut self) {}
    fn yield_cpu(&mut self) {}
    fn tick(&mut self) {}

    fn remove_task(&mut self, id: TaskId) {
        self.queue.retain(|t| t.id != id);
        if let Some(ref mut cur) = self.current
            && cur.id == id
        {
            cur.state = TaskState::Dead;
        }
    }
}
