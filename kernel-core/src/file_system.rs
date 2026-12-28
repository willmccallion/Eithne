//! What the kernel needs from a file system.

use alloc::vec::Vec;
use core::ops::Range;

use abi::{DirEntry, Errno, Stat};

/// Identifies a file or directory in its file system.
///
/// A file system never uses the number of a deleted file again, so an old one
/// leads to [`Errno::NotFound`], not to another file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(pub u64);

/// What can be created in a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
}

/// Where in a file a write starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteStart {
    /// This many bytes after the start of the file.
    Offset(u64),
    /// Behind everything that the file holds by then.
    End,
}

impl WriteStart {
    /// The offset that this is in a file of `size` bytes.
    #[must_use]
    pub const fn in_file_of(self, size: u64) -> u64 {
        match self {
            Self::Offset(offset) => offset,
            Self::End => size,
        }
    }
}

/// Files and directories, wherever they are stored.
///
/// Every method that takes a node fails with [`Errno::NotFound`] if it was
/// deleted.
pub trait FileSystem: Sync {
    /// The directory that contains everything else.
    fn root(&self) -> NodeId;

    /// Finds a name in a directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::NotADirectory`].
    fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno>;

    /// Describes a node.
    ///
    /// # Errors
    /// [`Errno::NotFound`].
    fn stat(&self, node: NodeId) -> Result<Stat, Errno>;

    /// Lists a directory, in any order.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`] and [`Errno::NoMemory`].
    fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno>;

    /// Fills `target` from `offset` on, and returns how much it filled, which
    /// is less at the end of the file. Devices may wait for input.
    ///
    /// # Errors
    /// [`Errno::IsADirectory`], and [`Errno::Interrupted`] if a signal ends the
    /// wait.
    fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno>;

    /// Stores `source` from `start` on, making the file longer if need be, and
    /// returns which part of the file it stored. Nobody else can write between
    /// finding the end of the file and storing something there.
    ///
    /// # Errors
    /// [`Errno::IsADirectory`], [`Errno::NoSpace`], [`Errno::NoMemory`], and
    /// [`Errno::PermissionDenied`] if the file system never allows it.
    fn write(&self, node: NodeId, start: WriteStart, source: &[u8]) -> Result<Range<u64>, Errno>;

    /// Deletes the contents of a file.
    ///
    /// # Errors
    /// [`Errno::IsADirectory`].
    fn truncate(&self, node: NodeId) -> Result<(), Errno>;

    /// Creates an empty file or directory.
    ///
    /// # Errors
    /// [`Errno::AlreadyExists`], [`Errno::NameTooLong`], [`Errno::NoSpace`],
    /// [`Errno::NoMemory`], and [`Errno::PermissionDenied`] if the file system
    /// never allows it.
    fn create(&self, directory: NodeId, name: &str, kind: NodeKind) -> Result<NodeId, Errno>;

    /// Removes a file from its directory. It is deleted once nobody holds it.
    ///
    /// # Errors
    /// [`Errno::IsADirectory`], and [`Errno::PermissionDenied`] if the file
    /// system never allows it.
    fn unlink(&self, directory: NodeId, name: &str) -> Result<(), Errno>;

    /// Keeps a node from being deleted until [`release`](Self::release).
    ///
    /// # Errors
    /// [`Errno::NotFound`].
    fn hold(&self, node: NodeId) -> Result<(), Errno>;

    /// Ends one [`hold`](Self::hold).
    fn release(&self, node: NodeId);
}
