//! Structures on the disk, as the bytes that they consist of.

/// A structure whose numbers start with their lowest byte. Its users know the
/// offsets of the numbers, and what they do not know stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record<const SIZE: usize>(pub [u8; SIZE]);

impl<const SIZE: usize> Record<SIZE> {
    pub const EMPTY: Self = Self([0; SIZE]);

    pub const fn u16(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.0[offset], self.0[offset + 1]])
    }

    pub const fn u32(&self, offset: usize) -> u32 {
        let low = self.u16(offset) as u32;
        let high = self.u16(offset + 2) as u32;
        high << 16 | low
    }

    pub fn set_u16(&mut self, offset: usize, value: u16) {
        self.0[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    pub fn set_u32(&mut self, offset: usize, value: u32) {
        self.0[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
}
