//! Translation between physical addresses and the kernel's direct map of them.

use core::sync::atomic::{AtomicU64, Ordering};

pub use kernel_core::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, VirtAddr};

/// How far memory is from its physical address. The firmware maps it right
/// there, so this is 0 until the kernel has a map of its own.
static DIRECT_MAP_START: AtomicU64 = AtomicU64::new(0);

/// Reach physical memory from `start` on.
///
/// # Safety
/// The CPU must use page tables that map all of it there.
pub unsafe fn use_direct_map(start: u64) {
    DIRECT_MAP_START.store(start, Ordering::Release);
}

/// Where the kernel reaches a physical address.
pub fn phys_to_virt(address: PhysAddr) -> VirtAddr {
    VirtAddr::new(DIRECT_MAP_START.load(Ordering::Acquire) + address.as_u64())
}
