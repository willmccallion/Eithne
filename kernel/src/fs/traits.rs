extern crate alloc;
use alloc::vec::Vec;

use abi::{DirEntry, Errno, OpenFlags, Stat};

/// Opaque handle to an open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileHandle(pub u64);

/// A mounted filesystem.
///
/// Each filesystem implementation (ramfs, ext4, fat32, etc.) implements this trait.
pub trait FileSystem {
    /// Return the filesystem type name.
    fn name(&self) -> &'static str;

    /// Open a file by path within this filesystem.
    fn open(&self, path: &str, flags: OpenFlags) -> Result<FileHandle, Errno>;

    /// Read from an open file.
    fn read(&self, handle: FileHandle, buf: &mut [u8]) -> Result<usize, Errno>;

    /// Write to an open file.
    fn write(&self, handle: FileHandle, buf: &[u8]) -> Result<usize, Errno>;

    /// Close an open file handle.
    fn close(&self, handle: FileHandle) -> Result<(), Errno>;

    /// Duplicate an open file handle.
    ///
    /// Creates a new independent handle pointing to the same file with the
    /// same flags. The new handle has its own cursor position (copied from
    /// the original at the time of the dup).
    fn dup(&self, handle: FileHandle) -> Result<FileHandle, Errno>;

    /// Get file metadata.
    fn stat(&self, path: &str) -> Result<Stat, Errno>;

    /// List directory entries.
    fn readdir(&self, path: &str) -> Result<Vec<DirEntry>, Errno>;

    /// Create a directory.
    fn mkdir(&self, path: &str) -> Result<(), Errno>;

    /// Remove a file.
    fn unlink(&self, path: &str) -> Result<(), Errno>;
}
