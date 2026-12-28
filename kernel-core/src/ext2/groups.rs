//! Which blocks and inodes are free. The disk is divided into groups, and each
//! has a map of its blocks and one of its inodes, with a bit for each.

use alloc::vec::Vec;
use core::ops::Range;

use abi::Errno;

use super::inode::InodeNumber;
use super::record::Record;
use super::superblock::{Geometry, MountError};
use super::volume::{BlockNumber, Volume};
use crate::block_device::BLOCK_SIZE;
use crate::fallible::try_push;

const GROUP_BYTES: usize = 32;

const BLOCK_MAP: usize = 0;
const INODE_MAP: usize = 4;
const INODE_TABLE: usize = 8;
const FREE_BLOCKS: usize = 12;
const FREE_INODES: usize = 14;
const DIRECTORY_COUNT: usize = 16;

/// How much of a map is read at once, and how many bits that has.
const PIECE_BYTES: usize = BLOCK_SIZE;
const PIECE_BITS: u32 = PIECE_BYTES as u32 * 8;

/// What files are made of.
#[derive(Clone, Copy)]
enum Resource {
    Block,
    Inode,
}

impl Resource {
    /// Where a group says which block has the map of this.
    const fn map(self) -> usize {
        match self {
            Self::Block => BLOCK_MAP,
            Self::Inode => INODE_MAP,
        }
    }

    /// Where a group says how much of this is free.
    const fn free_count(self) -> usize {
        match self {
            Self::Block => FREE_BLOCKS,
            Self::Inode => FREE_INODES,
        }
    }

    /// How much of this the group at `group` has.
    fn count_in(self, geometry: &Geometry, group: u32) -> u32 {
        match self {
            Self::Block => {
                let before = group * geometry.blocks_per_group;
                (geometry.grouped_blocks() - before).min(geometry.blocks_per_group)
            }
            Self::Inode => geometry.inodes_per_group,
        }
    }

    /// How much of this each group has, except that the last can have less.
    const fn count_per_group(self, geometry: &Geometry) -> u32 {
        match self {
            Self::Block => geometry.blocks_per_group,
            Self::Inode => geometry.inodes_per_group,
        }
    }
}

/// The descriptions of all groups.
pub struct Groups {
    records: Vec<Record<GROUP_BYTES>>,
    geometry: Geometry,
    /// Where to look for the next free block, counted from the first group's.
    /// Files that are written at once end up in one piece this way.
    next_block: u32,
}

impl Groups {
    pub fn read(volume: &Volume<'_>, geometry: Geometry) -> Result<Self, MountError> {
        let mut records = Vec::new();
        for group in 0..geometry.group_count() {
            let mut record = Record::EMPTY;
            volume.read(geometry.group_table(), position_of(group), &mut record.0)?;
            for block in [BLOCK_MAP, INODE_MAP, INODE_TABLE] {
                let _ = expect_block(geometry, record.u32(block)).ok_or(MountError::Damaged)?;
            }
            try_push(&mut records, record)?;
        }
        Ok(Self {
            records,
            geometry,
            next_block: 0,
        })
    }

    pub fn free_blocks(&self) -> u32 {
        self.free(Resource::Block)
    }

    pub fn free_inodes(&self) -> u32 {
        self.free(Resource::Inode)
    }

    fn free(&self, resource: Resource) -> u32 {
        let counts = self.records.iter();
        counts
            .map(|record| u32::from(record.u16(resource.free_count())))
            .sum()
    }

    /// The block that an inode is in, and how many bytes after its start.
    pub fn locate(&self, inode: InodeNumber) -> Result<(BlockNumber, u64), Errno> {
        let index = inode.0.checked_sub(1).ok_or(Errno::Io)?;
        let group = index / self.geometry.inodes_per_group;
        let position = index % self.geometry.inodes_per_group;
        let record = self.records.get(group as usize).ok_or(Errno::Io)?;
        let table = BlockNumber(record.u32(INODE_TABLE));
        Ok((table, u64::from(position) * self.geometry.inode_size as u64))
    }

    /// Takes a free block.
    pub fn take_block(&mut self, volume: &Volume<'_>) -> Result<BlockNumber, Errno> {
        let index = self.take(volume, Resource::Block, self.next_block)?;
        self.next_block = index + 1;
        Ok(BlockNumber(self.geometry.first_data_block + index))
    }

    pub fn free_block(&mut self, volume: &Volume<'_>, block: BlockNumber) -> Result<(), Errno> {
        let index = block.0 - self.geometry.first_data_block;
        self.give_back(volume, Resource::Block, index)
    }

    /// Takes a free inode, in the same group as `neighbor` if there is one.
    pub fn take_inode(
        &mut self,
        volume: &Volume<'_>,
        neighbor: InodeNumber,
    ) -> Result<InodeNumber, Errno> {
        let index = neighbor.0 - 1;
        let start = index - index % self.geometry.inodes_per_group;
        let taken = self.take(volume, Resource::Inode, start)?;
        Ok(InodeNumber(taken + 1))
    }

    pub fn free_inode(&mut self, volume: &Volume<'_>, inode: InodeNumber) -> Result<(), Errno> {
        self.give_back(volume, Resource::Inode, inode.0 - 1)
    }

    /// Counts a new directory in the group of its inode.
    pub fn count_directory(
        &mut self,
        volume: &Volume<'_>,
        inode: InodeNumber,
    ) -> Result<(), Errno> {
        let group = (inode.0 - 1) / self.geometry.inodes_per_group;
        self.change_count(volume, group, DIRECTORY_COUNT, 1)
    }

    /// Takes the first free one from `start` on, or else one before that.
    fn take(&mut self, volume: &Volume<'_>, resource: Resource, start: u32) -> Result<u32, Errno> {
        let per_group = resource.count_per_group(&self.geometry);
        let group_count = self.geometry.group_count();
        for step in 0..=group_count {
            let group = (start / per_group + step) % group_count;
            let first_bit = if step == 0 { start % per_group } else { 0 };
            let bits = first_bit..resource.count_in(&self.geometry, group);
            if let Some(bit) = self.take_from(volume, resource, group, bits)? {
                return Ok(group * per_group + bit);
            }
        }
        Err(Errno::NoSpace)
    }

    fn take_from(
        &mut self,
        volume: &Volume<'_>,
        resource: Resource,
        group: u32,
        bits: Range<u32>,
    ) -> Result<Option<u32>, Errno> {
        let record = &self.records[group as usize];
        if record.u16(resource.free_count()) == 0 {
            return Ok(None);
        }
        let map = BlockNumber(record.u32(resource.map()));
        let taken = set_first_clear_bit(volume, map, bits)?;
        if taken.is_some() {
            self.change_count(volume, group, resource.free_count(), -1)?;
        }
        Ok(taken)
    }

    fn give_back(
        &mut self,
        volume: &Volume<'_>,
        resource: Resource,
        index: u32,
    ) -> Result<(), Errno> {
        let per_group = resource.count_per_group(&self.geometry);
        let group = index / per_group;
        let record = self.records.get(group as usize).ok_or(Errno::Io)?;
        let map = BlockNumber(record.u32(resource.map()));
        clear_bit(volume, map, index % per_group)?;
        self.change_count(volume, group, resource.free_count(), 1)
    }

    /// Adds `change` to one of the counts of a group. After a crash they can be
    /// slightly wrong until the disk is checked.
    fn change_count(
        &mut self,
        volume: &Volume<'_>,
        group: u32,
        offset: usize,
        change: i16,
    ) -> Result<(), Errno> {
        let record = &mut self.records[group as usize];
        let count = record.u16(offset).saturating_add_signed(change);
        record.set_u16(offset, count);
        volume.write(self.geometry.group_table(), position_of(group), &record.0)
    }
}

/// Where the description of a group is, from the start of all of them.
const fn position_of(group: u32) -> u64 {
    group as u64 * GROUP_BYTES as u64
}

fn expect_block(geometry: Geometry, number: u32) -> Option<BlockNumber> {
    geometry.block(number).ok().flatten()
}

/// Sets the first bit among `bits` that is clear, and returns which one.
fn set_first_clear_bit(
    volume: &Volume<'_>,
    map: BlockNumber,
    bits: Range<u32>,
) -> Result<Option<u32>, Errno> {
    let mut start = bits.start;
    while start < bits.end {
        let mut piece = [0; PIECE_BYTES];
        let position = u64::from(start / PIECE_BITS) * PIECE_BYTES as u64;
        volume.read(map, position, &mut piece)?;
        let end = (start - start % PIECE_BITS + PIECE_BITS).min(bits.end);
        for bit in start..end {
            let byte = &mut piece[(bit % PIECE_BITS / 8) as usize];
            if *byte & mask(bit) == 0 {
                *byte |= mask(bit);
                volume.write(map, position, &piece)?;
                return Ok(Some(bit));
            }
        }
        start = end;
    }
    Ok(None)
}

/// Fails if the bit is clear already, as then something else is wrong too.
fn clear_bit(volume: &Volume<'_>, map: BlockNumber, bit: u32) -> Result<(), Errno> {
    let position = u64::from(bit / 8);
    let mut byte = [0];
    volume.read(map, position, &mut byte)?;
    if byte[0] & mask(bit) == 0 {
        return Err(Errno::Io);
    }
    byte[0] &= !mask(bit);
    volume.write(map, position, &byte)
}

/// Where the bit is in its byte.
const fn mask(bit: u32) -> u8 {
    1 << (bit % 8)
}
