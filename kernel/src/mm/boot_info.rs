//! What the firmware says about the machine's memory.

use uefi::boot::MemoryType;
use uefi::mem::memory_map::{MemoryDescriptor, MemoryMap};

use super::addr::{MemoryRegion, PAGE_SIZE, PhysAddr};

/// More than machines have. The kernel leaves memory in further ones alone.
const REGIONS_MAX: usize = 128;

/// Memory below this has structures of the firmware in it that not every
/// machine reports.
const LOW_MEMORY_END: u64 = 1 << 20;

/// The memory that the kernel can use, in an array because there is no heap yet.
pub struct BootMemoryInfo {
    regions: [MemoryRegion; REGIONS_MAX],
    region_count: usize,
    /// The first address past all memory, usable or not.
    pub end: PhysAddr,
}

impl BootMemoryInfo {
    pub fn new(map: &impl MemoryMap) -> Self {
        let mut info = Self {
            regions: [MemoryRegion::EMPTY; REGIONS_MAX],
            region_count: 0,
            end: PhysAddr::new(0),
        };
        for descriptor in map.entries().filter(|descriptor| is_memory(descriptor)) {
            info.end = info.end.max(end_of(descriptor));
        }
        let usable = map.entries().filter_map(usable_region);
        for (place, region) in info.regions.iter_mut().zip(usable) {
            *place = region;
            info.region_count += 1;
        }
        info
    }

    pub const fn usable_regions(&self) -> &[MemoryRegion] {
        self.regions.split_at(self.region_count).0
    }
}

const fn end_of(descriptor: &MemoryDescriptor) -> PhysAddr {
    PhysAddr::new(descriptor.phys_start).offset(descriptor.page_count * PAGE_SIZE as u64)
}

const fn is_memory(descriptor: &MemoryDescriptor) -> bool {
    !matches!(
        descriptor.ty,
        MemoryType::RESERVED | MemoryType::MMIO | MemoryType::MMIO_PORT_SPACE
    )
}

/// The part of the memory that the kernel can use, unless that is nothing.
fn usable_region(descriptor: &MemoryDescriptor) -> Option<MemoryRegion> {
    let start = descriptor.phys_start.max(LOW_MEMORY_END);
    let size_bytes = end_of(descriptor).as_u64().checked_sub(start)?;
    let page_count = size_bytes / PAGE_SIZE as u64;
    let is_usable = descriptor.ty == MemoryType::CONVENTIONAL && page_count > 0;
    is_usable.then_some(MemoryRegion {
        start: PhysAddr::new(start),
        page_count,
    })
}
