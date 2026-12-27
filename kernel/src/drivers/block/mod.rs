//! Devices that store fixed-size blocks.
#![expect(dead_code, reason = "the disk is set up, but nothing uses it yet")]

mod virtio_blk;
mod virtqueue;

pub use virtio_blk::init;

/// Why a block could not be read or written.
#[derive(Debug)]
pub enum IoError {
    Timeout,
    DeviceNotReady,
    InvalidOperation,
    BufferTooSmall,
    HardwareError,
}

/// A device that reads and writes whole blocks.
pub trait BlockDevice {
    /// Read the block with the number `lba`.
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), IoError>;

    /// Write the block with the number `lba`.
    fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), IoError>;

    /// The size of a block in bytes.
    fn block_size(&self) -> usize;

    fn block_count(&self) -> u64;
}
