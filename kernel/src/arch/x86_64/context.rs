//! Stopping and resuming tasks.
//!
//! A task that is not running has a `TrapFrame` on its kernel stack, and every
//! one is resumed from there the same way: by `resume_task`.

use core::arch::{asm, global_asm};
use core::mem::offset_of;

use super::gdt::KERNEL_CS;
use super::trap_frame::{TrapFrame, pop_registers, push_registers};
use crate::mm::addr::VirtAddr;
use crate::process::signal::deliver_pending_signal;
use crate::sched::{Leave, switch_from_current};

// Jump here with interrupts off and RSP at the task's TrapFrame. Signals are
// delivered on the stack of the task they are for, because one that ends the
// task switches away from this stack.
global_asm!(
    ".globl resume_task",
    "resume_task:",
    "test byte ptr [rsp + {CS}], 3",
    "jz .Lrestore_registers",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {deliver_pending_signal}",
    "add rsp, 32",
    ".Lrestore_registers:",
    pop_registers!(),
    "add rsp, 16", // vector and error code
    "iretq",
    CS = const offset_of!(TrapFrame, cs),
    deliver_pending_signal = sym deliver_pending_signal,
);

// The arguments are in RCX and RDX.
global_asm!(
    ".globl resume_frame",
    "resume_frame:",
    "cli",
    "mov rsp, rcx",
    "jmp resume_task",
);

// The frame that this builds goes on at .Lresumed, with the stack as it was at
// the call. RAX and R10 are the caller's to save. `reason` stays in RCX.
global_asm!(
    ".globl suspend",
    "suspend:",
    "mov r10, rsp",
    "push 0", // SS
    "push r10",
    "pushfq",
    "push {KERNEL_CS}",
    "lea rax, [rip + .Lresumed]",
    "push rax",
    "push 0", // error code
    "push 0", // vector
    push_registers!(),
    "mov rdx, rsp",
    "sub rsp, 40", // shadow space, and 8 bytes to align the stack
    "call {switch_from_current}",
    "mov rsp, rax",
    "jmp resume_task",
    ".Lresumed:",
    "ret",
    KERNEL_CS = const KERNEL_CS,
    switch_from_current = sym switch_from_current,
);

unsafe extern "C" {
    /// Stop the current task for `reason` and resume another one. Returns when
    /// the current task is resumed itself.
    ///
    /// # Safety
    /// Interrupts must be off, and `reason` must be valid.
    pub fn suspend(reason: *const Leave);

    /// Drop everything below `frame` on the current kernel stack and resume
    /// the program whose registers it holds, all of them included.
    ///
    /// # Safety
    /// The frame must lie on the current task's kernel stack and lead back to
    /// user mode. The calling functions never get to clean up.
    pub fn resume_frame(frame: *const TrapFrame) -> !;
}

/// A function to call on another stack, with its argument.
struct Call<T> {
    function: fn(T) -> !,
    argument: T,
}

/// Leave the current stack for good, and call `function` on the one that ends
/// at `stack_top`.
///
/// # Safety
/// That stack must be unused and large enough, and end at a multiple of 16.
pub unsafe fn call_on_stack<T>(stack_top: VirtAddr, function: fn(T) -> !, argument: T) -> ! {
    let call = Call { function, argument };
    // SAFETY: the caller guarantees that the stack can be used. `make_call`
    // takes the call before anything can overwrite it.
    unsafe {
        asm!(
            "mov rsp, {stack_top}",
            "sub rsp, 32", // shadow space
            "call {make_call}",
            stack_top = in(reg) stack_top.as_u64(),
            make_call = sym make_call::<T>,
            in("rcx") &raw const call,
            options(noreturn),
        )
    }
}

extern "C" fn make_call<T>(call: *const Call<T>) -> ! {
    // SAFETY: `call_on_stack` passes a valid call, and never uses it again.
    let Call { function, argument } = unsafe { call.read() };
    function(argument)
}
