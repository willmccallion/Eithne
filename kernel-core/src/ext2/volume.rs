//! The disk as blocks of the size that the file system uses.

use abi::Errno;

use crate::block_device::BlockDevice;

/// Which block of the file system is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockNumber(pub u32);

/// A disk, and the size of the file system's blocks.
pub struct Volume<'disk> {
    pub device: &'disk dyn BlockDevice,
    pub block_size: usize,
}

impl Volume<'_> {
    /// Fills `target` with what is `offset` bytes after the start of a block.
    pub fn read(&self, block: BlockNumber, offset: u64, target: &mut [u8]) -> Result<(), Errno> {
        read_exactly(self.device, self.locate(block, offset), target)
    }

    /// Stores `source` at `offset` bytes after the start of a block.
    pub fn write(&self, block: BlockNumber, offset: u64, source: &[u8]) -> Result<(), Errno> {
        write_completely(self.device, self.locate(block, offset), source)
    }

    fn locate(&self, block: BlockNumber, offset: u64) -> u64 {
        u64::from(block.0) * self.block_size as u64 + offset
    }
}

/// Fails if the device ends before `target` is full.
pub fn read_exactly(device: &dyn BlockDevice, offset: u64, target: &mut [u8]) -> Result<(), Errno> {
    match device.read_at(offset, target)? {
        length if length == target.len() => Ok(()),
        _ => Err(Errno::Io),
    }
}

/// Fails if the device ends before all of `source` is stored.
pub fn write_completely(device: &dyn BlockDevice, offset: u64, source: &[u8]) -> Result<(), Errno> {
    match device.write_at(offset, source) {
        Ok(length) if length == source.len() => Ok(()),
        _ => Err(Errno::Io),
    }
}
