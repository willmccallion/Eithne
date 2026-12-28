//! What files hold.
//!
//! An inode points to the first blocks of its file. The last three pointers
//! lead to blocks full of pointers instead, one, two and three levels deep.

use core::iter::from_fn;
use core::ops::Range;

use abi::Errno;

use super::Ext2;
use super::inode::{Inode, POINTER_COUNT};
use super::volume::BlockNumber;
use crate::block_device::BLOCK_SIZE;
use crate::fallible::try_zeros;

const POINTER_BYTES: usize = size_of::<u32>();
const DEPTH_MAX: usize = 3;
/// How many of an inode's pointers lead right to the contents.
const DIRECT_COUNT: usize = POINTER_COUNT - DEPTH_MAX;

/// The largest file that this kernel writes. Larger ones need a feature that
/// not every ext2 file system has.
const WRITTEN_SIZE_MAX: u64 = i32::MAX as u64;

/// The part of a transfer that is in one block.
struct Piece {
    /// Which block of the file.
    index: u64,
    in_block: Range<usize>,
    in_buffer: Range<usize>,
}

/// Splits a transfer of `length` bytes from `offset` on where blocks end.
fn pieces(offset: u64, length: usize, block_size: usize) -> impl Iterator<Item = Piece> {
    let mut done = 0;
    from_fn(move || {
        if done == length {
            return None;
        }
        let position = offset + done as u64;
        let start = (position % block_size as u64) as usize;
        let count = (block_size - start).min(length - done);
        let in_buffer = done..done + count;
        done += count;
        Some(Piece {
            index: position / block_size as u64,
            in_block: start..start + count,
            in_buffer,
        })
    })
}

/// Which pointers lead to a block of a file.
struct Path {
    slot: usize,
    offsets: [usize; DEPTH_MAX],
    depth: usize,
}

impl Path {
    /// The way to the block at `index`, or `None` if no file can be so large.
    fn to(index: u64, pointers_per_block: u64) -> Option<Self> {
        let mut rest = index;
        if rest < DIRECT_COUNT as u64 {
            return Some(Self {
                slot: rest as usize,
                offsets: [0; DEPTH_MAX],
                depth: 0,
            });
        }
        rest -= DIRECT_COUNT as u64;
        for depth in 1..=DEPTH_MAX {
            let reach = pointers_per_block.pow(depth as u32);
            if rest < reach {
                let mut offsets = [0; DEPTH_MAX];
                for offset in offsets[..depth].iter_mut().rev() {
                    *offset = (rest % pointers_per_block) as usize;
                    rest /= pointers_per_block;
                }
                return Some(Self {
                    slot: DIRECT_COUNT + depth - 1,
                    offsets,
                    depth,
                });
            }
            rest -= reach;
        }
        None
    }

    fn offsets(&self) -> &[usize] {
        &self.offsets[..self.depth]
    }
}

/// Where a pointer is.
#[derive(Clone, Copy)]
enum Place {
    Inode(usize),
    Block(BlockNumber, usize),
}

impl Ext2<'_> {
    /// Fills `target` from `offset` on, as far as the file goes. Parts that
    /// were never written are zeros.
    pub(super) fn read_contents(
        &self,
        inode: &Inode,
        offset: u64,
        target: &mut [u8],
    ) -> Result<usize, Errno> {
        let available = inode.size().saturating_sub(offset);
        let length = target.len().min(available as usize);
        for piece in pieces(offset, length, self.geometry.block_size) {
            let target = &mut target[piece.in_buffer];
            match self.find_block(inode, piece.index)? {
                Some(block) => self
                    .volume
                    .read(block, piece.in_block.start as u64, target)?,
                None => target.fill(0),
            }
        }
        Ok(length)
    }

    /// Stores `source` from `offset` on, and changes `inode` accordingly.
    /// Returns how much it stored. An error only counts if that is nothing.
    pub(super) fn write_contents(
        &mut self,
        inode: &mut Inode,
        offset: u64,
        source: &[u8],
    ) -> Result<usize, Errno> {
        let end = offset.saturating_add(source.len() as u64);
        if end > WRITTEN_SIZE_MAX {
            return Err(Errno::NoSpace);
        }
        let mut stored = 0;
        for piece in pieces(offset, source.len(), self.geometry.block_size) {
            let length = piece.in_buffer.len();
            match self.write_piece(inode, piece, source) {
                Ok(()) => stored += length,
                Err(errno) if stored == 0 => return Err(errno),
                Err(_) => break,
            }
        }
        let stored_end = offset + stored as u64;
        if stored > 0 && stored_end > inode.size() {
            inode.set_size(stored_end as u32);
        }
        Ok(stored)
    }

    fn write_piece(&mut self, inode: &mut Inode, piece: Piece, source: &[u8]) -> Result<(), Errno> {
        let start = piece.in_block.start;
        let source = &source[piece.in_buffer];
        if let Some(block) = self.find_block(inode, piece.index)? {
            return self.volume.write(block, start as u64, source);
        }
        // The file gets the block only once that holds what it should, so that
        // a crash never leaves old contents of other files in it.
        let block = self.new_block(start, source)?;
        self.add_block(inode, piece.index, block)
            .or_else(|errno| self.groups.free_block(&self.volume, block).and(Err(errno)))
    }

    /// Takes a block and fills it with zeros, except for `contents` at `start`.
    pub(super) fn new_block(
        &mut self,
        start: usize,
        contents: &[u8],
    ) -> Result<BlockNumber, Errno> {
        let mut bytes = try_zeros(self.geometry.block_size)?;
        bytes[start..start + contents.len()].copy_from_slice(contents);
        let block = self.groups.take_block(&self.volume)?;
        self.volume.write(block, 0, &bytes)?;
        Ok(block)
    }

    /// The block at `index` of a file, or `None` if nothing was written there.
    pub(super) fn find_block(
        &self,
        inode: &Inode,
        index: u64,
    ) -> Result<Option<BlockNumber>, Errno> {
        let path = self.path_to(index)?;
        let mut place = Place::Inode(path.slot);
        for &offset in path.offsets() {
            let Some(pointers) = self.read_pointer(inode, place)? else {
                return Ok(None);
            };
            place = Place::Block(pointers, offset);
        }
        self.read_pointer(inode, place)
    }

    /// Makes `block` the one at `index` of a file, with all blocks of pointers
    /// that it takes to get there.
    pub(super) fn add_block(
        &mut self,
        inode: &mut Inode,
        index: u64,
        block: BlockNumber,
    ) -> Result<(), Errno> {
        let path = self.path_to(index)?;
        let mut place = Place::Inode(path.slot);
        for &offset in path.offsets() {
            let pointers = self.find_or_add_pointers(inode, place)?;
            place = Place::Block(pointers, offset);
        }
        self.write_pointer(inode, place, block)
    }

    /// The block of pointers that `place` leads to, which is new if there was
    /// none.
    fn find_or_add_pointers(
        &mut self,
        inode: &mut Inode,
        place: Place,
    ) -> Result<BlockNumber, Errno> {
        if let Some(pointers) = self.read_pointer(inode, place)? {
            return Ok(pointers);
        }
        let pointers = self.new_block(0, &[])?;
        self.write_pointer(inode, place, pointers)?;
        Ok(pointers)
    }

    fn path_to(&self, index: u64) -> Result<Path, Errno> {
        let pointers_per_block = self.geometry.block_size / POINTER_BYTES;
        Path::to(index, pointers_per_block as u64).ok_or(Errno::Io)
    }

    fn read_pointer(&self, inode: &Inode, place: Place) -> Result<Option<BlockNumber>, Errno> {
        let number = match place {
            Place::Inode(slot) => inode.pointer(slot),
            Place::Block(block, index) => {
                let mut bytes = [0; POINTER_BYTES];
                self.volume
                    .read(block, (index * POINTER_BYTES) as u64, &mut bytes)?;
                u32::from_le_bytes(bytes)
            }
        };
        self.geometry.block(number)
    }

    fn write_pointer(
        &self,
        inode: &mut Inode,
        place: Place,
        block: BlockNumber,
    ) -> Result<(), Errno> {
        match place {
            Place::Inode(slot) => inode.set_pointer(slot, block.0),
            Place::Block(pointers, index) => self.volume.write(
                pointers,
                (index * POINTER_BYTES) as u64,
                &block.0.to_le_bytes(),
            )?,
        }
        inode.count_block(self.geometry.block_size);
        Ok(())
    }

    /// Frees every block of a file whose inode does not point to them any more.
    pub(super) fn free_contents(&mut self, old_inode: &Inode) -> Result<(), Errno> {
        for slot in 0..POINTER_COUNT {
            if let Some(block) = self.geometry.block(old_inode.pointer(slot))? {
                self.free_tree(block, (slot + 1).saturating_sub(DIRECT_COUNT))?;
            }
        }
        Ok(())
    }

    /// Frees a block, and first all that it leads to if it is `depth` levels
    /// above the contents.
    fn free_tree(&mut self, block: BlockNumber, depth: usize) -> Result<(), Errno> {
        if depth > 0 {
            for start in (0..self.geometry.block_size).step_by(BLOCK_SIZE) {
                self.free_targets(block, start..start + BLOCK_SIZE, depth - 1)?;
            }
        }
        self.groups.free_block(&self.volume, block)
    }

    /// Frees what the pointers in a part of a block lead to.
    fn free_targets(
        &mut self,
        block: BlockNumber,
        part: Range<usize>,
        depth: usize,
    ) -> Result<(), Errno> {
        let mut pointers = [0; BLOCK_SIZE];
        self.volume.read(block, part.start as u64, &mut pointers)?;
        for &pointer in pointers.as_chunks().0 {
            if let Some(target) = self.geometry.block(u32::from_le_bytes(pointer))? {
                self.free_tree(target, depth)?;
            }
        }
        Ok(())
    }
}
