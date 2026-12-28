//! What the kernel needs from a disk, and access to one as a row of bytes.

use core::iter::from_fn;
use core::ops::Range;

use abi::Errno;

/// Size of a block in bytes.
pub const BLOCK_SIZE: usize = 512;

/// The contents of a block.
pub type Block = [u8; BLOCK_SIZE];

/// Which block of a device is meant, counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockIndex(pub u64);

/// A device that reads and writes whole blocks.
pub trait BlockDevice: Sync {
    /// How many blocks the device has.
    fn block_count(&self) -> u64;

    /// Fills `block` with what is stored at `index`.
    ///
    /// # Errors
    /// [`Errno::Io`] if the device fails or has no such block.
    fn read_block(&self, index: BlockIndex, block: &mut Block) -> Result<(), Errno>;

    /// Stores `block` at `index`.
    ///
    /// # Errors
    /// [`Errno::Io`] if the device fails or has no such block.
    fn write_block(&self, index: BlockIndex, block: &Block) -> Result<(), Errno>;

    /// How many bytes the device stores.
    fn size(&self) -> u64 {
        self.block_count().saturating_mul(BLOCK_SIZE as u64)
    }

    /// Fills `target` from byte `offset` on, and returns how much it filled,
    /// which is less at the end of the device.
    ///
    /// # Errors
    /// [`Errno::Io`] if the device fails.
    fn read_at(&self, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        let length = length_before(self.size(), offset, target.len());
        for piece in pieces(offset, length, BLOCK_SIZE) {
            let mut block = [0; BLOCK_SIZE];
            self.read_block(BlockIndex(piece.index), &mut block)?;
            target[piece.in_buffer].copy_from_slice(&block[piece.in_block]);
        }
        Ok(length)
    }

    /// Stores `source` from byte `offset` on, and returns how much it stored,
    /// which is less at the end of the device. Nothing else may write to the
    /// same blocks meanwhile.
    ///
    /// # Errors
    /// [`Errno::NoSpace`] if `offset` is not before the end of the device, and
    /// [`Errno::Io`] if the device fails, maybe after storing a part.
    fn write_at(&self, offset: u64, source: &[u8]) -> Result<usize, Errno> {
        let length = length_before(self.size(), offset, source.len());
        if length == 0 && !source.is_empty() {
            return Err(Errno::NoSpace);
        }
        for piece in pieces(offset, length, BLOCK_SIZE) {
            let index = BlockIndex(piece.index);
            let mut block = [0; BLOCK_SIZE];
            if piece.in_block.len() < BLOCK_SIZE {
                self.read_block(index, &mut block)?;
            }
            block[piece.in_block].copy_from_slice(&source[piece.in_buffer]);
            self.write_block(index, &block)?;
        }
        Ok(length)
    }
}

/// How many of the `length` bytes from `offset` on come before `end`.
fn length_before(end: u64, offset: u64, length: usize) -> usize {
    let available = end.saturating_sub(offset);
    usize::try_from(available).map_or(length, |available| available.min(length))
}

/// The part of a transfer that is in one block.
pub(crate) struct Piece {
    /// Which block, counted from the start of what is read or written.
    pub(crate) index: u64,
    pub(crate) in_block: Range<usize>,
    pub(crate) in_buffer: Range<usize>,
}

/// Splits a transfer of `length` bytes from `offset` on where blocks end.
pub(crate) fn pieces(offset: u64, length: usize, block_size: usize) -> impl Iterator<Item = Piece> {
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::vec::Vec;

    use abi::Errno;

    use super::{BLOCK_SIZE, Block, BlockDevice, BlockIndex};

    const DISK_BLOCKS: usize = 3;
    const DISK_SIZE: usize = DISK_BLOCKS * BLOCK_SIZE;

    struct MemoryDisk(Mutex<[Block; DISK_BLOCKS]>);

    impl MemoryDisk {
        /// A disk where each byte differs from the ones around it.
        fn new() -> Self {
            let mut blocks = [[0; BLOCK_SIZE]; DISK_BLOCKS];
            for (offset, byte) in blocks.as_flattened_mut().iter_mut().enumerate() {
                *byte = (offset % 251) as u8;
            }
            Self(Mutex::new(blocks))
        }

        fn contents(&self) -> Vec<u8> {
            self.0.lock().unwrap().as_flattened().to_vec()
        }
    }

    impl BlockDevice for MemoryDisk {
        fn block_count(&self) -> u64 {
            DISK_BLOCKS as u64
        }

        fn read_block(&self, index: BlockIndex, block: &mut Block) -> Result<(), Errno> {
            *block = self.0.lock().unwrap()[index.0 as usize];
            Ok(())
        }

        fn write_block(&self, index: BlockIndex, block: &Block) -> Result<(), Errno> {
            self.0.lock().unwrap()[index.0 as usize] = *block;
            Ok(())
        }
    }

    struct BrokenDisk;

    impl BlockDevice for BrokenDisk {
        fn block_count(&self) -> u64 {
            DISK_BLOCKS as u64
        }

        fn read_block(&self, _index: BlockIndex, _block: &mut Block) -> Result<(), Errno> {
            Err(Errno::Io)
        }

        fn write_block(&self, _index: BlockIndex, _block: &Block) -> Result<(), Errno> {
            Err(Errno::Io)
        }
    }

    /// Transfers that start and end before, at and after the ends of blocks.
    fn transfers() -> impl Iterator<Item = (usize, usize)> {
        let edges = [0, 1, 511, 512, 513, 1023, 1024, 1025, DISK_SIZE];
        edges.into_iter().flat_map(move |start| {
            let ends = edges.into_iter().filter(move |&end| end > start);
            ends.map(move |end| (start, end))
        })
    }

    #[test]
    fn reads_return_the_bytes_at_their_offset() {
        let disk = MemoryDisk::new();
        for (start, end) in transfers() {
            let mut target = std::vec![0; end - start];
            assert_eq!(disk.read_at(start as u64, &mut target), Ok(end - start));
            assert_eq!(target, disk.contents()[start..end], "{start}..{end}");
        }
    }

    #[test]
    fn writes_change_only_the_bytes_they_cover() {
        for (start, end) in transfers() {
            let disk = MemoryDisk::new();
            let mut expected = disk.contents();
            expected[start..end].fill(0xFF);
            let source = std::vec![0xFF; end - start];
            assert_eq!(disk.write_at(start as u64, &source), Ok(end - start));
            assert_eq!(disk.contents(), expected, "{start}..{end}");
        }
    }

    #[test]
    fn transfers_stop_at_the_end_of_the_device() {
        let disk = MemoryDisk::new();
        let offset = DISK_SIZE as u64 - 10;
        assert_eq!(disk.read_at(offset, &mut [0; 20]), Ok(10));
        assert_eq!(disk.write_at(offset, &[0xFF; 20]), Ok(10));
    }

    #[test]
    fn nothing_is_stored_past_the_end_of_the_device() {
        let disk = MemoryDisk::new();
        for offset in [DISK_SIZE as u64, u64::MAX] {
            assert_eq!(disk.read_at(offset, &mut [0; 1]), Ok(0));
            assert_eq!(disk.write_at(offset, &[0; 1]), Err(Errno::NoSpace));
            assert_eq!(disk.write_at(offset, &[]), Ok(0));
        }
    }

    #[test]
    fn failures_of_the_device_are_passed_on() {
        assert_eq!(BrokenDisk.read_at(0, &mut [0; 1]), Err(Errno::Io));
        assert_eq!(BrokenDisk.write_at(0, &[0; 1]), Err(Errno::Io));
        assert_eq!(BrokenDisk.write_at(0, &[0; BLOCK_SIZE]), Err(Errno::Io));
    }
}
