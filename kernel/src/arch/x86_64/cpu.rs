//! Control of the CPU itself.

use core::arch::asm;

/// Execute a single `hlt` instruction.
///
/// Suspends the CPU until the next interrupt arrives.  Unlike `halt()` in the
/// arch facade, this returns after the interrupt is handled, allowing a loop
/// body to yield back to the scheduler.
#[inline]
pub fn halt_once() {
    unsafe {
        asm!("hlt", options(nomem, nostack, preserves_flags));
    }
}
