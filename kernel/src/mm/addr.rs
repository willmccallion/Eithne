//! Translation between physical addresses and the kernel's direct map of them.

pub use kernel_core::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, VirtAddr, pages};

use super::layout::DIRECT_MAP_START;

/// Where the kernel reaches a physical address.
pub const fn phys_to_virt(address: PhysAddr) -> VirtAddr {
    DIRECT_MAP_START.offset(address.as_u64())
}

/// The physical address of something in the direct map.
pub const fn virt_to_phys(address: VirtAddr) -> PhysAddr {
    PhysAddr::new(address.as_u64() - DIRECT_MAP_START.as_u64())
}
