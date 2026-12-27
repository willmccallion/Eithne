//! Copying a process.

use abi::Errno;

use super::Process;
use crate::arch::trap_frame::TrapFrame;
use crate::sched::stack::TaskStack;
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
        })
    }
}

/// Copy the current process, which made a system call with `parent_frame`.
pub fn fork(parent_frame: &TrapFrame) -> Result<TaskId, Errno> {
    // This comes first because it can fail, and copied files need closing.
    let stack = TaskStack::allocate().ok_or(Errno::NoMemory)?;
    let child = sched::with_current_task(|parent| parent.process.child(parent.id))?;
    let first_frame = TrapFrame {
        rax: 0, // what fork returns in the child
        ..*parent_frame
    };
    Ok(sched::spawn(child, stack, first_frame))
}
