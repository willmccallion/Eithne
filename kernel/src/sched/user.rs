//! Creates the first process.

use alloc::string::String;

use kernel_core::signal::SignalState;

use crate::arch::trap_frame::TrapFrame;
use crate::println;
use crate::process::loader;

use super::fd::FdTable;
use super::process::{Task, TaskId, TaskState};
use super::stack::TaskStack;

/// Create a user-mode task that is ready to run the program in `file`.
///
/// Returns `None` if the file is not a program or there is not enough memory.
pub fn create_user_task_from_elf(id: TaskId, name: &'static str, file: &[u8]) -> Option<Task> {
    let loaded = match loader::load(file) {
        Ok(loaded) => loaded,
        Err(errno) => {
            println!("[user] cannot load {}: {:?}", name, errno);
            return None;
        }
    };

    let stack = TaskStack::allocate()?;
    let saved_rsp = stack.place_frame(TrapFrame::user(loaded.entry_point, loaded.stack_top));

    println!(
        "[user] loaded {}: entry={} stack_top={}",
        name, loaded.entry_point, loaded.stack_top
    );

    Some(Task {
        id,
        state: TaskState::Ready,
        saved_rsp,
        stack,
        name,
        aspace: Some(loaded.memory),
        fd_table: Some(FdTable::new_with_stdio()),
        parent: None,
        signals: Some(SignalState::new()),
        cwd: Some(String::from("/")),
        heap: Some(loaded.heap),
    })
}
