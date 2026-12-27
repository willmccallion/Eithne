//! Interrupt masking, and a spinlock that masks interrupts while it is held.
//!
//! On one CPU, a lock whose holder can be interrupted deadlocks as soon as the
//! interrupt, or a task it switches to, wants the same lock.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

const RFLAGS_INTERRUPTS_ON: u64 = 1 << 9;

/// Keeps interrupts off until it is dropped, then restores the earlier state.
#[must_use]
pub struct InterruptGuard {
    were_enabled: bool,
}

impl InterruptGuard {
    pub fn new() -> Self {
        let rflags: u64;
        // SAFETY: masking interrupts is always allowed in ring 0. Without
        // `nomem`, the compiler keeps memory accesses on their side of it.
        unsafe { asm!("pushfq", "pop {}", "cli", out(reg) rflags) };
        Self {
            were_enabled: rflags & RFLAGS_INTERRUPTS_ON != 0,
        }
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        if self.were_enabled {
            // SAFETY: interrupts were on when the guard was made.
            unsafe { asm!("sti", options(nostack)) };
        }
    }
}

pub struct IrqSpinlock<T: ?Sized> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

unsafe impl<T: ?Sized + Send> Sync for IrqSpinlock<T> {}
unsafe impl<T: ?Sized + Send> Send for IrqSpinlock<T> {}

impl<T> IrqSpinlock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    pub fn lock(&self) -> IrqSpinlockGuard<'_, T> {
        let interrupts_off = InterruptGuard::new();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            while self.locked.load(Ordering::Relaxed) {
                spin_loop();
            }
        }
        IrqSpinlockGuard {
            lock: self,
            _interrupts_off: interrupts_off,
        }
    }
}

pub struct IrqSpinlockGuard<'a, T: ?Sized> {
    lock: &'a IrqSpinlock<T>,
    /// Dropped after the lock is released.
    _interrupts_off: InterruptGuard,
}

impl<T: ?Sized> Deref for IrqSpinlockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> DerefMut for IrqSpinlockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for IrqSpinlockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}
