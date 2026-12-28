//! A lock that other tasks wait for without using the CPU.
//!
//! It is for work that takes long, such as using a disk. Interrupt handlers
//! cannot take it, and neither can a task that holds an `IrqSpinlock`.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::sched::WaitQueue;

pub struct Mutex<T> {
    is_locked: AtomicBool,
    unlocked: WaitQueue,
    data: UnsafeCell<T>,
}

// SAFETY: only the holder of the lock reaches the data, so tasks never share it.
unsafe impl<T: Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    pub const fn new(data: T) -> Self {
        Self {
            is_locked: AtomicBool::new(false),
            unlocked: WaitQueue::new(),
            data: UnsafeCell::new(data),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.unlocked.wait_despite_signals(|| self.try_lock())
    }

    fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let was_locked = self.is_locked.swap(true, Ordering::Acquire);
        (!was_locked).then_some(MutexGuard { lock: self })
    }
}

pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the guard holds the lock.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the guard holds the lock, and is borrowed mutably.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.is_locked.store(false, Ordering::Release);
        self.lock.unlocked.wake_all();
    }
}
