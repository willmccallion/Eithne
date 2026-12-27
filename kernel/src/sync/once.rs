//! Values that the boot code sets and that never change again.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, Ordering};

const EMPTY: u8 = 0;
const BEING_SET: u8 = 1;
const SET: u8 = 2;

/// A place for a value that can be set only once.
pub struct Once<T> {
    state: AtomicU8,
    value: UnsafeCell<Option<T>>,
}

// SAFETY: `set` writes only while the state keeps everything else away from the
// value. After that, tasks share it, and any of them may have set it.
unsafe impl<T: Send + Sync> Sync for Once<T> {}

impl<T> Once<T> {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            value: UnsafeCell::new(None),
        }
    }

    /// Set the value, unless it has one, and return it.
    pub fn set(&self, value: T) -> Option<&T> {
        let is_empty = self
            .state
            .compare_exchange(EMPTY, BEING_SET, Ordering::Acquire, Ordering::Relaxed)
            .is_ok();
        if is_empty {
            // SAFETY: only one caller finds the place empty, and nothing reads
            // it before the state changes again.
            unsafe { *self.value.get() = Some(value) };
            self.state.store(SET, Ordering::Release);
        }
        self.get()
    }

    /// The value, if it is set.
    pub fn get(&self) -> Option<&T> {
        if self.state.load(Ordering::Acquire) != SET {
            return None;
        }
        // SAFETY: nothing writes to the value once it is set.
        unsafe { &*self.value.get() }.as_ref()
    }
}
