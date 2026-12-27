//! Turning the machine off.

use abi::Syscall;

use crate::syscall::syscall;

/// Turns the machine off, whatever else is running.
pub fn sys_power_off() -> ! {
    loop {
        // SAFETY: this does not write to the program's memory.
        let _ = unsafe { syscall(Syscall::PowerOff, [0; 3]) };
    }
}
