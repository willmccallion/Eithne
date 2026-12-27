//! Turning the machine off.

use uefi::Status;
use uefi::runtime::{ResetType, reset};

use crate::arch::cpu::disable_interrupts;

/// Have the firmware turn the machine off. Everything in memory is lost.
pub fn turn_off() -> ! {
    // The firmware may take a while, and nothing else should run by then.
    disable_interrupts();
    reset(ResetType::SHUTDOWN, Status::SUCCESS, None)
}
