//! Pipes, which pass on what is written at one end to whoever reads at the
//! other.

use alloc::sync::Arc;

use abi::{Errno, Signal};
use kernel_core::fallible::try_share;
use kernel_core::ring_buffer::RingBuffer;

use crate::mm::addr::PAGE_SIZE;
use crate::process::signal::signal_current;
use crate::sched::WaitQueue;
use crate::sync::IrqSpinlock;

/// How many bytes can wait to be read. The rest of a pipe fits on the page too.
const CAPACITY: usize = PAGE_SIZE - 64;

struct Pipe {
    state: IrqSpinlock<PipeState>,
    /// Where tasks wait for bytes, for space, or for the other end to close.
    changed: WaitQueue,
}

struct PipeState {
    unread: RingBuffer<CAPACITY>,
    has_reader: bool,
    has_writer: bool,
}

const REFERENCE_COUNTS_SIZE: usize = 2 * size_of::<usize>();
const _: () = assert!(size_of::<Pipe>() + REFERENCE_COUNTS_SIZE <= PAGE_SIZE);

/// The end of a pipe that is read from.
///
/// Dropping it closes it. The scheduler must not be locked then, because that
/// wakes tasks.
pub struct PipeReader(Arc<Pipe>);

/// The end of a pipe that is written to, closed like a [`PipeReader`].
pub struct PipeWriter(Arc<Pipe>);

/// Create a pipe.
pub fn open_pipe() -> Result<(PipeReader, PipeWriter), Errno> {
    let pipe = try_share(Pipe {
        state: IrqSpinlock::new(PipeState {
            unread: RingBuffer::new(),
            has_reader: true,
            has_writer: true,
        }),
        changed: WaitQueue::new(),
    })?;
    Ok((PipeReader(Arc::clone(&pipe)), PipeWriter(pipe)))
}

impl PipeReader {
    /// Read what there is, waiting until there is something. Returns 0 when
    /// everything was read and the other end is closed.
    pub fn read(&self, target: &mut [u8]) -> Result<usize, Errno> {
        let Pipe { state, changed } = &*self.0;
        let length = changed.wait_until(|| state.lock().read(target))?;
        changed.wake_all();
        Ok(length)
    }
}

impl PipeWriter {
    /// Write everything, waiting for space as often as necessary. Returns less
    /// if a signal comes or the other end closes meanwhile.
    pub fn write(&self, source: &[u8]) -> Result<usize, Errno> {
        let mut written = 0;
        while written < source.len() {
            match self.write_some(&source[written..]) {
                Ok(length) => written += length,
                Err(_) if written > 0 => break,
                Err(errno) => return Err(errno),
            }
        }
        Ok(written)
    }

    /// Write as much as fits, waiting until there is any space.
    fn write_some(&self, source: &[u8]) -> Result<usize, Errno> {
        let Pipe { state, changed } = &*self.0;
        let written = changed.wait_until(|| state.lock().write(source))?;
        if written == Err(Errno::BrokenPipe) {
            // The error tells the program as well, if it ignores the signal.
            let _ = signal_current(Signal::BrokenPipe);
        }
        changed.wake_all();
        written
    }
}

impl PipeState {
    /// `None` if the reader has to wait.
    fn read(&mut self, target: &mut [u8]) -> Option<usize> {
        let length = self.unread.read(target);
        (length > 0 || !self.has_writer).then_some(length)
    }

    /// `None` if the writer has to wait.
    fn write(&mut self, source: &[u8]) -> Option<Result<usize, Errno>> {
        if !self.has_reader {
            return Some(Err(Errno::BrokenPipe));
        }
        let length = self.unread.write(source);
        (length > 0).then_some(Ok(length))
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        self.0.state.lock().has_reader = false;
        self.0.changed.wake_all();
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        self.0.state.lock().has_writer = false;
        self.0.changed.wake_all();
    }
}
