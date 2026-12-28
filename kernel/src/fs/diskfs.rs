//! The file system on the disk.

use alloc::vec::Vec;
use core::ops::Range;

use abi::{DirEntry, Errno, Stat};
use kernel_core::block_device::BlockDevice;
use kernel_core::ext2::{Ext2, MountError};
use kernel_core::file_system::{FileSystem, NodeId, NodeKind, WriteStart};

use crate::println;
use crate::sync::Mutex;
use crate::sync::mutex::MutexGuard;

pub struct DiskFs {
    files: Mutex<Ext2<'static>>,
    root: NodeId,
}

impl DiskFs {
    pub fn mount(device: &'static dyn BlockDevice) -> Result<Self, MountError> {
        let files = Ext2::mount(device)?;
        if !files.was_clean() {
            println!("[disk] was not unmounted, so it should be checked");
        }
        Ok(Self {
            root: files.root(),
            files: Mutex::new(files),
        })
    }

    /// Complete everything on the disk. Nobody can use it as long as the guard
    /// exists.
    pub fn unmount(&self) -> MutexGuard<'_, Ext2<'static>> {
        let mut files = self.files.lock();
        if let Err(errno) = files.unmount() {
            println!("[disk] cannot be unmounted: {errno:?}");
        }
        files
    }
}

impl FileSystem for DiskFs {
    fn root(&self) -> NodeId {
        self.root
    }

    fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        self.files.lock().lookup(directory, name)
    }

    fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        self.files.lock().stat(node)
    }

    fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        self.files.lock().read_directory(directory)
    }

    fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        self.files.lock().read_at(node, offset, target)
    }

    fn write(&self, node: NodeId, start: WriteStart, source: &[u8]) -> Result<Range<u64>, Errno> {
        let (offset, length) = self.files.lock().write(node, start, source)?;
        Ok(offset..offset + length as u64)
    }

    fn truncate(&self, node: NodeId) -> Result<(), Errno> {
        self.files.lock().truncate(node)
    }

    fn create(&self, directory: NodeId, name: &str, kind: NodeKind) -> Result<NodeId, Errno> {
        self.files.lock().create(directory, name, kind)
    }

    fn unlink(&self, directory: NodeId, name: &str) -> Result<(), Errno> {
        self.files.lock().unlink(directory, name)
    }

    fn hold(&self, node: NodeId) -> Result<(), Errno> {
        self.files.lock().hold(node)
    }

    fn release(&self, node: NodeId) {
        if let Err(errno) = self.files.lock().release(node) {
            println!("[disk] cannot delete a file: {errno:?}");
        }
    }
}
