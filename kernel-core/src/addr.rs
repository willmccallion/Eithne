//! Physical and virtual addresses.

use core::fmt;

/// Size of a page and of the frame that backs it.
pub const PAGE_SIZE: usize = 4096;

/// A physical memory address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PhysAddr(u64);

/// A virtual memory address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct VirtAddr(u64);

impl PhysAddr {
    /// The physical address with this number.
    #[must_use]
    pub const fn new(addr: u64) -> Self {
        Self(addr)
    }

    /// The address as a number.
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Whether the address is a multiple of `align`, a power of two.
    #[must_use]
    pub const fn is_aligned(self, align: u64) -> bool {
        self.0 & (align - 1) == 0
    }

    /// The address `bytes` further on.
    #[must_use]
    pub const fn offset(self, bytes: u64) -> Self {
        Self(self.0 + bytes)
    }
}

impl VirtAddr {
    /// The virtual address with this number.
    #[must_use]
    pub const fn new(addr: u64) -> Self {
        Self(addr)
    }

    /// The address as a number.
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Whether the address is a multiple of `align`, a power of two.
    #[must_use]
    pub const fn is_aligned(self, align: u64) -> bool {
        self.0 & (align - 1) == 0
    }

    /// The address `bytes` further on.
    #[must_use]
    pub const fn offset(self, bytes: u64) -> Self {
        Self(self.0 + bytes)
    }

    /// The first multiple of `align`, a power of two, from this address on.
    #[must_use]
    pub const fn align_up(self, align: u64) -> Self {
        Self((self.0 + align - 1) & !(align - 1))
    }

    /// The address as a pointer.
    #[must_use]
    pub const fn as_ptr<T>(self) -> *const T {
        self.0 as *const T
    }

    /// The address as a mutable pointer.
    #[must_use]
    pub const fn as_mut_ptr<T>(self) -> *mut T {
        self.0 as *mut T
    }
}

impl fmt::Display for PhysAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PhysAddr({:#x})", self.0)
    }
}

impl fmt::Display for VirtAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VirtAddr({:#x})", self.0)
    }
}

/// A run of physical frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    /// The first byte of the first frame.
    pub start: PhysAddr,
    /// How many frames follow on from `start`.
    pub page_count: u64,
}

impl MemoryRegion {
    /// A region without any frames.
    pub const EMPTY: Self = Self {
        start: PhysAddr::new(0),
        page_count: 0,
    };

    /// The first byte after the region.
    #[must_use]
    pub const fn end(&self) -> PhysAddr {
        self.start.offset(self.page_count * PAGE_SIZE as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::VirtAddr;

    #[test]
    fn align_up_keeps_an_aligned_address() {
        assert_eq!(VirtAddr::new(0x2000).align_up(0x1000).as_u64(), 0x2000);
    }

    #[test]
    fn align_up_moves_to_the_next_boundary() {
        assert_eq!(VirtAddr::new(0x2001).align_up(0x1000).as_u64(), 0x3000);
        assert_eq!(VirtAddr::new(0x2fff).align_up(0x1000).as_u64(), 0x3000);
    }
}
