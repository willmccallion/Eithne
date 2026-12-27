//! Where the scheduler keeps its tasks.

use core::mem::replace;

use super::children::Zombie;
use super::task::{Blocked, Ready, Running, Task, TaskBody};

/// The place of one task from its start until its parent has collected it.
///
/// As a task never moves elsewhere, only starting it takes memory. It can
/// always block, wake up and end.
pub enum Slot {
    Free,
    Ready(Task<Ready>),
    Running(Task<Running>),
    Blocked(Task<Blocked>),
    Zombie(Zombie),
}

impl Slot {
    /// The task here, unless it has ended.
    pub const fn task_mut(&mut self) -> Option<&mut TaskBody> {
        match self {
            Self::Ready(task) => Some(task.body_mut()),
            Self::Running(task) => Some(task.body_mut()),
            Self::Blocked(task) => Some(task.body_mut()),
            Self::Free | Self::Zombie(_) => None,
        }
    }

    pub fn take_ready(&mut self) -> Option<Task<Ready>> {
        match replace(self, Self::Free) {
            Self::Ready(task) => Some(task),
            other => self.keep(other),
        }
    }

    pub fn take_running(&mut self) -> Option<Task<Running>> {
        match replace(self, Self::Free) {
            Self::Running(task) => Some(task),
            other => self.keep(other),
        }
    }

    pub fn take_zombie_if(&mut self, is_wanted: impl Fn(&Zombie) -> bool) -> Option<Zombie> {
        match replace(self, Self::Free) {
            Self::Zombie(zombie) if is_wanted(&zombie) => Some(zombie),
            other => self.keep(other),
        }
    }

    /// Returns whether there was a blocked task that should wake.
    pub fn wake_if(&mut self, should_wake: impl Fn(&Task<Blocked>) -> bool) -> bool {
        match replace(self, Self::Free) {
            Self::Blocked(task) if should_wake(&task) => {
                *self = Self::Ready(task.wake());
                true
            }
            other => {
                *self = other;
                false
            }
        }
    }

    /// Put back what turned out not to be wanted.
    fn keep<T>(&mut self, unwanted: Self) -> Option<T> {
        *self = unwanted;
        None
    }
}
