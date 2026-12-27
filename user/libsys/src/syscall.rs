//! How a program calls the kernel.

use core::arch::asm;

use abi::{Syscall, SyscallResult, decode_result};

/// Makes a system call, which nothing checks here. The kernel ignores the
/// arguments that a call does not have.
///
/// # Safety
///
/// Memory that the call writes to must not be in use for anything else.
///
/// # Errors
///
/// Returns the kernel's error.
pub unsafe fn syscall(call: Syscall, [first, second, third]: [usize; 3]) -> SyscallResult {
    let returned;
    // SAFETY: the kernel keeps the other registers and the stack, and the
    // caller guarantees the rest.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() => returned,
            in("rdi") first,
            in("rsi") second,
            in("rdx") third,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    decode_result(returned)
}
