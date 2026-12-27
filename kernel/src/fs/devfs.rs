//! Devices as files.

use alloc::vec;
use alloc::vec::Vec;

use abi::{DirEntry, Errno, FileType, Stat};
use kernel_core::file_system::{FileSystem, NodeId, NodeKind};

use crate::console;

const ROOT: NodeId = NodeId(0);
const CONSOLE: NodeId = NodeId(1);
const CONSOLE_NAME: &str = "console";

/// A directory with a file for each device, which programs cannot change.
pub struct DevFs;

const fn require_directory(node: NodeId) -> Result<(), Errno> {
    match node {
        ROOT => Ok(()),
        CONSOLE => Err(Errno::NotADirectory),
        _ => Err(Errno::NotFound),
    }
}

const fn require_device(node: NodeId) -> Result<(), Errno> {
    match node {
        ROOT => Err(Errno::IsADirectory),
        CONSOLE => Ok(()),
        _ => Err(Errno::NotFound),
    }
}

impl FileSystem for DevFs {
    fn root(&self) -> NodeId {
        ROOT
    }

    fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        require_directory(directory)?;
        if name == CONSOLE_NAME {
            Ok(CONSOLE)
        } else {
            Err(Errno::NotFound)
        }
    }

    fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        let file_type = match node {
            ROOT => FileType::Directory,
            CONSOLE => FileType::CharDevice,
            _ => return Err(Errno::NotFound),
        };
        Ok(Stat::new(node.0, 0, file_type))
    }

    fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        require_directory(directory)?;
        let console = DirEntry::new(CONSOLE.0, FileType::CharDevice, CONSOLE_NAME);
        Ok(vec![console.ok_or(Errno::NameTooLong)?])
    }

    fn read_at(&self, node: NodeId, _offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        require_device(node)?;
        console::read(target)
    }

    fn write_at(&self, node: NodeId, _offset: u64, source: &[u8]) -> Result<usize, Errno> {
        require_device(node)?;
        console::write(source);
        Ok(source.len())
    }

    fn truncate(&self, node: NodeId) -> Result<(), Errno> {
        require_device(node)
    }

    fn create(&self, _directory: NodeId, _name: &str, _kind: NodeKind) -> Result<NodeId, Errno> {
        Err(Errno::PermissionDenied)
    }

    fn unlink(&self, _directory: NodeId, _name: &str) -> Result<(), Errno> {
        Err(Errno::PermissionDenied)
    }

    /// Devices are never deleted.
    fn hold(&self, _node: NodeId) -> Result<(), Errno> {
        Ok(())
    }

    fn release(&self, _node: NodeId) {}
}
