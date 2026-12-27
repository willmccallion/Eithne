extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use abi::Errno;

use crate::fs::traits::FileHandle;
use crate::fs::vfs;
use crate::ipc::pipe::{PipeHandle, pipe_clone};

const MAX_FDS: usize = 256;

/// The kind of resource backing a file descriptor.
#[derive(Clone, Copy)]
pub enum FdKind {
    Vfs(FileHandle),
    Pipe(PipeHandle),
}

pub struct FdTable {
    entries: Vec<Option<FdKind>>,
}

impl FdTable {
    /// Create an fd table with fd 0/1/2 reserved for stdio.
    ///
    /// These slots are marked as `None` — stdio fds are handled specially
    /// by the syscall layer and never go through the VFS.
    pub fn new_with_stdio() -> Self {
        Self {
            entries: vec![None, None, None],
        }
    }

    /// Allocate the first available fd slot and store a VFS handle.
    pub fn alloc_fd(&mut self, handle: FileHandle) -> Result<usize, Errno> {
        self.alloc_fd_kind(FdKind::Vfs(handle))
    }

    /// Allocate the first available fd slot and store a pipe handle.
    pub fn alloc_fd_pipe(&mut self, handle: PipeHandle) -> Result<usize, Errno> {
        self.alloc_fd_kind(FdKind::Pipe(handle))
    }

    /// Internal: allocate first free fd >= 3.
    fn alloc_fd_kind(&mut self, kind: FdKind) -> Result<usize, Errno> {
        // Look for the first None slot at index >= 3 (skip stdio).
        for (i, slot) in self.entries.iter_mut().enumerate() {
            if i < 3 {
                continue;
            }
            if slot.is_none() {
                *slot = Some(kind);
                return Ok(i);
            }
        }

        // No free slot — extend if under the limit.
        let new_fd = self.entries.len();
        if new_fd >= MAX_FDS {
            return Err(Errno::NoMemory);
        }
        self.entries.push(Some(kind));
        Ok(new_fd)
    }

    /// Get the kind of resource at `fd`.
    ///
    /// Returns:
    /// - `Ok(Some(kind))` if the slot is occupied
    /// - `Ok(None)` if the slot is empty and fd <= 2 (default stdio)
    /// - `Err(InvalidArgument)` if the slot is empty and fd > 2 (not open)
    pub fn get_kind(&self, fd: usize) -> Result<Option<FdKind>, Errno> {
        match self.entries.get(fd).copied().flatten() {
            None if fd > 2 => Err(Errno::InvalidArgument),
            kind => Ok(kind),
        }
    }

    /// Close an fd, returning its kind so the caller can close the
    /// underlying resource (VFS handle or pipe) outside the scheduler lock.
    pub fn close(&mut self, fd: usize) -> Result<FdKind, Errno> {
        let slot = self.entries.get_mut(fd).ok_or(Errno::InvalidArgument)?;
        slot.take().ok_or(Errno::InvalidArgument)
    }

    /// Clone the entire fd table (used by fork).
    ///
    /// For pipe entries, increments the refcount in the global pipe table.
    /// For VFS entries, creates independent file handles via `vfs::dup`.
    /// This acquires the PIPES / VFS locks but NOT the scheduler lock, so
    /// it is safe to call while the scheduler lock is already held. A file
    /// that cannot be duplicated is not open in the copy.
    pub fn clone_table(&self) -> Self {
        let duplicate = |kind: FdKind| match kind {
            FdKind::Pipe(handle) => {
                pipe_clone(&handle);
                Some(kind)
            }
            FdKind::Vfs(handle) => vfs::dup(handle).ok().map(FdKind::Vfs),
        };
        Self {
            entries: self
                .entries
                .iter()
                .map(|slot| slot.and_then(duplicate))
                .collect(),
        }
    }

    /// Place an entry at a specific fd slot (used by dup2).
    ///
    /// Extends the entries vector if needed. Returns the evicted entry's
    /// kind (if any) so the caller can close it outside the scheduler lock.
    pub fn set_fd(&mut self, fd: usize, kind: FdKind) -> Option<FdKind> {
        // Extend if necessary.
        while self.entries.len() <= fd {
            self.entries.push(None);
        }
        self.entries[fd].replace(kind)
    }

    /// Drain all open fds, returning their kinds.
    ///
    /// Used during process exit to extract all resources for cleanup
    /// outside the scheduler lock.
    pub fn drain_all(&mut self) -> Vec<FdKind> {
        self.entries.drain(..).flatten().collect()
    }
}
