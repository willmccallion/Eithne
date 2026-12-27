//! The kernel's physical frame allocator.

use abi::Errno;
use kernel_core::buddy::{BuddyAllocator, Order};
use uefi::mem::memory_map::MemoryMap;

use super::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, phys_to_virt};
use super::layout::DIRECT_MAP_START;
use super::memory_map::{MANAGEABLE, free_regions, managed_region};
use crate::sync::{IrqSpinlock, Once};

static FRAME_ALLOCATOR: Once<IrqSpinlock<BuddyAllocator>> = Once::new();

/// Hand out the free memory in `map` from here on.
///
/// # Safety
/// The firmware must be gone, and the direct map must be there.
pub unsafe fn init(map: &impl MemoryMap) -> Result<(), Errno> {
    let managed = managed_region(map);
    // SAFETY: nothing uses the free memory without the firmware, and the direct
    // map covers all that is managed.
    let allocator = unsafe { BuddyAllocator::new(&managed, DIRECT_MAP_START, free_regions(map)) };
    let _ = FRAME_ALLOCATOR.set(IrqSpinlock::new(allocator.ok_or(Errno::NoMemory)?));
    Ok(())
}

/// Hand out the memory in `region` too from here on, except for any part that
/// the kernel does not manage.
///
/// # Safety
/// The region must be in the firmware's map. The allocator must not have it
/// yet, and nothing may use it any more.
pub unsafe fn add(region: MemoryRegion) {
    if let Some(allocator) = FRAME_ALLOCATOR.get() {
        // SAFETY: the caller guarantees the same.
        unsafe { allocator.lock().add(region.overlap(&MANAGEABLE)) };
    }
}

/// Allocate a single 4 KiB frame.
pub fn alloc_frame() -> Option<PhysAddr> {
    alloc_pages(Order::PAGE)
}

/// Allocate a single 4 KiB frame filled with zeroes.
pub fn alloc_zeroed_frame() -> Option<PhysAddr> {
    let frame = alloc_frame()?;
    // SAFETY: the direct map covers the frame, and nothing else uses it yet.
    unsafe {
        phys_to_virt(frame)
            .as_mut_ptr::<u8>()
            .write_bytes(0, PAGE_SIZE);
    }
    Some(frame)
}

/// Deallocate a single 4 KiB frame.
///
/// # Safety
/// The frame must have come from `alloc_frame`, and nothing may use it any more.
pub unsafe fn dealloc_frame(frame: PhysAddr) {
    // SAFETY: the caller guarantees the same.
    unsafe { dealloc_pages(frame, Order::PAGE) };
}

/// Allocate a block of contiguous pages.
pub fn alloc_pages(order: Order) -> Option<PhysAddr> {
    FRAME_ALLOCATOR.get()?.lock().allocate(order)
}

/// Deallocate a block of contiguous pages.
///
/// # Safety
/// The block must have come from `alloc_pages` with the same order, and
/// nothing may use it any more.
pub unsafe fn dealloc_pages(addr: PhysAddr, order: Order) {
    if let Some(allocator) = FRAME_ALLOCATOR.get() {
        // SAFETY: the caller guarantees the same.
        unsafe { allocator.lock().free(addr, order) };
    }
}

/// Return the number of free pages.
pub fn free_page_count() -> usize {
    FRAME_ALLOCATOR
        .get()
        .map_or(0, |allocator| allocator.lock().free_page_count())
}
