//! The kernel's physical frame allocator.

use kernel_core::buddy::{BuddyAllocator, Order};

use super::addr::{PAGE_SIZE, PhysAddr, phys_to_virt};
use super::boot_info::BootMemoryInfo;
use crate::sync::{IrqSpinlock, Once};

static FRAME_ALLOCATOR: Once<IrqSpinlock<BuddyAllocator>> = Once::new();

/// Hand the usable memory to the frame allocator. Must be called once during boot.
#[allow(clippy::expect_used)] // Nothing can run without memory.
pub fn init(boot_info: &BootMemoryInfo) {
    let _ = FRAME_ALLOCATOR.call_once(|| {
        // SAFETY: the firmware reports these regions as unused, they start at
        // 1 MiB or above, and the identity map stays in place for good.
        let allocator = unsafe { BuddyAllocator::new(boot_info.usable_regions()) };
        IrqSpinlock::new(allocator.expect("no memory region holds the frame bitmap"))
    });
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
