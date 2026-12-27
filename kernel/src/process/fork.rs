//! Copying a process.

use abi::Errno;
use kernel_core::signal::SignalState;

use crate::arch::trap_frame::TrapFrame;
use crate::sched::fd::FdTable;
use crate::sched::process::{Task, TaskState};
use crate::sched::stack::TaskStack;
use crate::sched::{self, TaskId};

/// Copy the current process, which made a system call with `parent_frame`.
pub fn fork(parent_frame: &TrapFrame) -> Result<TaskId, Errno> {
    // This comes first because it can fail, and copied files need closing.
    let stack = TaskStack::allocate().ok_or(Errno::NoMemory)?;
    let saved_rsp = stack.place_frame(TrapFrame {
        rax: 0, // what fork returns in the child
        ..*parent_frame
    });
    let id = sched::alloc_id().ok_or(Errno::NoMemory)?;

    let child = sched::with_current_task(|parent| {
        let memory = parent.aspace.as_ref().ok_or(Errno::InvalidArgument)?;
        Ok(Task {
            id,
            state: TaskState::Ready,
            saved_rsp,
            stack,
            name: "forked",
            aspace: Some(memory.duplicate()?),
            fd_table: parent.fd_table.as_ref().map(FdTable::clone_table),
            parent: Some(parent.id),
            signals: parent.signals.as_ref().map(SignalState::for_child),
            cwd: parent.cwd.clone(),
            heap: parent.heap,
        })
    })?;
    sched::add_task(child);
    Ok(id)
}
