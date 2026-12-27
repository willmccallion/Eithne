//! How parents learn that their children have ended.

use abi::{Errno, Signal, WaitStatus};

use super::SCHEDULER;
use super::scheduler::Scheduler;
use super::slot::Slot;
use super::task::{Running, Task, TaskBody, TaskId};
use super::wait_queue::WaitQueue;

/// Where parents wait for a child to end.
static CHILD_ENDED: WaitQueue = WaitQueue::new();

/// What is kept of an ended task until its parent collects it.
pub struct Zombie {
    id: TaskId,
    parent: TaskId,
    status: WaitStatus,
}

/// Which child a parent waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Child {
    Any,
    Only(TaskId),
}

impl Child {
    fn includes(self, id: TaskId) -> bool {
        match self {
            Self::Any => true,
            Self::Only(only) => only == id,
        }
    }
}

/// Block until a child has ended, then return its ID and how it ended.
pub fn wait_for_child(child: Child) -> Result<(TaskId, WaitStatus), Errno> {
    CHILD_ENDED.wait_until(|| SCHEDULER.lock().poll_child(child))?
}

impl Scheduler {
    /// End the task whose turn it is, and leave `status` for its parent. The
    /// first process takes over its children.
    pub(super) fn end(&mut self, task: Task<Running>, status: WaitStatus) {
        let TaskBody { id, process, .. } = task.body();
        let (id, parent) = (*id, process.parent);
        self.ended = Some(task.end());
        self.hand_over_children(id);
        if let Some(parent) = parent {
            self.slots[self.turn] = Slot::Zombie(Zombie { id, parent, status });
            let _ = self.send_signal(parent, Signal::ChildExited);
        }
        let _ = self.wake_queue(CHILD_ENDED.id());
    }

    /// Without the first process, nobody will ask about the children.
    fn hand_over_children(&mut self, parent: TaskId) {
        let heir = self
            .tasks()
            .map(|task| task.id)
            .find(|&id| id == TaskId::FIRST);
        for task in self.tasks() {
            if task.process.parent == Some(parent) {
                task.process.parent = heir;
            }
        }
        for slot in &mut self.slots {
            if let Some(orphan) = slot.take_zombie_if(|zombie| zombie.parent == parent)
                && let Some(parent) = heir
            {
                *slot = Slot::Zombie(Zombie { parent, ..orphan });
            }
        }
    }

    /// Collect an ended child of the current task. `None` if it has to wait
    /// for one.
    fn poll_child(&mut self, child: Child) -> Option<Result<(TaskId, WaitStatus), Errno>> {
        let parent = self.current()?.id;
        let is_wanted = |zombie: &Zombie| zombie.parent == parent && child.includes(zombie.id);
        let ended = self
            .slots
            .iter_mut()
            .find_map(|slot| slot.take_zombie_if(is_wanted));
        if let Some(zombie) = ended {
            self.ended = None;
            return Some(Ok((zombie.id, zombie.status)));
        }
        let has_child = self
            .tasks()
            .any(|task| task.process.parent == Some(parent) && child.includes(task.id));
        (!has_child).then_some(Err(Errno::NoChildren))
    }
}
