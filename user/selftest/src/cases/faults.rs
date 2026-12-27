//! Programs that do what the CPU does not let them.

use core::arch::asm;
use core::mem;
use core::ptr;

use libsys::process::sys_exit;
use libsys::signal::{call_handler, sys_sigaction};
use libsys::{Signal, SignalAction, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    reading_unmapped_memory_ends_the_process,
    reading_kernel_memory_ends_the_process,
    writing_to_code_ends_the_process,
    running_data_ends_the_process,
    jumping_to_an_impossible_address_ends_the_process,
    using_up_the_stack_ends_the_process,
    privileged_instruction_ends_the_process,
    invalid_instruction_ends_the_process,
    division_by_zero_ends_the_process,
    breakpoint_ends_the_process,
    single_step_ends_the_process,
    fault_handler_runs,
    fault_inside_its_own_handler_ends_the_process,
    ignored_fault_ends_the_process,
];

/// Nothing is ever mapped here.
const UNMAPPED: *const u8 = ptr::without_provenance(0x10);
/// Where the kernel reaches physical memory.
const KERNEL_MEMORY: *const u8 = ptr::without_provenance(0xFFFF_8000_0000_0000);

const RETURN_INSTRUCTION: u8 = 0xC3;
const TRAP_FLAG: u64 = 1 << 8;

/// What the handler that replaces a crash exits with.
const HANDLED: u8 = 7;

/// Runs `crash` in a child process and checks which signal ends it.
fn expect_crash(signal: Signal, crash: impl FnOnce()) -> Result<(), Failure> {
    let status = run_in_child(|| {
        crash();
        0
    })?;
    expect(
        status == WaitStatus::Signaled(signal),
        "the signal ends the process",
    )
}

fn read_unmapped_memory() {
    // SAFETY: not a valid read; the CPU stops the process at it.
    let _ = unsafe { UNMAPPED.read_volatile() };
}

extern "C" fn exit_from_handler(_signal: i32) {
    sys_exit(HANDLED);
}

extern "C" fn fault_again(_signal: i32) {
    read_unmapped_memory();
}

fn reading_unmapped_memory_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, read_unmapped_memory)
}

fn reading_kernel_memory_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, || {
        // SAFETY: as in `read_unmapped_memory`.
        let _ = unsafe { KERNEL_MEMORY.read_volatile() };
    })
}

fn writing_to_code_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, || {
        let code = read_unmapped_memory as *const () as *mut u8;
        // SAFETY: not a valid write; the CPU stops the process at it.
        unsafe { code.write_volatile(RETURN_INSTRUCTION) };
    })
}

fn running_data_ends_the_process() -> Result<(), Failure> {
    static DATA: [u8; 1] = [RETURN_INSTRUCTION];
    expect_crash(Signal::SegmentationFault, || {
        // SAFETY: were it allowed, this would call a function that returns.
        let function: extern "C" fn() = unsafe { mem::transmute(DATA.as_ptr()) };
        function();
    })
}

fn jumping_to_an_impossible_address_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, || {
        // SAFETY: the CPU stops the process at this jump.
        unsafe { asm!("jmp {address}", address = in(reg) 1_u64 << 63, options(noreturn)) }
    })
}

fn using_up_the_stack_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, || {
        // SAFETY: the CPU stops the process once the stack is full.
        unsafe { asm!("2:", "push 0", "jmp 2b", options(noreturn)) }
    })
}

fn privileged_instruction_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::SegmentationFault, || {
        // SAFETY: the CPU stops the process at this instruction.
        unsafe { asm!("cli", options(nomem, nostack)) };
    })
}

fn invalid_instruction_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::IllegalInstruction, || {
        // SAFETY: the CPU stops the process at this instruction.
        unsafe { asm!("ud2", options(noreturn)) }
    })
}

fn division_by_zero_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::ArithmeticError, || {
        // SAFETY: the CPU stops the process at this instruction.
        unsafe {
            asm!(
                "div {zero}",
                zero = in(reg) 0_u64,
                inout("rax") 1_u64 => _,
                inout("rdx") 0_u64 => _,
                options(nomem, nostack),
            );
        }
    })
}

fn breakpoint_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::Trap, || {
        // SAFETY: without a debugger, this is an instruction like `ud2`.
        unsafe { asm!("int3", options(nomem, nostack)) };
    })
}

fn single_step_ends_the_process() -> Result<(), Failure> {
    expect_crash(Signal::Trap, || {
        // SAFETY: the CPU stops the process one instruction after `popfq`.
        unsafe {
            asm!(
                "pushfq",
                "or qword ptr [rsp], {trap_flag}",
                "popfq",
                "nop",
                trap_flag = const TRAP_FLAG,
            );
        }
    })
}

fn fault_handler_runs() -> Result<(), Failure> {
    sys_sigaction(Signal::SegmentationFault, &call_handler(exit_from_handler))?;
    let status = run_in_child(|| {
        read_unmapped_memory();
        0
    })?;
    expect(status == WaitStatus::Exited(HANDLED), "the handler runs")
}

fn fault_inside_its_own_handler_ends_the_process() -> Result<(), Failure> {
    sys_sigaction(Signal::SegmentationFault, &call_handler(fault_again))?;
    expect_crash(Signal::SegmentationFault, read_unmapped_memory)
}

/// Going on after the fault would only repeat it forever.
fn ignored_fault_ends_the_process() -> Result<(), Failure> {
    sys_sigaction(Signal::SegmentationFault, &SignalAction::IGNORE)?;
    expect_crash(Signal::SegmentationFault, read_unmapped_memory)
}
