//! Programs that put the CPU in an unusual state.

use core::arch::asm;

use libsys::WaitStatus;

use super::{Case, cases};
use crate::check::{Failure, expect};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    direction_flag_stays_out_of_interrupts,
    nested_task_flag_stays_out_of_system_calls,
];

/// Copies run backwards while the direction flag is set.
fn direction_flag_stays_out_of_interrupts() -> Result<(), Failure> {
    /// Enough for many timer interrupts.
    const STEPS: u64 = 100_000_000;
    let status = run_in_child(|| {
        // SAFETY: it only counts, and clears the flag again.
        unsafe {
            asm!(
                "std",
                "2:",
                "dec {steps}",
                "jnz 2b",
                "cld",
                steps = inout(reg) STEPS => _,
                options(nomem, nostack),
            );
        }
        0
    })?;
    expect(status == WaitStatus::Exited(0), "the child ends normally")
}

/// `iretq` faults while the nested task flag is set.
fn nested_task_flag_stays_out_of_system_calls() -> Result<(), Failure> {
    let status = run_in_child(|| {
        // SAFETY: the flag has no effect on instructions that programs use.
        unsafe {
            asm!(
                "pushfq",
                "or qword ptr [rsp], {nested_task}",
                "popfq",
                nested_task = const 1 << 14,
            );
        }
        0
    })?;
    expect(status == WaitStatus::Exited(0), "the child ends normally")
}
