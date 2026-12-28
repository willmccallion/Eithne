//! The description of a file system that it starts with.

use abi::Errno;

use super::record::Record;
use super::volume::{BlockNumber, read_exactly, write_completely};
use crate::block_device::BlockDevice;

/// Where the superblock is, in bytes from the start of the disk.
const POSITION: u64 = 1024;
/// How much of it is used here.
const USED_BYTES: usize = 104;

const INODE_COUNT: usize = 0;
const BLOCK_COUNT: usize = 4;
const FREE_BLOCKS: usize = 12;
const FREE_INODES: usize = 16;
const FIRST_DATA_BLOCK: usize = 20;
const BLOCK_SIZE_EXPONENT: usize = 24;
const BLOCKS_PER_GROUP: usize = 32;
const INODES_PER_GROUP: usize = 40;
const MAGIC: usize = 56;
const STATE: usize = 58;
const REVISION: usize = 76;
const INODE_SIZE: usize = 88;
const NEEDED_FEATURES: usize = 96;
const NEEDED_FEATURES_TO_WRITE: usize = 100;

/// What tells an ext2 file system from others.
const EXT2_MAGIC: u16 = 0xEF53;
/// The revision where inodes can have other sizes and features have names.
const REVISION_WITH_FEATURES: u32 = 1;

/// Directories say what type of file each name leads to.
const TYPES_IN_DIRECTORIES: u32 = 0x2;
/// Not every group has a copy of the superblock.
const FEW_COPIES: u32 = 0x1;
/// Files can have more than 2 GiB.
const LARGE_FILES: u32 = 0x2;

const SMALLEST_BLOCK: usize = 1024;
const LARGEST_BLOCK: usize = 4096;
const SMALLEST_INODE: usize = 128;

/// The file system was completely written when it was last used.
const STATE_CLEAN: u16 = 1;

/// Why a disk cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountError {
    /// The disk does not work, or there is too little memory.
    Failed(Errno),
    /// There is no ext2 file system on it.
    NotExt2,
    /// The file system has features that this kernel does not know.
    Unsupported,
    /// What the file system says about itself cannot be true.
    Damaged,
}

impl From<Errno> for MountError {
    fn from(errno: Errno) -> Self {
        Self::Failed(errno)
    }
}

/// How the file system divides the disk.
#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    pub block_size: usize,
    pub first_data_block: u32,
    pub block_count: u32,
    pub blocks_per_group: u32,
    pub inode_count: u32,
    pub inodes_per_group: u32,
    pub inode_size: usize,
}

impl Geometry {
    /// How many blocks belong to groups.
    pub const fn grouped_blocks(&self) -> u32 {
        self.block_count - self.first_data_block
    }

    pub const fn group_count(&self) -> u32 {
        self.grouped_blocks().div_ceil(self.blocks_per_group)
    }

    /// The block that starts the descriptions of the groups.
    pub const fn group_table(&self) -> BlockNumber {
        BlockNumber(self.first_data_block + 1)
    }

    /// The block with this number, or `None` for 0, which stands for no block.
    /// Fails if the file system has no block with this number.
    pub const fn block(&self, number: u32) -> Result<Option<BlockNumber>, Errno> {
        match number {
            0 => Ok(None),
            _ if number > self.first_data_block && number < self.block_count => {
                Ok(Some(BlockNumber(number)))
            }
            _ => Err(Errno::Io),
        }
    }

    /// Whether the numbers fit together and the disk is large enough. The rest
    /// of the code calculates with them without checking for overflows.
    fn is_consistent(&self, disk_bytes: u64) -> bool {
        let bits_per_block = self.block_size as u32 * 8;
        self.first_data_block == u32::from(self.block_size == SMALLEST_BLOCK)
            && self.block_count > self.first_data_block + 1
            && u64::from(self.block_count) * self.block_size as u64 <= disk_bytes
            && (1..=bits_per_block).contains(&self.blocks_per_group)
            && (1..=bits_per_block).contains(&self.inodes_per_group)
            && self.group_count().checked_mul(self.inodes_per_group) == Some(self.inode_count)
            && (SMALLEST_INODE..=self.block_size).contains(&self.inode_size)
            && self.inode_size.is_power_of_two()
    }
}

/// The superblock of a file system that can be used.
#[derive(Debug)]
pub struct Superblock(Record<USED_BYTES>);

impl Superblock {
    pub fn read(device: &dyn BlockDevice) -> Result<Self, MountError> {
        let mut record = Record::EMPTY;
        read_exactly(device, POSITION, &mut record.0)?;
        if record.u16(MAGIC) != EXT2_MAGIC {
            return Err(MountError::NotExt2);
        }
        let superblock = Self(record);
        if superblock.is_supported() {
            Ok(superblock)
        } else {
            Err(MountError::Unsupported)
        }
    }

    const fn is_supported(&self) -> bool {
        let unknown_to_write = !(FEW_COPIES | LARGE_FILES);
        self.0.u32(REVISION) == REVISION_WITH_FEATURES
            && self.0.u32(NEEDED_FEATURES) == TYPES_IN_DIRECTORIES
            && self.0.u32(NEEDED_FEATURES_TO_WRITE) & unknown_to_write == 0
            && self.0.u32(BLOCK_SIZE_EXPONENT) <= (LARGEST_BLOCK / SMALLEST_BLOCK).ilog2()
    }

    pub fn geometry(&self, device: &dyn BlockDevice) -> Result<Geometry, MountError> {
        let geometry = Geometry {
            block_size: SMALLEST_BLOCK << self.0.u32(BLOCK_SIZE_EXPONENT),
            first_data_block: self.0.u32(FIRST_DATA_BLOCK),
            block_count: self.0.u32(BLOCK_COUNT),
            blocks_per_group: self.0.u32(BLOCKS_PER_GROUP),
            inode_count: self.0.u32(INODE_COUNT),
            inodes_per_group: self.0.u32(INODES_PER_GROUP),
            inode_size: usize::from(self.0.u16(INODE_SIZE)),
        };
        if geometry.is_consistent(device.size()) {
            Ok(geometry)
        } else {
            Err(MountError::Damaged)
        }
    }

    pub const fn is_clean(&self) -> bool {
        self.0.u16(STATE) == STATE_CLEAN
    }

    /// Notes that the file system is in use. A check of the disk finds that if
    /// the machine stops before [`mark_clean`](Self::mark_clean).
    pub fn mark_used(&mut self, device: &dyn BlockDevice) -> Result<(), Errno> {
        self.0.set_u16(STATE, self.0.u16(STATE) & !STATE_CLEAN);
        self.write(device)
    }

    /// Notes that everything is written, and how much is free.
    pub fn mark_clean(
        &mut self,
        device: &dyn BlockDevice,
        free_blocks: u32,
        free_inodes: u32,
    ) -> Result<(), Errno> {
        self.0.set_u32(FREE_BLOCKS, free_blocks);
        self.0.set_u32(FREE_INODES, free_inodes);
        self.0.set_u16(STATE, self.0.u16(STATE) | STATE_CLEAN);
        self.write(device)
    }

    fn write(&self, device: &dyn BlockDevice) -> Result<(), Errno> {
        write_completely(device, POSITION, &self.0.0)
    }
}
