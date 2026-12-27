//! Kernel pipe — a unidirectional in-memory byte stream.
//!
//! One end writes, the other reads. Blocking when the buffer is empty (read)
//! or full (write). Reference-counted so that fork gives both parent and child
//! independent handles that share the underlying buffer.

extern crate alloc;

use alloc::collections::BTreeMap;

use abi::{Errno, Signal};

use crate::println;
use crate::process::signal::signal_current;
use crate::sched::WaitQueue;
use crate::sync::{IrqSpinlock, Once};

/// Unique identifier for a pipe instance in the global table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PipeId(pub u64);

/// Which end of the pipe a handle refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeEnd {
    Read,
    Write,
}

/// A handle to one end of a pipe, stored in per-task fd tables.
#[derive(Debug, Clone, Copy)]
pub struct PipeHandle {
    pub pipe_id: PipeId,
    pub end: PipeEnd,
}

const PIPE_BUF_SIZE: usize = 4096;

struct PipeInner {
    buf: [u8; PIPE_BUF_SIZE],
    /// Next position to read from.
    read_pos: usize,
    /// Next position to write to.
    write_pos: usize,
    /// Number of bytes currently in the buffer.
    count: usize,
    /// Number of open read-end handles.
    readers: usize,
    /// Number of open write-end handles.
    writers: usize,
}

impl PipeInner {
    const fn new() -> Self {
        Self {
            buf: [0u8; PIPE_BUF_SIZE],
            read_pos: 0,
            write_pos: 0,
            count: 0,
            readers: 1,
            writers: 1,
        }
    }

    /// Copy up to `dst.len()` bytes out of the ring buffer.
    fn read_into(&mut self, dst: &mut [u8]) -> usize {
        let n = dst.len().min(self.count);
        for byte in &mut dst[..n] {
            *byte = self.buf[self.read_pos];
            self.read_pos = (self.read_pos + 1) % PIPE_BUF_SIZE;
        }
        self.count -= n;
        n
    }

    /// Copy up to `src.len()` bytes into the ring buffer.
    fn write_from(&mut self, src: &[u8]) -> usize {
        let space = PIPE_BUF_SIZE - self.count;
        let n = src.len().min(space);
        for &byte in &src[..n] {
            self.buf[self.write_pos] = byte;
            self.write_pos = (self.write_pos + 1) % PIPE_BUF_SIZE;
        }
        self.count += n;
        n
    }
}

struct PipeTable {
    pipes: BTreeMap<u64, PipeInner>,
    next_id: u64,
}

static PIPES: Once<IrqSpinlock<PipeTable>> = Once::new();

/// Where tasks wait for data or space in a pipe, or for its other end to close.
static PIPE_CHANGED: WaitQueue = WaitQueue::new();

pub fn init() {
    let _ = PIPES.call_once(|| {
        IrqSpinlock::new(PipeTable {
            pipes: BTreeMap::new(),
            next_id: 1,
        })
    });
    println!("[pipe] pipe subsystem initialized");
}

/// Create a new pipe, returning (read_handle, write_handle).
pub fn pipe_create() -> Option<(PipeHandle, PipeHandle)> {
    let table = PIPES.get()?;
    let mut guard = table.lock();
    let id = guard.next_id;
    guard.next_id += 1;
    let _ = guard.pipes.insert(id, PipeInner::new());
    Some((
        PipeHandle {
            pipe_id: PipeId(id),
            end: PipeEnd::Read,
        },
        PipeHandle {
            pipe_id: PipeId(id),
            end: PipeEnd::Write,
        },
    ))
}

/// Read from a pipe. Blocks if the buffer is empty and writers still exist.
/// Returns 0 (EOF) when all writers have closed.
pub fn pipe_read(id: PipeId, buf: &mut [u8]) -> Result<usize, Errno> {
    let length = PIPE_CHANGED.wait_until(|| poll_read(id, buf).transpose())??;
    PIPE_CHANGED.wake_all();
    Ok(length)
}

/// Read what there is. `None` if that is nothing yet.
fn poll_read(id: PipeId, buf: &mut [u8]) -> Result<Option<usize>, Errno> {
    let mut table = PIPES.get().ok_or(Errno::Io)?.lock();
    let pipe = table.pipes.get_mut(&id.0).ok_or(Errno::InvalidArgument)?;
    if pipe.count == 0 && pipe.writers > 0 {
        return Ok(None);
    }
    Ok(Some(pipe.read_into(buf)))
}

/// Write to a pipe. Blocks if the buffer is full and readers still exist.
/// Returns `BrokenPipe` when all readers have closed.
pub fn pipe_write(id: PipeId, buf: &[u8]) -> Result<usize, Errno> {
    let mut written = 0;
    while written < buf.len() {
        let piece = PIPE_CHANGED.wait_until(|| poll_write(id, &buf[written..]).transpose());
        match piece.flatten() {
            Ok(length) => written += length,
            // The caller has to know about the bytes that are already gone.
            Err(Errno::Interrupted) if written > 0 => break,
            Err(errno) => return Err(errno),
        }
        PIPE_CHANGED.wake_all();
    }
    Ok(written)
}

/// Write as much as there is space for. `None` if there is none yet.
fn poll_write(id: PipeId, buf: &[u8]) -> Result<Option<usize>, Errno> {
    let mut table = PIPES.get().ok_or(Errno::Io)?.lock();
    let pipe = table.pipes.get_mut(&id.0).ok_or(Errno::InvalidArgument)?;
    if pipe.readers == 0 {
        drop(table);
        let _ = signal_current(Signal::BrokenPipe);
        return Err(Errno::BrokenPipe);
    }
    let length = pipe.write_from(buf);
    Ok((length > 0).then_some(length))
}

/// Close one end of a pipe. The pipe goes away with the last end.
pub fn pipe_close(handle: PipeHandle) {
    let Some(table) = PIPES.get() else {
        return;
    };
    {
        let mut guard = table.lock();
        let Some(pipe) = guard.pipes.get_mut(&handle.pipe_id.0) else {
            return;
        };
        match handle.end {
            PipeEnd::Read => pipe.readers = pipe.readers.saturating_sub(1),
            PipeEnd::Write => pipe.writers = pipe.writers.saturating_sub(1),
        }
        if pipe.readers == 0 && pipe.writers == 0 {
            let _ = guard.pipes.remove(&handle.pipe_id.0);
        }
    }
    PIPE_CHANGED.wake_all();
}

/// Increment the refcount for a pipe end. Called during fork's fd table clone.
///
/// SAFETY: This acquires the PIPES lock but NOT the scheduler lock, so it is
/// safe to call while the scheduler lock is already held (lock ordering:
/// scheduler → PIPES).
pub fn pipe_clone(handle: &PipeHandle) {
    let Some(table) = PIPES.get() else {
        return;
    };
    let mut guard = table.lock();
    let Some(pipe) = guard.pipes.get_mut(&handle.pipe_id.0) else {
        return;
    };

    match handle.end {
        PipeEnd::Read => pipe.readers += 1,
        PipeEnd::Write => pipe.writers += 1,
    }
}
