//! x86_64 SYSCALL/SYSRET fast system call interface.
//!
//! SYSCALL saves RIP → RCX, RFLAGS → R11, then jumps to LSTAR.
//! SYSRET restores RIP ← RCX, RFLAGS ← R11, and returns to ring 3.
//!
//! Calling convention (Linux-compatible):
//!   RAX = syscall number
//!   RDI, RSI, RDX, R10, R8, R9 = arguments 1-6
//!   RAX = return value (negative errno on error)

use alloc::vec;
use alloc::vec::Vec;
use core::arch::{asm, global_asm};

use abi::{Errno, OpenFlags, Syscall, SyscallResult, encode_result};
use kernel_core::arguments::{ArgumentBlock, space_for};
use kernel_core::signal::SignalState;

use super::gdt::{KERNEL_CS, SYSRET_SELECTOR_BASE, USER_CS, USER_DS, set_rsp0};
use super::paging::load_page_tables;
use super::trap_frame::{TrapFrame, pop_registers, push_registers};
use crate::fs::vfs;
use crate::ipc::signal::{deliver_pending_signal, return_from_handler};
use crate::loader::{self, LoadedProgram};
use crate::mm::user_memory::{UserPtr, read_c_string};
use crate::sched::fd::FdTable;
use crate::sched::process::{Task, TaskState};
use crate::sched::stack::TaskStack;
use crate::syscall::dispatch::{copy_and_resolve_path, dispatch};
use crate::{println, sched};

// MSR addresses
const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_SFMASK: u32 = 0xC000_0084;
const MSR_EFER: u32 = 0xC000_0080;

// EFER.SCE bit — enables SYSCALL/SYSRET
const EFER_SCE: u64 = 1 << 0;

const RFLAGS_TRAP: u64 = 1 << 8;
const RFLAGS_INTERRUPTS: u64 = 1 << 9;
const RFLAGS_DIRECTION: u64 = 1 << 10;
const RFLAGS_NESTED_TASK: u64 = 1 << 14;

/// The RFLAGS bits that SYSCALL clears. Interrupts stay off until the program's
/// registers are saved. The others are flags that a program can set and that
/// would break the kernel: `iretq` faults with the nested task flag, copies run
/// backwards with the direction flag.
const SFMASK: u64 = RFLAGS_TRAP | RFLAGS_INTERRUPTS | RFLAGS_DIRECTION | RFLAGS_NESTED_TASK;

/// Read a model-specific register.
#[inline]
unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack),
        );
    }
    ((hi as u64) << 32) | lo as u64
}

/// Write a model-specific register.
#[inline]
unsafe fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack),
        );
    }
}

/// Initialize the SYSCALL/SYSRET machinery.
///
/// Must be called after GDT is loaded.
pub fn init() {
    unsafe {
        // Enable SCE in EFER.
        let efer = rdmsr(MSR_EFER);
        wrmsr(MSR_EFER, efer | EFER_SCE);

        // STAR layout (bits):
        //   [63:48] SYSRET CS/SS base  → user CS = this + 16, user SS = this + 8
        //   [47:32] SYSCALL CS/SS base → kernel CS = this, kernel SS = this + 8
        let star = (u64::from(SYSRET_SELECTOR_BASE) << 48) | (u64::from(KERNEL_CS) << 32);
        wrmsr(MSR_STAR, star);

        // LSTAR = address of our syscall entry stub.
        wrmsr(MSR_LSTAR, syscall_entry as *const () as usize as u64);

        // SFMASK: bits set here are cleared in RFLAGS on syscall entry.
        wrmsr(MSR_SFMASK, SFMASK);
    }

    println!(
        "[syscall] SYSCALL/SYSRET enabled, LSTAR={:#x}",
        syscall_entry as *const () as usize
    );
}

//
// On SYSCALL entry the CPU has:
//   RCX = saved user RIP
//   R11 = saved user RFLAGS
//   CS/SS  = kernel selectors (from STAR)
//   RSP    = still the USER stack — we must switch to kernel stack immediately
//   RFLAGS = cleared per SFMASK (IF=0, so we're non-preemptible)
//
// We need a per-CPU kernel stack pointer.  For now (single-CPU) we use a
// static scratch location.  The real implementation will store this in the
// TSS RSP0 or a per-CPU GS-base variable.
//
// Register usage:
//   RAX  = syscall number (in), return value (out)
//   RDI, RSI, RDX, R10, R8, R9 = arguments
//   RCX  = saved RIP (must be preserved for SYSRET)
//   R11  = saved RFLAGS (must be preserved for SYSRET)

global_asm!(
    ".align 16",
    ".globl syscall_entry",
    "syscall_entry:",
    // Save user RSP to a scratch variable without clobbering any GPR.
    // (Using a register like R15 as scratch would corrupt its value —
    //  user code legitimately keeps data in callee-saved registers
    //  across syscalls.)
    "mov qword ptr [rip + {USER_RSP}], rsp",
    // Switch to kernel stack.
    "mov rsp, qword ptr [rip + {KSTACK_TOP}]",
    // Build a TrapFrame, starting with what the CPU saves for an interrupt.
    "push {USER_DS}",
    "push qword ptr [rip + {USER_RSP}]",
    "push r11", // user RFLAGS
    "push {USER_CS}",
    "push rcx", // user RIP
    "push 0",   // error code
    "push 0",   // vector
    push_registers!(),
    // Re-enable interrupts now that we're on the kernel stack.
    "sti",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {dispatch}",
    "add rsp, 32",
    // Disable interrupts before touching user state.
    "cli",
    pop_registers!(),
    "add rsp, 16", // vector and error code
    "pop rcx",    // user RIP  → RCX for SYSRET
    "add rsp, 8", // skip CS slot
    "pop r11",    // user RFLAGS → R11 for SYSRET
    "pop rsp",    // restore user RSP
    // SYSRET to 64-bit user code (REX.W prefix).
    "sysretq",
    USER_DS    = const USER_DS,
    USER_CS    = const USER_CS,
    dispatch   = sym syscall_dispatch,
    KSTACK_TOP = sym SYSCALL_KSTACK_TOP,
    USER_RSP   = sym SYSCALL_USER_RSP,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// Scratch storage for the kernel RSP used on syscall entry.
///
/// Set by `set_syscall_stack` after each task switch.  In a multi-CPU kernel
/// this would be per-CPU (GS-relative).
#[unsafe(no_mangle)]
pub static mut SYSCALL_KSTACK_TOP: u64 = 0;

/// Scratch storage for the user RSP during syscall entry.
///
/// The entry stub saves the user RSP here (without clobbering any GPR)
/// before switching to the kernel stack.  In a multi-CPU kernel this
/// would be per-CPU (GS-relative).
#[unsafe(no_mangle)]
static mut SYSCALL_USER_RSP: u64 = 0;

/// Update the kernel stack pointer used by the syscall entry stub and the
/// TSS RSP0 used by hardware interrupts from ring 3.
///
/// Called from the scheduler whenever we switch to a new task, so that
/// both syscalls and interrupts from user mode land on the correct kernel
/// stack.
pub fn set_syscall_stack(rsp_top: u64) {
    unsafe {
        SYSCALL_KSTACK_TOP = rsp_top;
    }
    set_rsp0(rsp_top);
}

#[unsafe(no_mangle)]
extern "C" fn syscall_dispatch(frame: &mut TrapFrame) {
    let result = match Syscall::from_number(frame.rax as usize) {
        None => Err(Errno::InvalidSyscall),
        Some(Syscall::Fork) => fork(frame),
        Some(Syscall::Execve) => exec(frame),
        Some(Syscall::SigReturn) => return_from_handler(frame),
        Some(call) => dispatch(call, &frame.arguments()),
    };
    frame.rax = encode_result(result) as u64;
    deliver_pending_signal(frame);
}

fn fork(parent_frame: &TrapFrame) -> SyscallResult {
    // This comes first because it can fail, and copied files need closing.
    let child_stack = TaskStack::allocate().ok_or(Errno::NoMemory)?;

    // Gather info from the current (parent) task under the scheduler lock.
    let result = sched::with_scheduler(|guard| {
        let Some(cur) = guard.current_task_mut() else {
            return Err(Errno::NoMemory);
        };

        let parent_id = cur.id;

        // Clone address space.
        let aspace = match cur.aspace.as_ref() {
            Some(a) => match a.duplicate() {
                Ok(child) => child,
                Err(_) => return Err(Errno::NoMemory),
            },
            None => return Err(Errno::InvalidArgument),
        };

        // Clone FD table.
        let fdt = match cur.fd_table.as_ref() {
            Some(f) => f.clone_table(),
            None => FdTable::new_with_stdio(),
        };

        // Clone signal state (inherit dispositions and blocked mask, clear pending).
        let sig_state = cur.signals.as_ref().map(SignalState::for_child);

        let child_cwd = cur.cwd.clone();

        Ok((parent_id, aspace, fdt, sig_state, child_cwd, cur.heap))
    });

    let (parent_id, child_aspace, child_fdt, child_signals, child_cwd, child_heap) = match result {
        Some(Ok(v)) => v,
        Some(Err(errno)) => return Err(errno),
        None => return Err(Errno::NoMemory),
    };

    let child_rsp = child_stack.place_frame(TrapFrame {
        rax: 0, // what fork returns in the child
        ..*parent_frame
    });

    // Build child Task and add to scheduler.
    let Some(child_id) = sched::alloc_id() else {
        return Err(Errno::NoMemory);
    };

    let child_task = Task {
        id: child_id,
        state: TaskState::Ready,
        saved_rsp: child_rsp,
        stack: child_stack,
        name: "forked",
        aspace: Some(child_aspace),
        fd_table: Some(child_fdt),
        parent: Some(parent_id),
        signals: child_signals,
        cwd: child_cwd,
        heap: child_heap,
    };

    sched::add_task(child_task);

    Ok(child_id.0 as usize)
}

/// How much of a program's stack its arguments can take up.
const ARGUMENTS_MAX: usize = loader::STACK_SIZE / 2;

/// Copy the texts that an array of pointers in the program's memory leads to.
/// The array ends with a null pointer; without an array, there are no texts.
fn copy_arguments(array: usize) -> Result<Vec<Vec<u8>>, Errno> {
    let mut arguments = Vec::new();
    let Some(pointers) = UserPtr::<usize>::optional(array) else {
        return Ok(arguments);
    };
    let mut space = 0;
    loop {
        let text = pointers.nth(arguments.len()).read()?;
        if text == 0 {
            return Ok(arguments);
        }
        let argument = read_c_string(text).map_err(|errno| match errno {
            Errno::NameTooLong => Errno::ArgumentsTooLong,
            other => other,
        })?;
        space += space_for(&argument);
        if space > ARGUMENTS_MAX {
            return Err(Errno::ArgumentsTooLong);
        }
        arguments.push(argument);
    }
}

/// Replace the running program. If this fails, that program goes on.
fn exec(frame: &mut TrapFrame) -> SyscallResult {
    let path = copy_and_resolve_path(frame.rdi as usize)?;
    let arguments = copy_arguments(frame.rsi as usize)?;
    let mut program = loader::load(&read_file(&path)?)?;
    let block = ArgumentBlock::new(&arguments, program.stack_top);
    program.memory.write(block.start, &block.bytes)?;

    let first_frame = TrapFrame {
        rdi: arguments.len() as u64,
        rsi: block.start.as_u64(),
        ..TrapFrame::user(program.entry_point, block.start)
    };
    switch_program(program)?;
    *frame = first_frame;
    Ok(0)
}

/// Give the current task the memory of a new program.
fn switch_program(program: LoadedProgram) -> Result<(), Errno> {
    sched::with_current_task(|task| {
        // SAFETY: the task owns the tables from here on, and they map the kernel.
        unsafe { load_page_tables(program.memory.cr3()) };
        task.aspace = Some(program.memory);
        task.heap = Some(program.heap);
        if let Some(signals) = task.signals.as_mut() {
            signals.forget_handlers();
        }
        Ok(())
    })
}

/// The contents of the file at `path`.
fn read_file(path: &str) -> Result<Vec<u8>, Errno> {
    let size = vfs::stat(path)?.size as usize;
    let mut contents = vec![0; size];
    let file = vfs::open(path, OpenFlags::READ_ONLY)?;
    let outcome = vfs::read(file, &mut contents);
    vfs::close(file)?;
    contents.truncate(outcome?);
    Ok(contents)
}
