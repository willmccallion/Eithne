//! The names in directories.
//!
//! A directory is a file full of entries. Each says how far it is to the next
//! one, and those of a block fill it completely.

use alloc::vec::Vec;
use core::iter::from_fn;

use abi::{DirEntry, Errno, FileType};

use super::Ext2;
use super::inode::{Inode, InodeNumber};
use super::record::Record;
use super::volume::BlockNumber;
use crate::fallible::{try_push, try_zeros};

const HEADER_BYTES: usize = 8;
const INODE: usize = 0;
const LENGTH: usize = 4;
const NAME_LENGTH: usize = 6;
const FILE_TYPE: usize = 7;

/// Entries start at multiples of this.
const ENTRY_ALIGNMENT: usize = 4;

/// The names that every directory has for itself and for the one it is in. The
/// kernel follows them without asking the file system.
const OWN_NAME: &[u8] = b".";
const PARENT_NAME: &[u8] = b"..";

/// An entry in a block of a directory.
#[derive(Clone, Copy)]
struct Entry<'block> {
    /// Where it starts in the block.
    position: usize,
    /// How far it is to the next one.
    length: usize,
    /// `None` if the entry is unused.
    inode: Option<InodeNumber>,
    file_type: Option<FileType>,
    name: &'block [u8],
}

impl<'block> Entry<'block> {
    /// Fails if the entry does not fit into the block.
    fn parse(block: &'block [u8], position: usize) -> Option<Self> {
        let header = Record::<HEADER_BYTES>(*block.get(position..)?.first_chunk()?);
        let length = usize::from(header.u16(LENGTH));
        let [name_length, file_type] = [NAME_LENGTH, FILE_TYPE].map(|offset| header.0[offset]);
        let entry = block.get(position..position + length)?;
        let name = entry.get(HEADER_BYTES..)?.get(..usize::from(name_length))?;
        length.is_multiple_of(ENTRY_ALIGNMENT).then_some(Self {
            position,
            length,
            inode: Some(InodeNumber(header.u32(INODE))).filter(|inode| inode.0 != 0),
            file_type: type_from_entry(file_type),
            name,
        })
    }

    /// How much of the length the entry needs itself.
    const fn used_length(&self) -> usize {
        match self.inode {
            Some(_) => length_with_name(self.name),
            None => 0,
        }
    }
}

const fn length_with_name(name: &[u8]) -> usize {
    (HEADER_BYTES + name.len()).next_multiple_of(ENTRY_ALIGNMENT)
}

/// Entries number the types differently from inodes.
const TYPE_NUMBERS: [(u8, FileType); 7] = [
    (1, FileType::Regular),
    (2, FileType::Directory),
    (3, FileType::CharDevice),
    (4, FileType::BlockDevice),
    (5, FileType::Pipe),
    (6, FileType::Socket),
    (7, FileType::Symlink),
];

fn type_from_entry(number: u8) -> Option<FileType> {
    TYPE_NUMBERS
        .into_iter()
        .find_map(|(known, file_type)| (known == number).then_some(file_type))
}

/// What a new entry says.
#[derive(Clone, Copy)]
pub(super) struct NewEntry<'name> {
    pub(super) inode: InodeNumber,
    pub(super) is_directory: bool,
    pub(super) name: &'name [u8],
}

impl NewEntry<'_> {
    /// Stores the entry in `target`, which is as long as the entry has to be to
    /// reach the next one.
    fn encode(&self, target: &mut [u8], length: usize) {
        let mut header = Record::<HEADER_BYTES>::EMPTY;
        header.set_u32(INODE, self.inode.0);
        header.set_u16(LENGTH, length as u16);
        header.0[NAME_LENGTH] = self.name.len() as u8;
        header.0[FILE_TYPE] = if self.is_directory { 2 } else { 1 };
        target[..HEADER_BYTES].copy_from_slice(&header.0);
        target[HEADER_BYTES..HEADER_BYTES + self.name.len()].copy_from_slice(self.name);
    }
}

/// The entries of a block. Ends after an error, as what follows is unknown.
fn entries(block: &[u8]) -> impl Iterator<Item = Result<Entry<'_>, Errno>> {
    let mut position = 0;
    from_fn(move || {
        if position == block.len() {
            return None;
        }
        let entry = Entry::parse(block, position);
        position = entry.map_or(block.len(), |entry| entry.position + entry.length);
        Some(entry.ok_or(Errno::Io))
    })
}

/// A name that was found, and where.
pub(super) struct Found {
    pub(super) inode: InodeNumber,
    block: BlockNumber,
    position: usize,
    length: usize,
    /// The start and length of the entry before it in the same block.
    previous: Option<(usize, usize)>,
}

impl Ext2<'_> {
    /// Looks for a name in a directory.
    pub(super) fn find_entry(
        &self,
        directory: &Inode,
        name: &[u8],
    ) -> Result<Option<Found>, Errno> {
        for index in 0..self.block_count_of(directory) {
            let (block, bytes) = self.read_directory_block(directory, index)?;
            let mut previous = None;
            for entry in entries(&bytes) {
                let entry = entry?;
                let Entry {
                    position, length, ..
                } = entry;
                if let Some(inode) = entry.inode.filter(|_| entry.name == name) {
                    return Ok(Some(Found {
                        inode,
                        block,
                        position,
                        length,
                        previous,
                    }));
                }
                previous = Some((position, length));
            }
        }
        Ok(None)
    }

    /// Lists a directory, without its names for itself and its parent.
    pub(super) fn list_entries(&self, directory: &Inode) -> Result<Vec<DirEntry>, Errno> {
        let mut list = Vec::new();
        for index in 0..self.block_count_of(directory) {
            let (_, bytes) = self.read_directory_block(directory, index)?;
            for entry in entries(&bytes) {
                let entry = entry?;
                if let Some(inode) = entry.inode
                    && ![OWN_NAME, PARENT_NAME].contains(&entry.name)
                {
                    let file_type = entry.file_type.ok_or(Errno::Io)?;
                    let listed = DirEntry::new(inode.0.into(), file_type, entry.name);
                    try_push(&mut list, listed.ok_or(Errno::Io)?)?;
                }
            }
        }
        Ok(list)
    }

    /// Adds a name that the directory does not have yet.
    pub(super) fn add_entry(
        &mut self,
        directory: &mut Inode,
        entry: NewEntry<'_>,
    ) -> Result<(), Errno> {
        let _ = directory.drop_index();
        for index in 0..self.block_count_of(directory) {
            let (block, bytes) = self.read_directory_block(directory, index)?;
            if let Some(room) = find_room(&bytes, length_with_name(entry.name))? {
                return self.put_behind(block, room, entry);
            }
        }
        self.add_entry_block(directory, entry)
    }

    /// Stores an entry in the unused part of another one's length. A crash
    /// between the steps leaves the directory without the new entry, but whole.
    fn put_behind(&self, block: BlockNumber, room: Room, entry: NewEntry<'_>) -> Result<(), Errno> {
        let position = room.position + room.used;
        let mut bytes = try_zeros(length_with_name(entry.name))?;
        entry.encode(&mut bytes, room.length - room.used);
        let (inode, rest) = bytes.split_at(LENGTH);
        self.volume.write(block, (position + LENGTH) as u64, rest)?;
        self.volume.write(block, position as u64, inode)?;
        if room.used > 0 {
            self.set_entry_length(block, room.position, room.used)?;
        }
        Ok(())
    }

    /// Makes a directory a block longer, with one entry in it.
    fn add_entry_block(&mut self, directory: &mut Inode, entry: NewEntry<'_>) -> Result<(), Errno> {
        let block_size = self.geometry.block_size;
        let mut bytes = try_zeros(length_with_name(entry.name))?;
        entry.encode(&mut bytes, block_size);
        let index = self.block_count_of(directory);
        let block = self.new_block(0, &bytes)?;
        self.add_block(directory, index, block)
            .or_else(|errno| self.groups.free_block(&self.volume, block).and(Err(errno)))?;
        directory.set_size((index as u32 + 1) * block_size as u32);
        Ok(())
    }

    /// Fills the first block of a directory with its names for itself and for
    /// its parent.
    pub(super) fn add_own_entries(
        &mut self,
        directory: &mut Inode,
        number: InodeNumber,
        parent: InodeNumber,
    ) -> Result<(), Errno> {
        let [own, up] = [(number, OWN_NAME), (parent, PARENT_NAME)].map(|(inode, name)| NewEntry {
            inode,
            is_directory: true,
            name,
        });
        self.add_entry_block(directory, own)?;
        self.add_entry(directory, up)
    }

    /// Removes an entry, whose length then belongs to the one before it.
    pub(super) fn remove_entry(&self, entry: &Found) -> Result<(), Errno> {
        match entry.previous {
            Some((position, length)) => {
                self.set_entry_length(entry.block, position, length + entry.length)
            }
            None => self
                .volume
                .write(entry.block, entry.position as u64, &[0; LENGTH]),
        }
    }

    fn set_entry_length(
        &self,
        block: BlockNumber,
        position: usize,
        length: usize,
    ) -> Result<(), Errno> {
        let length = (length as u16).to_le_bytes();
        self.volume
            .write(block, (position + LENGTH) as u64, &length)
    }

    const fn block_count_of(&self, directory: &Inode) -> u64 {
        directory.size() / self.geometry.block_size as u64
    }

    fn read_directory_block(
        &self,
        directory: &Inode,
        index: u64,
    ) -> Result<(BlockNumber, Vec<u8>), Errno> {
        let block = self.find_block(directory, index)?.ok_or(Errno::Io)?;
        let mut bytes = try_zeros(self.geometry.block_size)?;
        self.volume.read(block, 0, &mut bytes)?;
        Ok((block, bytes))
    }
}

/// An entry with space after what it needs itself.
#[derive(Clone, Copy)]
struct Room {
    position: usize,
    used: usize,
    length: usize,
}

/// Finds an entry that has `needed` bytes to spare.
fn find_room(block: &[u8], needed: usize) -> Result<Option<Room>, Errno> {
    for entry in entries(block) {
        let entry = entry?;
        let used = entry.used_length();
        if entry.length - used >= needed {
            return Ok(Some(Room {
                position: entry.position,
                used,
                length: entry.length,
            }));
        }
    }
    Ok(None)
}
