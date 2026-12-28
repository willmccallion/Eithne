//! Signals and their handlers.

use core::arch::asm;
use core::hint::black_box;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use libsys::file::{sys_pipe, sys_read, sys_write};
use libsys::process::{
    Pid, ProcessGroup, spawn, sys_getpid, sys_setforeground, sys_setpgid, wait_for,
};
use libsys::signal::{call_handler, sys_kill, sys_sigaction};
use libsys::{Errno, Signal, SignalAction, SignalSet, Syscall, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    signal_ends_a_process_by_default,
    ignored_signal_has_no_effect,
    handler_runs_and_returns,
    interrupted_code_keeps_its_registers,
    handled_signal_interrupts_a_read,
    ignored_signal_does_not_interrupt_a_read,
    handler_can_hold_back_other_signals,
    kill_cannot_be_caught,
    the_first_process_gets_no_signals,
    only_the_process_and_its_children_change_groups,
    an_ended_group_cannot_be_in_the_foreground,
    handler_in_kernel_memory_is_refused,
    signal_without_a_stack_ends_the_process,
    made_up_signal_frame_ends_the_process,
];

/// Enough that some arrive while another process waits.
const MANY_SIGNALS: usize = 10_000;

/// Number of times a handler ran.
static CALLS: AtomicU32 = AtomicU32::new(0);

extern "C" fn count_call(_signal: i32) {
    let _ = CALLS.fetch_add(1, Ordering::Relaxed);
}

fn signal_self(signal: Signal) -> Result<(), Errno> {
    sys_kill(sys_getpid()?, signal)
}

fn signal_ends_a_process_by_default() -> Result<(), Failure> {
    let status = run_in_child(|| u8::from(signal_self(Signal::Terminate).is_ok()))?;
    expect(
        status == WaitStatus::Signaled(Signal::Terminate),
        "wait reports the signal",
    )
}

fn ignored_signal_has_no_effect() -> Result<(), Failure> {
    sys_sigaction(Signal::Terminate, &SignalAction::IGNORE)?;
    Ok(signal_self(Signal::Terminate)?)
}

fn handler_runs_and_returns() -> Result<(), Failure> {
    sys_sigaction(Signal::Terminate, &call_handler(count_call))?;
    signal_self(Signal::Terminate)?;
    signal_self(Signal::Terminate)?;
    expect(
        CALLS.load(Ordering::Relaxed) == 2,
        "the handler runs once for each signal",
    )
}

/// Signals arrive while the child calculates, so at any instruction.
fn interrupted_code_keeps_its_registers() -> Result<(), Failure> {
    const STEPS: u64 = 100_000_000;
    let pipe = sys_pipe()?;
    let child = spawn(|| {
        let is_ready = sys_sigaction(Signal::Interrupt, &call_handler(count_call)).is_ok()
            && sys_write(pipe.writer, b"r") == Ok(1);
        let sum = (0..STEPS).fold(0, |sum, step| sum + black_box(step));
        let is_right = sum == STEPS * (STEPS - 1) / 2;
        u8::from(!(is_ready && is_right && CALLS.load(Ordering::Relaxed) > 0))
    })?;
    let _ = sys_read(pipe.reader, &mut [0; 1])?;
    while sys_kill(child, Signal::Interrupt).is_ok() {}
    expect(
        wait_for(child)? == WaitStatus::Exited(0),
        "the child gets the right sum",
    )
}

fn handled_signal_interrupts_a_read() -> Result<(), Failure> {
    sys_sigaction(Signal::Terminate, &call_handler(count_call))?;
    let reader = sys_getpid()?;
    let pipe = sys_pipe()?;
    // Only a signal that arrives during the read interrupts it.
    let child = spawn(|| {
        loop {
            let _ = sys_kill(reader, Signal::Terminate);
        }
    })?;
    expect(
        failed_with(sys_read(pipe.reader, &mut [0; 1]), Errno::Interrupted),
        "read reports the interruption",
    )?;
    Ok(sys_kill(child, Signal::Kill)?)
}

fn ignored_signal_does_not_interrupt_a_read() -> Result<(), Failure> {
    sys_sigaction(Signal::Terminate, &SignalAction::IGNORE)?;
    let reader = sys_getpid()?;
    let pipe = sys_pipe()?;
    let child = spawn(|| {
        for _ in 0..MANY_SIGNALS {
            let _ = sys_kill(reader, Signal::Terminate);
        }
        u8::from(sys_write(pipe.writer, b"x") != Ok(1))
    })?;
    let length = sys_read(pipe.reader, &mut [0; 1])?;
    expect(length == 1, "read waits for the byte")?;
    expect(wait_for(child)? == WaitStatus::Exited(0), "the child ends")
}

fn handler_can_hold_back_other_signals() -> Result<(), Failure> {
    static CALLS_DURING_HANDLER: AtomicU32 = AtomicU32::new(u32::MAX);

    extern "C" fn interrupt_self(_signal: i32) {
        let _ = signal_self(Signal::Interrupt);
        CALLS_DURING_HANDLER.store(CALLS.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    let mut action = call_handler(interrupt_self);
    action.blocked = SignalSet::EMPTY.with(Signal::Interrupt);
    sys_sigaction(Signal::Terminate, &action)?;
    sys_sigaction(Signal::Interrupt, &call_handler(count_call))?;

    signal_self(Signal::Terminate)?;
    expect(
        CALLS_DURING_HANDLER.load(Ordering::Relaxed) == 0,
        "the second signal waits for the handler",
    )?;
    expect(
        CALLS.load(Ordering::Relaxed) == 1,
        "the second signal arrives after the handler",
    )
}

fn kill_cannot_be_caught() -> Result<(), Failure> {
    let returned = sys_sigaction(Signal::Kill, &call_handler(count_call));
    expect(
        failed_with(returned, Errno::InvalidArgument),
        "sigaction refuses the signal",
    )
}

fn the_first_process_gets_no_signals() -> Result<(), Failure> {
    expect(
        failed_with(sys_kill(Pid(1), Signal::Kill), Errno::PermissionDenied),
        "kill refuses the process",
    )
}

fn only_the_process_and_its_children_change_groups() -> Result<(), Failure> {
    let own = sys_getpid()?;
    let group = ProcessGroup(own);
    sys_setpgid(own, group)?;
    let pipe = sys_pipe()?;
    let child = spawn(|| {
        let _ = sys_read(pipe.reader, &mut [0; 1]);
        u8::from(!failed_with(sys_setpgid(own, group), Errno::NotFound))
    })?;
    sys_setpgid(child, ProcessGroup(child))?;
    let _ = sys_write(pipe.writer, b"!")?;
    expect(
        wait_for(child)? == WaitStatus::Exited(0),
        "a child cannot move its parent",
    )?;
    expect(
        failed_with(sys_setpgid(child, group), Errno::NotFound),
        "an ended child is in no group",
    )
}

fn an_ended_group_cannot_be_in_the_foreground() -> Result<(), Failure> {
    let child = spawn(|| {
        let led = sys_getpid().and_then(|own| sys_setpgid(own, ProcessGroup(own)));
        u8::from(led.is_err())
    })?;
    expect(
        wait_for(child)? == WaitStatus::Exited(0),
        "a child can lead a group",
    )?;
    expect(
        failed_with(
            sys_setforeground(Some(ProcessGroup(child))),
            Errno::NotFound,
        ),
        "the group has no processes",
    )
}

fn handler_in_kernel_memory_is_refused() -> Result<(), Failure> {
    let action = SignalAction::call(0xFFFF_8000_0000_0000, 0);
    expect(
        failed_with(sys_sigaction(Signal::Terminate, &action), Errno::BadAddress),
        "sigaction refuses the address",
    )
}

fn signal_without_a_stack_ends_the_process() -> Result<(), Failure> {
    sys_sigaction(Signal::Terminate, &call_handler(count_call))?;
    let status = run_in_child(|| {
        let Ok(Pid(pid)) = sys_getpid() else {
            return 1;
        };
        // SAFETY: nothing uses the stack again, as this never returns.
        unsafe {
            asm!(
                "xor esp, esp",
                "syscall",
                "ud2",
                in("rax") Syscall::Kill.number(),
                in("rdi") pid,
                in("rsi") usize::from(Signal::Terminate.number()),
                options(noreturn),
            )
        }
    })?;
    expect(
        status == WaitStatus::Signaled(Signal::SegmentationFault),
        "the process ends instead of the kernel",
    )
}

fn made_up_signal_frame_ends_the_process() -> Result<(), Failure> {
    /// Not an address at all, wherever in the frame it ends up.
    static FRAME: [usize; 64] = [1 << 63; 64];
    let status = run_in_child(|| {
        // SAFETY: nothing uses the stack again, as this never returns.
        unsafe {
            asm!(
                "mov rsp, {frame}",
                "syscall",
                "ud2",
                frame = in(reg) ptr::from_ref(&FRAME[8]),
                in("rax") Syscall::SigReturn.number(),
                options(noreturn),
            )
        }
    })?;
    expect(
        status == WaitStatus::Signaled(Signal::SegmentationFault),
        "the process ends instead of the kernel",
    )
}
