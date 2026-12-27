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

    /// The last multiple of `align`, a power of two, up to this address.
    #[must_use]
    pub const fn align_down(self, align: u64) -> Self {
        Self(self.0 & !(align - 1))
    }

    /// How far the address is from the start of its page.
    #[must_use]
    pub const fn offset_in_page(self) -> usize {
        self.0 as usize % PAGE_SIZE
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

/// The first address of each page that has a byte from `start` up to `end`.
/// There are none if `end` does not come after `start`.
pub fn pages(start: VirtAddr, end: VirtAddr) -> impl Iterator<Item = VirtAddr> {
    let first = if start < end {
        start.align_down(PAGE_SIZE as u64)
    } else {
        end
    };
    (first.as_u64()..end.as_u64())
        .step_by(PAGE_SIZE)
        .map(VirtAddr::new)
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
    /// The frames from `start` up to `end`. There are none if `end` does not
    /// come after `start`.
    #[must_use]
    pub const fn between(start: PhysAddr, end: PhysAddr) -> Self {
        Self {
            start,
            page_count: end.as_u64().saturating_sub(start.as_u64()) / PAGE_SIZE as u64,
        }
    }

    /// The first byte after the region.
    #[must_use]
    pub const fn end(&self) -> PhysAddr {
        self.start.offset(self.page_count * PAGE_SIZE as u64)
    }

    /// The frames that are in both regions.
    #[must_use]
    pub fn overlap(&self, other: &Self) -> Self {
        Self::between(self.start.max(other.start), self.end().min(other.end()))
    }

    /// The region without its first `page_count` frames.
    #[must_use]
    pub const fn without_first(&self, page_count: u64) -> Self {
        Self::between(self.start.offset(page_count * PAGE_SIZE as u64), self.end())
    }
}

/// Splits `page_count` frames off the first region that has as many. Returns
/// them, and the regions without them.
pub fn split_off<Regions: Iterator<Item = MemoryRegion> + Clone>(
    regions: Regions,
    page_count: u64,
) -> Option<(
    MemoryRegion,
    impl Iterator<Item = MemoryRegion> + Clone + use<Regions>,
)> {
    let start = regions
        .clone()
        .find(|region| region.page_count >= page_count)?
        .start;
    let rest = regions.map(move |region| {
        if region.start == start {
            region.without_first(page_count)
        } else {
            region
        }
    });
    Some((MemoryRegion { start, page_count }, rest))
}

#[cfg(test)]
mod tests {
    use super::{MemoryRegion, PhysAddr, VirtAddr, pages, split_off};
    use std::vec::Vec;

    const fn region(start: u64, end: u64) -> MemoryRegion {
        MemoryRegion::between(PhysAddr::new(start), PhysAddr::new(end))
    }

    #[test]
    fn regions_overlap_in_the_frames_that_both_have() {
        let middle = region(0x3000, 0x6000);
        assert_eq!(
            region(0x1000, 0x4000).overlap(&middle),
            region(0x3000, 0x4000)
        );
        assert_eq!(
            region(0x5000, 0x9000).overlap(&middle),
            region(0x5000, 0x6000)
        );
        assert_eq!(region(0x1000, 0x9000).overlap(&middle), middle);
    }

    #[test]
    fn regions_apart_from_each_other_have_no_overlap() {
        let low = region(0x1000, 0x2000);
        let high = region(0x4000, 0x5000);
        assert_eq!(low.overlap(&high).page_count, 0);
        assert_eq!(high.overlap(&low).page_count, 0);
    }

    #[test]
    fn frames_are_split_off_the_first_region_with_enough() {
        let regions = [
            region(0x1000, 0x2000),
            region(0x4000, 0x8000),
            region(0x9000, 0xF000),
        ];
        let (frames, rest) = split_off(regions.into_iter(), 3).unwrap();
        assert_eq!(frames, region(0x4000, 0x7000));
        assert_eq!(
            rest.collect::<Vec<_>>(),
            [regions[0], region(0x7000, 0x8000), regions[2]]
        );
    }

    #[test]
    fn frames_are_not_split_off_regions_that_are_too_small() {
        let regions = [region(0x1000, 0x2000), region(0x4000, 0x6000)];
        assert!(split_off(regions.into_iter(), 3).is_none());
    }

    fn page_starts(start: u64, end: u64) -> Vec<u64> {
        pages(VirtAddr::new(start), VirtAddr::new(end))
            .map(VirtAddr::as_u64)
            .collect()
    }

    #[test]
    fn pages_include_those_covered_in_part() {
        assert_eq!(page_starts(0x1fff, 0x3001), [0x1000, 0x2000, 0x3000]);
        assert_eq!(page_starts(0x1000, 0x3000), [0x1000, 0x2000]);
    }

    #[test]
    fn an_empty_range_has_no_pages() {
        assert!(page_starts(0x1800, 0x1800).is_empty());
        assert!(page_starts(0x3000, 0x1000).is_empty());
    }

    #[test]
    fn align_down_moves_to_the_boundary_before() {
        assert_eq!(VirtAddr::new(0x2000).align_down(0x1000).as_u64(), 0x2000);
        assert_eq!(VirtAddr::new(0x2fff).align_down(0x1000).as_u64(), 0x2000);
    }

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
