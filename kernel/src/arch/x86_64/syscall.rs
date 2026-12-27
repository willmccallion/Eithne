//! x86_64 SYSCALL/SYSRET fast system call interface.
//!
//! SYSCALL saves RIP → RCX, RFLAGS → R11, then jumps to LSTAR.
//! SYSRET restores RIP ← RCX, RFLAGS ← R11, and returns to ring 3.
//!
//! Calling convention (Linux-compatible):
//!   RAX = syscall number
//!   RDI, RSI, RDX, R10, R8, R9 = arguments 1-6
//!   RAX = return value (negative errno on error)

use core::arch::{asm, global_asm};

use super::gdt::{KERNEL_CS, SYSRET_SELECTOR_BASE, USER_CS, USER_DS, set_rsp0};
use super::trap_frame::{pop_registers, push_registers};
use crate::println;
use crate::syscall::dispatch;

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
    dispatch   = sym dispatch,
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
