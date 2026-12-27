//! Creates the first process.

use alloc::string::String;

use kernel_core::signal::SignalState;

use crate::arch::x86_64::gdt::{USER_CS, USER_DS};
use crate::arch::x86_64::syscall::USER_RFLAGS;
use crate::{loader, println};

use super::context::{InterruptFrame, TaskStack};
use super::fd::FdTable;
use super::process::{Task, TaskState};
use super::traits::TaskId;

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
    let saved_rsp = stack.place_frame(InterruptFrame {
        r15: 0,
        r14: 0,
        r13: 0,
        r12: 0,
        r11: 0,
        r10: 0,
        r9: 0,
        r8: 0,
        rbp: 0,
        rdi: 0,
        rsi: 0,
        rdx: 0,
        rcx: 0,
        rbx: 0,
        rax: 0,
        vector: 0xFD, // user task pseudo-vector
        error_code: 0,
        rip: loaded.entry_point.as_u64(),
        cs: USER_CS.into(),
        rflags: USER_RFLAGS,
        rsp: loaded.stack_top.as_u64(),
        ss: USER_DS.into(),
    });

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
