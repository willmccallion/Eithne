//! What the firmware says about the machine's memory.

use uefi::boot::MemoryType;
use uefi::mem::memory_map::{MemoryAttribute, MemoryDescriptor, MemoryMap};

use super::addr::{MemoryRegion, PhysAddr};
use crate::arch::paging::INITIAL_MAP_END;

/// Memory below this has structures of the firmware in it that not every
/// machine reports.
const LOW_MEMORY_END: PhysAddr = PhysAddr::new(1 << 20);

/// Where the kernel can use memory.
pub const MANAGEABLE: MemoryRegion = MemoryRegion::between(LOW_MEMORY_END, INITIAL_MAP_END);

/// A region with all the memory that the kernel can use.
pub fn managed_region(map: &impl MemoryMap) -> MemoryRegion {
    let end = map
        .entries()
        .filter(|descriptor| is_memory(descriptor))
        .map(|descriptor| region_of(descriptor).end())
        .max()
        .unwrap_or(LOW_MEMORY_END);
    MemoryRegion::between(LOW_MEMORY_END, end).overlap(&MANAGEABLE)
}

/// The memory that nothing uses.
pub fn free_regions(map: &impl MemoryMap) -> impl Iterator<Item = MemoryRegion> + Clone {
    manageable_regions(map, &[MemoryType::CONVENTIONAL])
}

/// The memory that the firmware only needs while its services are there.
pub fn firmware_regions(map: &impl MemoryMap) -> impl Iterator<Item = MemoryRegion> + Clone {
    manageable_regions(
        map,
        &[
            MemoryType::BOOT_SERVICES_CODE,
            MemoryType::BOOT_SERVICES_DATA,
        ],
    )
}

/// What the firmware needs for the services that it still offers to a running
/// kernel, which can include the memory of devices.
pub fn runtime_regions(map: &impl MemoryMap) -> impl Iterator<Item = MemoryRegion> + Clone {
    map.entries()
        .filter(|descriptor| descriptor.att.contains(MemoryAttribute::RUNTIME))
        .map(region_of)
}

/// The memory of these types that the kernel can use, as regions that are not
/// empty.
fn manageable_regions(
    map: &impl MemoryMap,
    types: &'static [MemoryType],
) -> impl Iterator<Item = MemoryRegion> + Clone {
    map.entries()
        .filter(|descriptor| types.contains(&descriptor.ty))
        .map(|descriptor| region_of(descriptor).overlap(&MANAGEABLE))
        .filter(|region| region.page_count > 0)
}

const fn region_of(descriptor: &MemoryDescriptor) -> MemoryRegion {
    MemoryRegion {
        start: PhysAddr::new(descriptor.phys_start),
        page_count: descriptor.page_count,
    }
}

const fn is_memory(descriptor: &MemoryDescriptor) -> bool {
    !matches!(
        descriptor.ty,
        MemoryType::RESERVED | MemoryType::MMIO | MemoryType::MMIO_PORT_SPACE
    )
}
