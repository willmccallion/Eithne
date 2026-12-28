//! The ext2 file system, which other systems can read, write and check too.
//!
//! Everything is written to the disk right away, in an order that keeps it
//! usable if the machine stops in between. What is lost then is only free
//! space, which a check of the disk finds again.

mod contents;
mod directory;
mod groups;
mod inode;
mod record;
mod superblock;
#[cfg(test)]
mod tests;
mod volume;

use alloc::vec::Vec;
use core::fmt;

use abi::{DirEntry, Errno, FileType, NAME_MAX, Stat};

use crate::block_device::BlockDevice;
use crate::fallible::{try_push, try_zeros};
use crate::file_system::{NodeId, NodeKind, WriteStart};
use directory::NewEntry;
use groups::Groups;
use inode::{INODE_BYTES, Inode, InodeNumber};
use record::Record;
pub use superblock::MountError;
use superblock::{Geometry, Superblock};
use volume::Volume;

/// How many names can lead to an inode. Each directory in another one has a
/// name for that.
const LINK_COUNT_MAX: u16 = 32_000;

/// A disk with an ext2 file system.
///
/// Its methods work like those of the [`FileSystem`] trait.
///
/// [`FileSystem`]: crate::file_system::FileSystem
pub struct Ext2<'disk> {
    volume: Volume<'disk>,
    superblock: Superblock,
    geometry: Geometry,
    groups: Groups,
    root: NodeId,
    /// Whether nothing was left unfinished when the disk was last used.
    was_clean: bool,
    held: Vec<HeldInode>,
}

struct HeldInode {
    number: InodeNumber,
    hold_count: usize,
}

impl<'disk> Ext2<'disk> {
    /// Starts to use the file system on `device`, which nothing else may write
    /// to until [`unmount`](Self::unmount).
    ///
    /// # Errors
    /// See [`MountError`].
    pub fn mount(device: &'disk dyn BlockDevice) -> Result<Self, MountError> {
        let superblock = Superblock::read(device)?;
        let geometry = superblock.geometry(device)?;
        let volume = Volume {
            device,
            block_size: geometry.block_size,
        };
        let groups = Groups::read(&volume, geometry)?;
        let mut mounted = Self {
            was_clean: superblock.is_clean(),
            volume,
            superblock,
            geometry,
            groups,
            root: NodeId(0),
            held: Vec::new(),
        };
        let root = mounted.read_inode(InodeNumber::ROOT)?;
        if root.file_type() != Some(FileType::Directory) {
            return Err(MountError::Damaged);
        }
        mounted.root = node_id(InodeNumber::ROOT, &root);
        mounted.superblock.mark_used(device)?;
        Ok(mounted)
    }

    /// Whether the disk was unmounted after its last use. If not, it should be
    /// checked.
    #[must_use]
    pub const fn was_clean(&self) -> bool {
        self.was_clean
    }

    /// Deletes the files that were only held, and notes on the disk that nothing
    /// is left unfinished. That is only true until the next change.
    ///
    /// # Errors
    /// [`Errno::Io`].
    pub fn unmount(&mut self) -> Result<(), Errno> {
        while let Some(held) = self.held.pop() {
            self.delete_if_unused(held.number)?;
        }
        if !self.was_clean {
            return Ok(());
        }
        let (blocks, inodes) = (self.groups.free_blocks(), self.groups.free_inodes());
        self.superblock
            .mark_clean(self.volume.device, blocks, inodes)
    }

    /// The directory that contains everything else.
    #[must_use]
    pub const fn root(&self) -> NodeId {
        self.root
    }

    /// Finds a name in a directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`] and [`Errno::Io`].
    pub fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        let (_, directory) = self.find_directory(directory)?;
        let entry = self.find_entry(&directory, name.as_bytes())?;
        let number = entry.ok_or(Errno::NotFound)?.inode;
        Ok(node_id(number, &self.read_inode(number)?))
    }

    /// Describes a node.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::Io`].
    pub fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        let (number, inode) = self.find(node)?;
        let file_type = inode.file_type().ok_or(Errno::Io)?;
        Ok(Stat::new(number.0.into(), inode.size(), file_type))
    }

    /// Lists a directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`], [`Errno::NoMemory`] and
    /// [`Errno::Io`].
    pub fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        let (_, directory) = self.find_directory(directory)?;
        self.list_entries(&directory)
    }

    /// Fills `target` from `offset` on, as far as the file goes.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::IsADirectory`],
    /// [`Errno::PermissionDenied`] for what is not a file, and [`Errno::Io`].
    pub fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        let (_, file) = self.find_file(node)?;
        self.read_contents(&file, offset, target)
    }

    /// Stores `source` from `start` on, and returns where that was and how much
    /// it stored.
    ///
    /// # Errors
    /// [`Errno::NoSpace`], [`Errno::NoMemory`], and the errors of
    /// [`read_at`](Self::read_at).
    pub fn write(
        &mut self,
        node: NodeId,
        start: WriteStart,
        source: &[u8],
    ) -> Result<(u64, usize), Errno> {
        let (number, old) = self.find_file(node)?;
        let offset = start.in_file_of(old.size());
        let mut file = old;
        let outcome = self.write_contents(&mut file, offset, source);
        if file != old {
            self.write_inode(number, &file)?;
        }
        outcome.map(|length| (offset, length))
    }

    /// Deletes the contents of a file.
    ///
    /// # Errors
    /// The errors of [`read_at`](Self::read_at).
    pub fn truncate(&mut self, node: NodeId) -> Result<(), Errno> {
        let (number, old) = self.find_file(node)?;
        let mut file = old;
        file.forget_blocks(self.geometry.block_size);
        self.write_inode(number, &file)?;
        self.free_contents(&old)
    }

    /// Creates an empty file or directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`], [`Errno::AlreadyExists`],
    /// [`Errno::NameTooLong`], [`Errno::NoSpace`], [`Errno::NoMemory`] and
    /// [`Errno::Io`].
    pub fn create(
        &mut self,
        directory: NodeId,
        name: &str,
        kind: NodeKind,
    ) -> Result<NodeId, Errno> {
        let (parent, mut directory) = self.find_directory(directory)?;
        if name.len() > NAME_MAX {
            return Err(Errno::NameTooLong);
        }
        if self.find_entry(&directory, name.as_bytes())?.is_some() {
            return Err(Errno::AlreadyExists);
        }
        if directory.link_count() >= LINK_COUNT_MAX {
            return Err(Errno::NoSpace);
        }
        let number = self.groups.take_inode(&self.volume, parent)?;
        let entry = NewEntry {
            inode: number,
            is_directory: kind == NodeKind::Directory,
            name: name.as_bytes(),
        };
        self.add_unnamed(number, kind, parent)
            .and_then(|inode| {
                self.link(parent, &mut directory, entry)?;
                self.count_names(number, inode, kind)
            })
            .or_else(|errno| self.delete(number).and(Err(errno)))
    }

    /// Stores the inode of a new file or directory. It counts no names yet, so
    /// that a check deletes it if the machine stops before it has one.
    fn add_unnamed(
        &mut self,
        number: InodeNumber,
        kind: NodeKind,
        parent: InodeNumber,
    ) -> Result<Inode, Errno> {
        // Nothing that refers to the file that had this inode finds the new one.
        let generation = self.read_inode(number)?.generation().wrapping_add(1);
        self.clear_inode(number, generation)?;
        let mut inode = Inode::new(kind, generation);
        let outcome = match kind {
            NodeKind::File => Ok(()),
            NodeKind::Directory => self.add_own_entries(&mut inode, number, parent),
        };
        self.write_inode(number, &inode)?;
        outcome.map(|()| inode)
    }

    /// Completes the inode of a new file or directory that has its name.
    fn count_names(
        &self,
        number: InodeNumber,
        mut inode: Inode,
        kind: NodeKind,
    ) -> Result<NodeId, Errno> {
        inode.set_link_count(match kind {
            NodeKind::File => 1,
            // A directory also has a name for itself.
            NodeKind::Directory => 2,
        });
        self.write_inode(number, &inode)?;
        Ok(node_id(number, &inode))
    }

    /// Gives a new file or directory its name.
    fn link(
        &mut self,
        parent: InodeNumber,
        directory: &mut Inode,
        entry: NewEntry<'_>,
    ) -> Result<(), Errno> {
        let added = self.add_entry(directory, entry);
        if added.is_ok() && entry.is_directory {
            directory.set_link_count(directory.link_count() + 1);
            self.groups.count_directory(&self.volume, entry.inode)?;
        }
        // Even without the entry, the directory can have a new block.
        self.write_inode(parent, directory)?;
        added
    }

    /// Removes a file from its directory. It is deleted once it has no other
    /// name and nobody holds it.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`], [`Errno::IsADirectory`]
    /// and [`Errno::Io`].
    pub fn unlink(&mut self, directory: NodeId, name: &str) -> Result<(), Errno> {
        let (parent, mut directory) = self.find_directory(directory)?;
        let entry = self.find_entry(&directory, name.as_bytes())?;
        let entry = entry.ok_or(Errno::NotFound)?;
        let mut file = self.read_inode(entry.inode)?;
        if file.file_type() == Some(FileType::Directory) {
            return Err(Errno::IsADirectory);
        }
        if directory.drop_index() {
            self.write_inode(parent, &directory)?;
        }
        // In this order a check completes what a crash interrupts. In the other
        // one, it would not know what to do with a file without a name.
        file.set_link_count(file.link_count().saturating_sub(1));
        self.write_inode(entry.inode, &file)?;
        self.remove_entry(&entry)?;
        self.delete_if_unused(entry.inode)
    }

    /// Keeps a node from being deleted until [`release`](Self::release).
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NoMemory`] and [`Errno::Io`].
    pub fn hold(&mut self, node: NodeId) -> Result<(), Errno> {
        let (number, _) = self.find(node)?;
        if let Some(held) = self.held.iter_mut().find(|held| held.number == number) {
            held.hold_count += 1;
            return Ok(());
        }
        try_push(
            &mut self.held,
            HeldInode {
                number,
                hold_count: 1,
            },
        )
    }

    /// Ends one [`hold`](Self::hold).
    ///
    /// # Errors
    /// [`Errno::Io`] if the file should be deleted now, but cannot be.
    pub fn release(&mut self, node: NodeId) -> Result<(), Errno> {
        let number = inode_number(node);
        let Some(index) = self.held.iter().position(|held| held.number == number) else {
            return Ok(());
        };
        self.held[index].hold_count -= 1;
        if self.held[index].hold_count > 0 {
            return Ok(());
        }
        let _ = self.held.swap_remove(index);
        self.delete_if_unused(number)
    }

    fn is_held(&self, number: InodeNumber) -> bool {
        self.held.iter().any(|held| held.number == number)
    }

    fn delete_if_unused(&mut self, number: InodeNumber) -> Result<(), Errno> {
        if self.is_held(number) || self.read_inode(number)?.link_count() > 0 {
            return Ok(());
        }
        self.delete(number)
    }

    /// Frees an inode and all that belongs to it.
    fn delete(&mut self, number: InodeNumber) -> Result<(), Errno> {
        let old = self.read_inode(number)?;
        self.write_inode(number, &Inode::unused(old.generation()))?;
        if old.has_blocks() {
            self.free_contents(&old)?;
        }
        self.groups.free_inode(&self.volume, number)
    }

    /// The inode of a node that was not deleted.
    fn find(&self, node: NodeId) -> Result<(InodeNumber, Inode), Errno> {
        let number = inode_number(node);
        let inode = self.read_inode(number)?;
        let exists = inode.link_count() > 0 || self.is_held(number);
        if exists && node_id(number, &inode) == node {
            Ok((number, inode))
        } else {
            Err(Errno::NotFound)
        }
    }

    fn find_directory(&self, node: NodeId) -> Result<(InodeNumber, Inode), Errno> {
        let (number, inode) = self.find(node)?;
        match inode.file_type() {
            Some(FileType::Directory) => Ok((number, inode)),
            _ => Err(Errno::NotADirectory),
        }
    }

    /// Finds something with contents that programs can use.
    fn find_file(&self, node: NodeId) -> Result<(InodeNumber, Inode), Errno> {
        let (number, inode) = self.find(node)?;
        match inode.file_type() {
            Some(FileType::Regular) => Ok((number, inode)),
            Some(FileType::Directory) => Err(Errno::IsADirectory),
            _ => Err(Errno::PermissionDenied),
        }
    }

    fn read_inode(&self, number: InodeNumber) -> Result<Inode, Errno> {
        let (table, position) = self.groups.locate(number)?;
        let mut record = Record::<INODE_BYTES>::EMPTY;
        self.volume.read(table, position, &mut record.0)?;
        Ok(Inode(record))
    }

    fn write_inode(&self, number: InodeNumber, inode: &Inode) -> Result<(), Errno> {
        let (table, position) = self.groups.locate(number)?;
        self.volume.write(table, position, &inode.0.0)
    }

    /// Makes an inode unused, with the part of it that this kernel ignores.
    fn clear_inode(&self, number: InodeNumber, generation: u32) -> Result<(), Errno> {
        let mut bytes = try_zeros(self.geometry.inode_size)?;
        bytes[..INODE_BYTES].copy_from_slice(&Inode::unused(generation).0.0);
        let (table, position) = self.groups.locate(number)?;
        self.volume.write(table, position, &bytes)
    }
}

impl fmt::Debug for Ext2<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ext2")
            .field("geometry", &self.geometry)
            .field("was_clean", &self.was_clean)
            .finish_non_exhaustive()
    }
}

/// The number of an inode is used again after its file is deleted, but not
/// together with the same generation.
fn node_id(number: InodeNumber, inode: &Inode) -> NodeId {
    NodeId(u64::from(inode.generation()) << 32 | u64::from(number.0))
}

const fn inode_number(node: NodeId) -> InodeNumber {
    InodeNumber(node.0 as u32)
}
