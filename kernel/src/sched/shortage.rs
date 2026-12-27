//! Who has to end when a program cannot go on without more memory.

use abi::Signal;

use super::scheduler::Scheduler;
use super::task::TaskId;
use super::{SCHEDULER, request_switch};

/// Make the process that uses the most memory end, and let it do so before the
/// current task goes on. That task tries again later, or is itself the one.
pub fn end_largest_process() {
    SCHEDULER.lock().make_largest_end();
    request_switch();
}

impl Scheduler {
    fn make_largest_end(&mut self) {
        let is_memory_coming = self.ended.take().is_some()
            || self.tasks().any(|task| task.process.is_ending_for_memory);
        if is_memory_coming {
            return;
        }
        // All others depend on the first process, so it comes last.
        let largest = self
            .tasks()
            .max_by_key(|task| (task.id != TaskId::FIRST, task.process.memory.page_count()));
        if let Some(task) = largest {
            task.process.is_ending_for_memory = true;
            let id = task.id;
            let _ = self.send_signal(id, Signal::Kill);
        }
    }
}
