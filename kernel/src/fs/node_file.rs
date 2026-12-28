//! Open files that are in a file system.

use core::ops::Range;

use abi::{Errno, FileType, OpenFlags, Stat};
use kernel_core::file_system::{NodeKind, WriteStart};
use kernel_core::path::AbsolutePath;

use super::mount::{Location, create, find};
use crate::sync::Mutex;

/// An open file or device, or a directory that is open for reading.
pub struct NodeFile {
    node: HeldNode,
    flags: OpenFlags,
    /// Where the next read or write starts. Devices have no position.
    position: Option<Mutex<u64>>,
}

/// Keeps a node from being deleted.
struct HeldNode(Location);

impl HeldNode {
    fn new(location: Location) -> Result<Self, Errno> {
        location.file_system.hold(location.node)?;
        Ok(Self(location))
    }

    fn open(path: &AbsolutePath) -> Result<Self, Errno> {
        Self::new(find(path)?)
    }

    fn open_or_create(path: &AbsolutePath) -> Result<Self, Errno> {
        // Other programs can create and delete the file between these steps.
        loop {
            match Self::open(path) {
                Err(Errno::NotFound) => {}
                opened => return opened,
            }
            match create(path, NodeKind::File) {
                Ok(()) | Err(Errno::AlreadyExists) => {}
                Err(errno) => return Err(errno),
            }
        }
    }

    fn stat(&self) -> Result<Stat, Errno> {
        self.0.file_system.stat(self.0.node)
    }

    fn truncate(&self) -> Result<(), Errno> {
        self.0.file_system.truncate(self.0.node)
    }

    fn read_at(&self, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        self.0.file_system.read_at(self.0.node, offset, target)
    }

    fn write(&self, start: WriteStart, source: &[u8]) -> Result<Range<u64>, Errno> {
        self.0.file_system.write(self.0.node, start, source)
    }
}

impl Drop for HeldNode {
    fn drop(&mut self) {
        self.0.file_system.release(self.0.node);
    }
}

impl NodeFile {
    pub fn open(path: &AbsolutePath, flags: OpenFlags) -> Result<Self, Errno> {
        let node = if flags.contains(OpenFlags::CREATE) {
            HeldNode::open_or_create(path)?
        } else {
            HeldNode::open(path)?
        };
        let file_type = node.stat()?.file_type;
        if flags.is_writable() && file_type == FileType::Directory {
            return Err(Errno::IsADirectory);
        }
        if flags.is_writable() && flags.contains(OpenFlags::TRUNCATE) {
            node.truncate()?;
        }
        let position = (file_type != FileType::CharDevice).then(|| Mutex::new(0));
        Ok(Self {
            node,
            flags,
            position,
        })
    }

    pub fn stat(&self) -> Result<Stat, Errno> {
        self.node.stat()
    }

    /// Whether a read waits if there is nothing to read yet.
    pub const fn waits_for_input(&self) -> bool {
        self.position.is_none()
    }

    pub fn read(&self, target: &mut [u8]) -> Result<usize, Errno> {
        if !self.flags.is_readable() {
            return Err(Errno::PermissionDenied);
        }
        let Some(position) = &self.position else {
            return self.node.read_at(0, target);
        };
        let mut position = position.lock();
        let length = self.node.read_at(*position, target)?;
        *position += length as u64;
        Ok(length)
    }

    pub fn write(&self, source: &[u8]) -> Result<usize, Errno> {
        if !self.flags.is_writable() {
            return Err(Errno::PermissionDenied);
        }
        let Some(position) = &self.position else {
            let written = self.node.write(WriteStart::Offset(0), source)?;
            return Ok(written.end as usize);
        };
        let mut position = position.lock();
        let start = if self.flags.contains(OpenFlags::APPEND) {
            WriteStart::End
        } else {
            WriteStart::Offset(*position)
        };
        let written = self.node.write(start, source)?;
        *position = written.end;
        Ok((written.end - written.start) as usize)
    }
}
