//! Which file system a path leads to, and what can be done with it there.

use alloc::vec::Vec;

use abi::{DirEntry, Errno, Stat};
use kernel_core::block_device::BlockDevice;
use kernel_core::ext2::MountError;
use kernel_core::file_system::{FileSystem, NodeId, NodeKind};
use kernel_core::path::AbsolutePath;

use super::devfs::DevFs;
use super::diskfs::DiskFs;
use super::ramfs::RamFs;
use crate::sync::Once;

static RAM_FS: RamFs = RamFs::new();
static DISK_FS: Once<DiskFs> = Once::new();

/// The directories that file systems outside the disk take the place of.
static MOUNTS: [(&str, &dyn FileSystem); 2] = [("/dev", &DevFs), ("/tmp", &RAM_FS)];

/// Make the files on `device` available, starting from the root directory.
pub fn mount_root(device: &'static dyn BlockDevice) -> Result<(), MountError> {
    let _ = DISK_FS.set(DiskFs::mount(device)?);
    Ok(())
}

/// Complete everything on the disk. Nobody can use it as long as what this
/// returns exists.
pub fn unmount_root() -> impl Sized {
    DISK_FS.get().map(DiskFs::unmount)
}

/// A file or directory in one of the file systems.
#[derive(Clone, Copy)]
pub struct Location {
    pub file_system: &'static dyn FileSystem,
    pub node: NodeId,
}

/// Find what `path` leads to.
pub fn find(path: &AbsolutePath) -> Result<Location, Errno> {
    let on_disk = DISK_FS.get().map(|disk| ("/", disk as &dyn FileSystem));
    let (file_system, mut names) = MOUNTS
        .into_iter()
        .chain(on_disk)
        .find_map(|(mount, file_system)| Some((file_system, path.components_below(mount)?)))
        .ok_or(Errno::NotFound)?;
    let node = names.try_fold(file_system.root(), |directory, name| {
        file_system.lookup(directory, name)
    })?;
    Ok(Location { file_system, node })
}

/// Find the directory that `path` is in, and its name there.
fn find_parent(path: &AbsolutePath) -> Result<(Location, &str), Errno> {
    let (directory, name) = path.split_last()?;
    Ok((find(&directory)?, name))
}

pub fn stat(path: &AbsolutePath) -> Result<Stat, Errno> {
    let Location { file_system, node } = find(path)?;
    file_system.stat(node)
}

pub fn read_directory(path: &AbsolutePath) -> Result<Vec<DirEntry>, Errno> {
    let Location { file_system, node } = find(path)?;
    file_system.read_directory(node)
}

/// Create an empty file or directory.
pub fn create(path: &AbsolutePath, kind: NodeKind) -> Result<(), Errno> {
    let (parent, name) = find_parent(path)?;
    let _ = parent.file_system.create(parent.node, name, kind)?;
    Ok(())
}

/// Remove a file from its directory.
pub fn unlink(path: &AbsolutePath) -> Result<(), Errno> {
    let (parent, name) = find_parent(path)?;
    parent.file_system.unlink(parent.node, name)
}
