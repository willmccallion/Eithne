//! Devices as files.

use alloc::vec::Vec;
use core::iter::once;
use core::ops::Range;

use abi::{DirEntry, Errno, FileType, Stat};
use kernel_core::block_device::BlockDevice;
use kernel_core::fallible::try_collect;
use kernel_core::file_system::{FileSystem, NodeId, NodeKind, WriteStart};

use crate::console;
use crate::drivers::virtio;

const ROOT: NodeId = NodeId(0);

/// A directory with a file for each device, which programs cannot change.
pub struct DevFs;

struct DeviceFile {
    node: NodeId,
    name: &'static str,
    device: Device,
}

#[derive(Clone, Copy)]
enum Device {
    Console,
    Disk(&'static dyn BlockDevice),
}

impl Device {
    const fn file_type(self) -> FileType {
        match self {
            Self::Console => FileType::CharDevice,
            Self::Disk(_) => FileType::BlockDevice,
        }
    }

    fn size(self) -> u64 {
        match self {
            Self::Console => 0,
            Self::Disk(disk) => disk.size(),
        }
    }
}

/// The devices that this machine has.
fn device_files() -> impl Iterator<Item = DeviceFile> {
    let console = DeviceFile {
        node: NodeId(1),
        name: "console",
        device: Device::Console,
    };
    let disk = virtio::disk().map(|disk| DeviceFile {
        node: NodeId(2),
        name: "disk",
        device: Device::Disk(disk),
    });
    once(console).chain(disk)
}

fn find_device(node: NodeId) -> Result<Device, Errno> {
    if node == ROOT {
        return Err(Errno::IsADirectory);
    }
    device_files()
        .find(|file| file.node == node)
        .map(|file| file.device)
        .ok_or(Errno::NotFound)
}

fn require_directory(node: NodeId) -> Result<(), Errno> {
    match find_device(node) {
        Err(Errno::IsADirectory) => Ok(()),
        Err(errno) => Err(errno),
        Ok(_) => Err(Errno::NotADirectory),
    }
}

impl FileSystem for DevFs {
    fn root(&self) -> NodeId {
        ROOT
    }

    fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        require_directory(directory)?;
        device_files()
            .find(|file| file.name == name)
            .map(|file| file.node)
            .ok_or(Errno::NotFound)
    }

    fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        if node == ROOT {
            return Ok(Stat::new(node.0, 0, FileType::Directory));
        }
        let device = find_device(node)?;
        Ok(Stat::new(node.0, device.size(), device.file_type()))
    }

    fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        require_directory(directory)?;
        try_collect(device_files().map(|file| {
            DirEntry::new(file.node.0, file.device.file_type(), file.name.as_bytes())
                .ok_or(Errno::NameTooLong)
        }))
    }

    fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        match find_device(node)? {
            Device::Console => console::read(target),
            Device::Disk(disk) => disk.read_at(offset, target),
        }
    }

    fn write(&self, node: NodeId, start: WriteStart, source: &[u8]) -> Result<Range<u64>, Errno> {
        let device = find_device(node)?;
        let offset = start.in_file_of(device.size());
        let length = match device {
            Device::Console => {
                console::write(source);
                source.len()
            }
            Device::Disk(disk) => disk.write_at(offset, source)?,
        };
        Ok(offset..offset + length as u64)
    }

    /// Devices keep what they store.
    fn truncate(&self, node: NodeId) -> Result<(), Errno> {
        find_device(node).map(drop)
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
