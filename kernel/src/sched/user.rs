//! User-mode process creation from ELF binaries.
//!
//! Parses an ELF64 binary, maps its segments into a new user address space,
//! and creates a ring-3 task.

use alloc::string::String;

use crate::arch::x86_64::gdt::{USER_CS, USER_DS};
use crate::elf::loader;
use crate::elf::parser::Elf64Info;
use crate::ipc::signal::SignalState;
use crate::println;

use super::context::{InterruptFrame, TaskStack};
use super::fd::FdTable;
use super::process::{Task, TaskState};
use super::traits::TaskId;

const USER_RFLAGS: u64 = 0x202; // IF=1, reserved=1

/// Create a user-mode task from an ELF binary.
///
/// Parses the ELF, loads segments into a new address space, and builds a
/// task ready to run in ring 3.
///
/// Returns `None` on parse/load failure or OOM.
pub fn create_user_task_from_elf(id: TaskId, name: &'static str, elf_data: &[u8]) -> Option<Task> {
    // 1. Parse ELF.
    let elf = match Elf64Info::parse(elf_data) {
        Ok(e) => e,
        Err(e) => {
            println!("[user] ELF parse error: {:?}", e);
            return None;
        }
    };

    // 2. Load segments into a new address space.
    let loaded = match loader::load_elf(&elf) {
        Ok(l) => l,
        Err(e) => {
            println!("[user] ELF load error: {:?}", e);
            return None;
        }
    };

    // 3. Allocate a kernel stack for this task (used during syscall/interrupt).
    let stack = TaskStack::allocate()?;

    // 4. Write the initial InterruptFrame at the top of the kernel stack.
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
        rip: loaded.entry_point,
        cs: USER_CS.into(),
        rflags: USER_RFLAGS,
        rsp: loaded.stack_top,
        ss: USER_DS.into(),
    });

    println!(
        "[user] ELF loaded: entry={:#x} stack_top={:#x}",
        loaded.entry_point, loaded.stack_top
    );

    // 5. Build the Task.
    Some(Task {
        id,
        state: TaskState::Ready,
        saved_rsp,
        stack,
        name,
        aspace: Some(loaded.aspace),
        fd_table: Some(FdTable::new_with_stdio()),
        parent: None,
        signals: Some(SignalState::new()),
        cwd: Some(String::from("/")),
        brk: loaded.brk,
    })
}
