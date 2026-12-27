//! How parents learn that their children have ended.

use abi::{Errno, Signal, WaitStatus};

use super::SCHEDULER;
use super::scheduler::{FIRST_TASK, Scheduler};
use super::task::TaskId;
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
    /// Leave `status` for the parent of the current task, which is about to
    /// end, and hand its children to the first process.
    pub fn announce_end(&mut self, status: WaitStatus) {
        let Some(task) = self.current() else {
            return;
        };
        let (id, parent) = (task.id, task.process.parent);
        self.hand_over_children(id);
        if let Some(parent) = parent {
            self.zombies.push(Zombie { id, parent, status });
            let _ = self.send_signal(parent, Signal::ChildExited);
        }
        let _ = self.wake_queue(CHILD_ENDED.id());
    }

    /// Without the first process, nobody will ask about the children.
    fn hand_over_children(&mut self, parent: TaskId) {
        let heir = self
            .tasks()
            .map(|task| task.id)
            .find(|&id| id == FIRST_TASK && id != parent);
        for task in self.tasks() {
            if task.process.parent == Some(parent) {
                task.process.parent = heir;
            }
        }
        self.zombies.retain_mut(|zombie| {
            if zombie.parent != parent {
                return true;
            }
            heir.inspect(|&heir| zombie.parent = heir).is_some()
        });
    }

    /// Collect an ended child of the current task. `None` if it has to wait
    /// for one.
    fn poll_child(&mut self, child: Child) -> Option<Result<(TaskId, WaitStatus), Errno>> {
        let parent = self.current()?.id;
        let ended = self
            .zombies
            .iter()
            .position(|zombie| zombie.parent == parent && child.includes(zombie.id));
        if let Some(index) = ended {
            let zombie = self.zombies.swap_remove(index);
            self.ended = None;
            return Some(Ok((zombie.id, zombie.status)));
        }
        let has_child = self
            .tasks()
            .any(|task| task.process.parent == Some(parent) && child.includes(task.id));
        (!has_child).then_some(Err(Errno::NoChildren))
    }
}
