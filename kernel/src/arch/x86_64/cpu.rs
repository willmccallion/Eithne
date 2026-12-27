//! Control of the CPU itself.

use core::arch::asm;

const RFLAGS_INTERRUPTS_ON: u64 = 1 << 9;

/// Keeps interrupts off until it is dropped, then restores the earlier state.
#[must_use]
pub struct InterruptGuard {
    were_enabled: bool,
}

impl InterruptGuard {
    pub fn new() -> Self {
        let rflags: u64;
        // SAFETY: this only reads the flags.
        unsafe { asm!("pushfq", "pop {}", out(reg) rflags, options(preserves_flags)) };
        disable_interrupts();
        Self {
            were_enabled: rflags & RFLAGS_INTERRUPTS_ON != 0,
        }
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        if self.were_enabled {
            // SAFETY: interrupts were on when the guard was made.
            unsafe { enable_interrupts() };
        }
    }
}

/// Hold interrupts back.
pub fn disable_interrupts() {
    // SAFETY: masking interrupts is always allowed in ring 0. Without `nomem`,
    // the compiler keeps memory accesses on their side of it.
    unsafe { asm!("cli", options(nostack)) };
}

/// Let interrupts through.
///
/// # Safety
/// There must be a handler for every interrupt, and the caller must not hold
/// anything that a handler or another task needs.
pub unsafe fn enable_interrupts() {
    // SAFETY: the caller guarantees that interrupts can be handled. Without
    // `nomem`, the compiler keeps memory accesses on their side of it.
    unsafe { asm!("sti", options(nostack)) };
}

/// Pause until the next interrupt has been handled.
pub fn wait_for_interrupt() {
    // SAFETY: this only pauses the CPU.
    unsafe { asm!("hlt", options(nostack, preserves_flags)) };
}

/// Stop for good.
pub fn halt() -> ! {
    loop {
        // SAFETY: this only stops the CPU, with nothing left that it should do.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
