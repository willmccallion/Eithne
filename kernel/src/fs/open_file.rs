//! What the descriptors of a program stand for.

use abi::Errno;

use super::node_file::NodeFile;
use super::pipe::{PipeReader, PipeWriter};

/// An open file, shared by every descriptor that was copied from the same one.
///
/// Dropping it closes it. The scheduler must not be locked then, because that
/// can wake tasks.
pub enum OpenFile {
    Node(NodeFile),
    PipeReader(PipeReader),
    PipeWriter(PipeWriter),
}

impl OpenFile {
    /// Whether a read waits if there is nothing to read yet.
    pub const fn waits_for_input(&self) -> bool {
        match self {
            Self::Node(file) => file.waits_for_input(),
            Self::PipeReader(_) => true,
            Self::PipeWriter(_) => false,
        }
    }

    pub fn read(&self, target: &mut [u8]) -> Result<usize, Errno> {
        match self {
            Self::Node(file) => file.read(target),
            Self::PipeReader(reader) => reader.read(target),
            Self::PipeWriter(_) => Err(Errno::PermissionDenied),
        }
    }

    pub fn write(&self, source: &[u8]) -> Result<usize, Errno> {
        match self {
            Self::Node(file) => file.write(source),
            Self::PipeReader(_) => Err(Errno::PermissionDenied),
            Self::PipeWriter(writer) => writer.write(source),
        }
    }
}
