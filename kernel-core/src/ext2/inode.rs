//! What the file system knows about a file, apart from its name.

use abi::FileType;

use super::record::Record;
use crate::file_system::NodeKind;

const MODE: usize = 0;
const SIZE: usize = 4;
const LINK_COUNT: usize = 26;
const SECTOR_COUNT: usize = 28;
const FLAGS: usize = 32;
const POINTERS: usize = 40;
const GENERATION: usize = 100;
const ATTRIBUTE_BLOCK: usize = 104;
const SIZE_HIGH: usize = 108;

/// How many of an inode's bytes every ext2 file system has.
pub const INODE_BYTES: usize = 128;
/// How many blocks an inode points to, counting those with more pointers.
pub const POINTER_COUNT: usize = 15;

/// Where the type is in the mode. The other bits say who may use the file.
const TYPE_SHIFT: u16 = 12;
/// Everyone may read new files, and their owner may write them.
const FILE_ACCESS: u16 = 0o644;
/// Everyone may also look names up in new directories.
const DIRECTORY_ACCESS: u16 = 0o755;

/// The size of the units that an inode counts its blocks in.
const SECTOR_BYTES: usize = 512;

/// Names are also in a search tree, which this kernel does not keep up to date.
const FLAG_INDEXED: u32 = 0x1000;

/// Which inode is meant, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InodeNumber(pub u32);

impl InodeNumber {
    pub const ROOT: Self = Self(2);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inode(pub Record<INODE_BYTES>);

impl Inode {
    /// The inode of an empty file or directory that has no name yet.
    pub fn new(kind: NodeKind, generation: u32) -> Self {
        let (file_type, access) = match kind {
            NodeKind::File => (FileType::Regular, FILE_ACCESS),
            NodeKind::Directory => (FileType::Directory, DIRECTORY_ACCESS),
        };
        let mut inode = Self::unused(generation);
        let type_bits = u16::from(file_type.number()) << TYPE_SHIFT;
        inode.0.set_u16(MODE, type_bits | access);
        inode
    }

    /// An inode that belongs to no file.
    pub fn unused(generation: u32) -> Self {
        let mut record = Record::EMPTY;
        record.set_u32(GENERATION, generation);
        Self(record)
    }

    pub const fn file_type(&self) -> Option<FileType> {
        FileType::from_number((self.0.u16(MODE) >> TYPE_SHIFT) as u8)
    }

    pub const fn size(&self) -> u64 {
        let low = self.0.u32(SIZE) as u64;
        match self.file_type() {
            Some(FileType::Regular) => (self.0.u32(SIZE_HIGH) as u64) << 32 | low,
            _ => low,
        }
    }

    pub fn set_size(&mut self, size: u32) {
        self.0.set_u32(SIZE, size);
        self.0.set_u32(SIZE_HIGH, 0);
    }

    /// How many names lead here.
    pub const fn link_count(&self) -> u16 {
        self.0.u16(LINK_COUNT)
    }

    pub fn set_link_count(&mut self, count: u16) {
        self.0.set_u16(LINK_COUNT, count);
    }

    /// Changes whenever the inode is used for a new file.
    pub const fn generation(&self) -> u32 {
        self.0.u32(GENERATION)
    }

    /// The number of the block at `slot`, or 0 if there is none.
    pub const fn pointer(&self, slot: usize) -> u32 {
        self.0.u32(POINTERS + slot * size_of::<u32>())
    }

    /// Adds a block of `block_size` bytes at `slot`.
    pub fn set_pointer(&mut self, slot: usize, block: u32) {
        self.0.set_u32(POINTERS + slot * size_of::<u32>(), block);
    }

    /// Counts a block that belongs to the file now.
    pub fn count_block(&mut self, block_size: usize) {
        let sectors = (block_size / SECTOR_BYTES) as u32;
        let count = self.0.u32(SECTOR_COUNT).saturating_add(sectors);
        self.0.set_u32(SECTOR_COUNT, count);
    }

    /// Whether the pointers lead to blocks. The target of a short symbolic
    /// link is in their place, and devices have a number there.
    pub const fn has_blocks(&self) -> bool {
        match self.file_type() {
            Some(FileType::Regular | FileType::Directory) => true,
            Some(FileType::Symlink) => self.size() >= (POINTER_COUNT * size_of::<u32>()) as u64,
            _ => false,
        }
    }

    /// Forgets all contents, but not the block with extended attributes.
    pub fn forget_blocks(&mut self, block_size: usize) {
        for slot in 0..POINTER_COUNT {
            self.set_pointer(slot, 0);
        }
        self.set_size(0);
        self.0.set_u32(SECTOR_COUNT, 0);
        if self.0.u32(ATTRIBUTE_BLOCK) != 0 {
            self.count_block(block_size);
        }
    }

    /// Notes that the names of a directory are only in its entries. Returns
    /// whether that is new.
    pub fn drop_index(&mut self) -> bool {
        let flags = self.0.u32(FLAGS);
        self.0.set_u32(FLAGS, flags & !FLAG_INDEXED);
        flags & FLAG_INDEXED != 0
    }
}
