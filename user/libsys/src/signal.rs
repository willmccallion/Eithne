//! Sending signals and responding to them.

use core::arch::naked_asm;
use core::ptr;

use abi::{Errno, MaskChange, Signal, SignalAction, SignalSet, Syscall};

use crate::process::Pid;
use crate::syscall::syscall;

/// Sends `signal` to a process.
///
/// # Errors
///
/// Returns [`Errno::NotFound`] if there is no such process.
pub fn sys_kill(process: Pid, signal: Signal) -> Result<(), Errno> {
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::Kill, [process.0, signal.number().into(), 0]) }.map(drop)
}

/// Chooses what happens when `signal` arrives.
///
/// A handler must not allocate or free memory, because it can interrupt the
/// program while it does so.
///
/// # Errors
///
/// Returns the kernel's error if the signal or the action is not allowed.
pub fn sys_sigaction(signal: Signal, action: &SignalAction) -> Result<(), Errno> {
    let action = ptr::from_ref(action).expose_provenance();
    // SAFETY: without a third argument, the kernel only reads.
    unsafe { syscall(Syscall::SigAction, [signal.number().into(), action, 0]) }.map(drop)
}

/// Changes which signals wait until they are unblocked again.
///
/// # Errors
///
/// Returns the kernel's error.
pub fn sys_sigprocmask(change: MaskChange, signals: SignalSet) -> Result<(), Errno> {
    let signals = ptr::from_ref(&signals).expose_provenance();
    // SAFETY: without a third argument, the kernel only reads.
    unsafe { syscall(Syscall::SigProcMask, [change.number(), signals, 0]) }.map(drop)
}

/// The action that calls `handler` with the signal's number.
///
/// A handler can interrupt the program anywhere, so it should do little more
/// than set a flag.
#[must_use]
pub fn call_handler(handler: extern "C" fn(i32)) -> SignalAction {
    SignalAction::call(
        handler as *const () as usize,
        return_from_handler as *const () as usize,
    )
}

/// Where signal handlers return to. The kernel resumes what they interrupted.
#[unsafe(naked)]
extern "C" fn return_from_handler() -> ! {
    naked_asm!(
        "mov eax, {sigreturn}",
        "syscall",
        "ud2",
        sigreturn = const Syscall::SigReturn.number(),
    )
}
