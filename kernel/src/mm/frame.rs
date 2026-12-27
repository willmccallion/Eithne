//! The kernel's physical frames: which are free, and which are shared.

use core::slice;

use abi::Errno;
use kernel_core::addr::split_off;
use kernel_core::buddy::{BuddyAllocator, Order};
use kernel_core::share_counts::ShareCounts;
use uefi::mem::memory_map::MemoryMap;

use super::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, phys_to_virt};
use super::layout::DIRECT_MAP_START;
use super::memory_map::{MANAGEABLE, free_regions, managed_region};
use crate::sync::{IrqSpinlock, Once};

struct Frames {
    allocator: BuddyAllocator,
    shares: ShareCounts,
}

static FRAMES: Once<IrqSpinlock<Frames>> = Once::new();

/// Hand out the free memory in `map` from here on.
///
/// # Safety
/// The firmware must be gone, and the direct map must be there.
pub unsafe fn init(map: &impl MemoryMap) -> Result<(), Errno> {
    let managed = managed_region(map);
    let count = ShareCounts::count_for(&managed);
    let count_pages = (count * size_of::<u16>()).div_ceil(PAGE_SIZE);
    let (count_memory, regions) =
        split_off(free_regions(map), count_pages as u64).ok_or(Errno::NoMemory)?;
    // SAFETY: nothing uses the free memory without the firmware, and the
    // allocator does not get this part.
    let counts = unsafe { zeroed_counts(count_memory.start, count) };
    // SAFETY: nothing uses the free memory without the firmware, and the direct
    // map covers all that is managed.
    let allocator = unsafe { BuddyAllocator::new(&managed, DIRECT_MAP_START, regions) };
    let _ = FRAMES.set(IrqSpinlock::new(Frames {
        allocator: allocator.ok_or(Errno::NoMemory)?,
        shares: ShareCounts::new(managed.start, counts),
    }));
    Ok(())
}

/// Turn memory into `count` zeroes.
///
/// # Safety
/// The memory must have room for them, and nothing else may ever use it.
const unsafe fn zeroed_counts(start: PhysAddr, count: usize) -> &'static mut [u16] {
    let start = phys_to_virt(start).as_mut_ptr::<u16>();
    // SAFETY: the caller hands over the memory, which the direct map covers.
    unsafe { start.write_bytes(0, count) };
    // SAFETY: as above, and the counts now have a value.
    unsafe { slice::from_raw_parts_mut(start, count) }
}

/// Hand out the memory in `region` too from here on, except for any part that
/// the kernel does not manage.
///
/// # Safety
/// The region must be in the firmware's map. The allocator must not have it
/// yet, and nothing may use it any more.
pub unsafe fn add(region: MemoryRegion) {
    if let Some(frames) = FRAMES.get() {
        // SAFETY: the caller guarantees the same.
        unsafe { frames.lock().allocator.add(region.overlap(&MANAGEABLE)) };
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

/// Add an owner to a frame from `alloc_frame`. Returns `None` if it has too many.
pub fn share_frame(frame: PhysAddr) -> Option<()> {
    FRAMES.get()?.lock().shares.add_owner(frame)
}

/// Whether a frame from `alloc_frame` has more than one owner.
pub fn is_shared(frame: PhysAddr) -> bool {
    FRAMES
        .get()
        .is_some_and(|frames| frames.lock().shares.is_shared(frame))
}

/// Give up a single 4 KiB frame. It is free once every owner has done so.
///
/// # Safety
/// The caller must be an owner of the frame, which came from `alloc_frame`, and
/// not use it any more.
pub unsafe fn release_frame(frame: PhysAddr) {
    if let Some(frames) = FRAMES.get() {
        let mut frames = frames.lock();
        if frames.shares.remove_owner(frame) {
            // SAFETY: the last owner of the frame has just given it up.
            unsafe { frames.allocator.free(frame, Order::PAGE) };
        }
    }
}

/// Allocate a block of contiguous pages.
pub fn alloc_pages(order: Order) -> Option<PhysAddr> {
    FRAMES.get()?.lock().allocator.allocate(order)
}

/// Deallocate a block of contiguous pages.
///
/// # Safety
/// The block must have come from `alloc_pages` with the same order, and
/// nothing may use it any more.
pub unsafe fn dealloc_pages(addr: PhysAddr, order: Order) {
    if let Some(frames) = FRAMES.get() {
        // SAFETY: the caller guarantees the same.
        unsafe { frames.lock().allocator.free(addr, order) };
    }
}

/// Return the number of free pages.
pub fn free_page_count() -> usize {
    FRAMES
        .get()
        .map_or(0, |frames| frames.lock().allocator.free_page_count())
}
