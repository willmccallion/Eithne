//! Which file system a path leads to, and what can be done with it there.

use alloc::vec::Vec;

use abi::{DirEntry, Errno, Stat};
use kernel_core::file_system::{FileSystem, NodeId, NodeKind};
use kernel_core::path::AbsolutePath;

use super::devfs::DevFs;
use super::ramfs::RamFs;

static RAM_FS: RamFs = RamFs::new();

/// The directories that each file system takes the place of, the deepest first.
static MOUNTS: [(&str, &dyn FileSystem); 2] = [("/dev", &DevFs), ("/", &RAM_FS)];

/// A file or directory in one of the file systems.
#[derive(Clone, Copy)]
pub struct Location {
    pub file_system: &'static dyn FileSystem,
    pub node: NodeId,
}

/// Find what `path` leads to.
pub fn find(path: &AbsolutePath) -> Result<Location, Errno> {
    let (file_system, mut names) = MOUNTS
        .iter()
        .find_map(|&(mount, file_system)| Some((file_system, path.components_below(mount)?)))
        .ok_or(Errno::NotFound)?;
    let node = names.try_fold(file_system.root(), |directory, name| {
        file_system.lookup(directory, name)
    })?;
    Ok(Location { file_system, node })
}

/// Find the directory that `path` is in, and its name there.
fn find_parent(path: &AbsolutePath) -> Result<(Location, &str), Errno> {
    let (directory, name) = path.split_last().ok_or(Errno::InvalidArgument)?;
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
