//! Delivering signals to user programs.

use abi::{Errno, Signal, SignalSet, WaitStatus};
use kernel_core::signal::{Delivery, HandlerCall};

use super::{exit, with_current_process};
use crate::arch::context::resume_frame;
use crate::arch::trap_frame::TrapFrame;
use crate::mm::addr::VirtAddr;
use crate::mm::user_memory::{FromUser, ToUser, UserPtr};

/// What a signal handler finds on its stack.
///
/// The handler returns to `restorer`, the first field, so the stack pointer is
/// right behind that when the code there calls `sigreturn`.
#[derive(Clone, Copy)]
#[repr(C)]
struct SignalFrame {
    restorer: usize,
    interrupted: TrapFrame,
    blocked_before: SignalSet,
    reserved: u32,
}

// SAFETY: it consists of integers.
unsafe impl FromUser for SignalFrame {}
// SAFETY: its fields fill it, including a reserved one at the end.
unsafe impl ToUser for SignalFrame {}

/// Deliver the current task's next waiting signal, if it has one.
///
/// `frame` must be one that returns to user mode. This is called on both ways
/// back there: the end of `syscall::dispatch`, and `resume_task`.
///
/// The frame is rewritten to run the signal's handler, or the task ends here
/// if that is the signal's default action.
pub extern "C" fn deliver_pending_signal(frame: &mut TrapFrame) {
    let delivery = with_current_process(|process| Ok(process.signals.take_next_delivery()));
    match delivery {
        Ok(Some(Delivery::Terminate(signal))) => end_with(signal),
        Ok(Some(Delivery::Call(call))) => enter_handler(frame, &call),
        Ok(None) | Err(_) => {}
    }
}

/// Make `frame` run a handler, with what it interrupts saved on its stack.
fn enter_handler(frame: &mut TrapFrame, call: &HandlerCall) {
    let address = signal_frame_address(frame.rsp);
    let saved = SignalFrame {
        restorer: call.restorer,
        interrupted: *frame,
        blocked_before: call.blocked_before,
        reserved: 0,
    };
    if UserPtr::new(address).write(&saved).is_err() {
        end_with(Signal::SegmentationFault);
    }
    let handler = VirtAddr::new(call.handler as u64);
    *frame = TrapFrame {
        rdi: call.signal.number().into(),
        ..TrapFrame::user(handler, VirtAddr::new(address as u64))
    };
}

/// Where to put a `SignalFrame` below `stack_pointer`, so that the stack is
/// aligned the way a function expects when it is called.
const fn signal_frame_address(stack_pointer: u64) -> usize {
    const STACK_ALIGNMENT: usize = 16;
    let lowest = (stack_pointer as usize).wrapping_sub(size_of::<SignalFrame>());
    (lowest & !(STACK_ALIGNMENT - 1)).wrapping_sub(size_of::<usize>())
}

/// Resume the code that a signal handler interrupted, for `sigreturn`.
///
/// The program may have changed the saved registers, or made them up.
pub fn return_from_handler(frame: &mut TrapFrame) -> ! {
    let address = (frame.rsp as usize).wrapping_sub(size_of::<usize>());
    let Some((registers, blocked)) = UserPtr::<SignalFrame>::new(address)
        .read()
        .ok()
        .and_then(|saved| Some((saved.interrupted.for_user_mode()?, saved.blocked_before)))
    else {
        end_with(Signal::SegmentationFault);
    };
    let _ = with_current_process(|process| {
        process.signals.set_blocked(blocked);
        Ok(())
    });
    *frame = registers;
    // SAFETY: `frame` lies on the current task's kernel stack, and its
    // registers were just made safe for user mode.
    unsafe { resume_frame(frame) }
}

fn end_with(signal: Signal) -> ! {
    exit(WaitStatus::Signaled(signal))
}

/// Send the current process a signal that it cannot ignore or put off, because
/// the instruction it is at cannot be completed.
pub fn force_signal(signal: Signal) {
    let _ = with_current_process(|process| {
        process.signals.force(signal);
        Ok(())
    });
}

/// Send a signal to the current process. Returns `Err(Interrupted)` if the
/// process has to act on it now, which it does when its system call ends.
pub fn signal_current(signal: Signal) -> Result<(), Errno> {
    with_current_process(|process| {
        process.signals.post(signal);
        if process.signals.has_deliverable() {
            return Err(Errno::Interrupted);
        }
        Ok(())
    })
}
