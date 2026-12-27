//! What the descriptors of a program stand for.

use abi::Errno;

use super::pipe::{PipeReader, PipeWriter};
use super::vfs::StoredFile;
use crate::console;

/// An open file, shared by every descriptor that was copied from the same one.
///
/// Dropping it closes it. The scheduler must not be locked then, because that
/// can wake tasks.
pub enum OpenFile {
    Console,
    Stored(StoredFile),
    PipeReader(PipeReader),
    PipeWriter(PipeWriter),
}

impl OpenFile {
    /// Whether a read waits if there is nothing to read yet.
    pub const fn waits_for_input(&self) -> bool {
        matches!(self, Self::Console | Self::PipeReader(_))
    }

    pub fn read(&self, target: &mut [u8]) -> Result<usize, Errno> {
        match self {
            Self::Console => console::read(target),
            Self::Stored(file) => file.read(target),
            Self::PipeReader(reader) => reader.read(target),
            Self::PipeWriter(_) => Err(Errno::PermissionDenied),
        }
    }

    pub fn write(&self, source: &[u8]) -> Result<usize, Errno> {
        match self {
            Self::Console => {
                console::write(source);
                Ok(source.len())
            }
            Self::Stored(file) => file.write(source),
            Self::PipeReader(_) => Err(Errno::PermissionDenied),
            Self::PipeWriter(writer) => writer.write(source),
        }
    }
}
