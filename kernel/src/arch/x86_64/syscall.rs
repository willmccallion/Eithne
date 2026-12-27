//! How system calls enter and leave the kernel.
//!
//! Programs use the SYSCALL instruction as on Linux: the number of the call is
//! in RAX, its arguments are in RDI, RSI, RDX, R10, R8 and R9, and RAX holds
//! the result afterwards. The CPU keeps where the program goes on in RCX, and
//! its flags in R11.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};

use super::gdt::{KERNEL_CS, SYSRET_SELECTOR_BASE, USER_CS, USER_DS, set_kernel_stack};
use super::trap_frame::{pop_registers, push_registers};
use crate::syscall::dispatch;

// Registers of the CPU that set up SYSCALL.
const EFER: u32 = 0xC000_0080;
const STAR: u32 = 0xC000_0081;
const LSTAR: u32 = 0xC000_0082;
const SFMASK: u32 = 0xC000_0084;

const EFER_SYSCALL: u64 = 1 << 0;

const RFLAGS_TRAP: u64 = 1 << 8;
const RFLAGS_INTERRUPTS: u64 = 1 << 9;
const RFLAGS_DIRECTION: u64 = 1 << 10;
const RFLAGS_NESTED_TASK: u64 = 1 << 14;

/// The RFLAGS bits that SYSCALL clears. Interrupts stay off until the program's
/// registers are saved. The others are flags that a program can set and that
/// would break the kernel: `iretq` faults with the nested task flag, copies run
/// backwards with the direction flag.
const CLEARED_FLAGS: u64 = RFLAGS_TRAP | RFLAGS_INTERRUPTS | RFLAGS_DIRECTION | RFLAGS_NESTED_TASK;

/// The first address past the current task's kernel stack.
static KERNEL_STACK_TOP: AtomicU64 = AtomicU64::new(0);

/// Where the entry code keeps the program's RSP, while it has no register free.
static USER_RSP: AtomicU64 = AtomicU64::new(0);

/// Let programs make system calls. The kernel's segments must be loaded.
pub fn init() {
    // SAFETY: this register has the CPU's features, and reading it is harmless.
    let features = unsafe { read_register(EFER) };
    let selectors = u64::from(SYSRET_SELECTOR_BASE) << 48 | u64::from(KERNEL_CS) << 32;
    let entry = syscall_entry as *const () as u64;
    for (register, value) in [
        (STAR, selectors),
        (LSTAR, entry),
        (SFMASK, CLEARED_FLAGS),
        (EFER, features | EFER_SYSCALL),
    ] {
        // SAFETY: SYSCALL leads to the code below, with the kernel's segments.
        unsafe { write_register(register, value) };
    }
}

/// Set the stack that the kernel uses for system calls and interrupts of the
/// task that runs next. Interrupts must be off.
pub fn set_task_stack(top: u64) {
    KERNEL_STACK_TOP.store(top, Ordering::Relaxed);
    set_kernel_stack(top);
}

/// Read a model-specific register.
///
/// # Safety
/// The CPU must have the register.
unsafe fn read_register(number: u32) -> u64 {
    let low: u32;
    let high: u32;
    // SAFETY: the caller guarantees that the register exists.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") number,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags),
        );
    }
    u64::from(high) << 32 | u64::from(low)
}

/// Write to a model-specific register.
///
/// # Safety
/// The CPU must have the register, and be able to go on with the new value.
unsafe fn write_register(number: u32, value: u64) {
    // SAFETY: the caller guarantees the same.
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") number,
            in("eax") value as u32,
            in("edx") (value >> 32) as u32,
            options(nostack, preserves_flags),
        );
    }
}

unsafe extern "C" {
    fn syscall_entry();
}

// This starts on the program's stack, with interrupts off. It builds the same
// TrapFrame as an interrupt would.
global_asm!(
    ".balign 16",
    "syscall_entry:",
    "mov [rip + {USER_RSP}], rsp",
    "mov rsp, [rip + {KERNEL_STACK_TOP}]",
    "push {USER_DS}",
    "push qword ptr [rip + {USER_RSP}]",
    "push r11", // RFLAGS
    "push {USER_CS}",
    "push rcx", // RIP
    "push 0", // error code
    "push 0", // vector
    push_registers!(),
    "sti",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {dispatch}",
    "add rsp, 32",
    "cli",
    pop_registers!(),
    "add rsp, 16", // vector and error code
    "pop rcx", // RIP
    "add rsp, 8", // CS
    "pop r11", // RFLAGS
    "pop rsp",
    "sysretq",
    USER_RSP = sym USER_RSP,
    KERNEL_STACK_TOP = sym KERNEL_STACK_TOP,
    USER_DS = const USER_DS,
    USER_CS = const USER_CS,
    dispatch = sym dispatch,
);
