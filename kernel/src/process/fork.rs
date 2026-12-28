//! Copying a process.

use abi::Errno;

use super::Process;
use crate::arch::trap_frame::TrapFrame;
use crate::sched::{self, TaskId};

impl Process {
    /// A copy of this process, whose ID is `id`, to be its child.
    fn child(&mut self, id: TaskId) -> Result<Self, Errno> {
        Ok(Self {
            memory: self.memory.duplicate()?,
            heap: self.heap,
            files: self.files.try_clone()?,
            signals: self.signals.for_child(),
            working_directory: self.working_directory.try_clone()?,
            parent: Some(id),
            group: self.group,
            is_ending_for_memory: false,
        })
    }
}

/// Copy the current process, which made a system call with `parent_frame`.
pub fn fork(parent_frame: &TrapFrame) -> Result<TaskId, Errno> {
    let child = sched::with_current_task(|parent| parent.process.child(parent.id))?;
    let first_frame = TrapFrame {
        rax: 0, // what fork returns in the child
        ..*parent_frame
    };
    sched::spawn(child, first_frame)
}
