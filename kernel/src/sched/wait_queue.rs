//! Waiting for something to happen.

use abi::Errno;

use super::{Leave, SCHEDULER, leave_current, request_switch};
use crate::arch::cpu::InterruptGuard;

/// Where tasks wait until another task or an interrupt wakes them.
///
/// It is known by its address, so it must stay in place while tasks wait.
pub struct WaitQueue {
    /// Two queues without a size could have the same address.
    _occupied: u8,
}

/// Tells wait queues apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct WaitQueueId(usize);

impl WaitQueue {
    pub const fn new() -> Self {
        Self { _occupied: 0 }
    }

    pub fn id(&self) -> WaitQueueId {
        WaitQueueId(&raw const *self as usize)
    }

    /// Block the current task until `poll` finds something, which it tries now
    /// and each time the queue is woken. Fails with `Interrupted` if a signal
    /// comes first.
    pub fn wait_until<T>(&self, mut poll: impl FnMut() -> Option<T>) -> Result<T, Errno> {
        self.wait_despite_signals(|| {
            poll().map(Ok).or_else(|| {
                let has_signal = SCHEDULER.lock().current_has_signal();
                has_signal.then_some(Err(Errno::Interrupted))
            })
        })
    }

    /// Like [`wait_until`](Self::wait_until), but signals have to wait as well.
    /// This is for waits that end soon whatever programs do.
    pub fn wait_despite_signals<T>(&self, mut poll: impl FnMut() -> Option<T>) -> T {
        // Nothing can wake the queue between a poll and the wait after it.
        let _interrupts_off = InterruptGuard::new();
        loop {
            if let Some(found) = poll() {
                return found;
            }
            leave_current(Leave::Block(self.id()));
        }
    }

    /// Let every task that waits here check again.
    pub fn wake_all(&self) {
        if SCHEDULER.lock().wake_queue(self.id()) {
            request_switch();
        }
    }
}
