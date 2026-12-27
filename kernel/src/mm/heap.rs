//! Slab-based kernel heap allocator.
//!
//! Small allocations (8–2048 bytes) use per-size-class slab caches with
//! O(1) alloc/free. Large allocations (> PAGE_SIZE) go directly to the
//! buddy frame allocator. This is a simplified version of Linux's SLUB.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;

use kernel_core::buddy::Order;

use super::addr::{PAGE_SIZE, PhysAddr};
use super::frame;
use crate::sync::IrqSpinlock;

/// Size classes: power-of-two from 8 to 2048.
const NUM_SIZE_CLASSES: usize = 9;
const SIZE_CLASSES: [usize; NUM_SIZE_CLASSES] = [8, 16, 32, 64, 128, 256, 512, 1024, 2048];

/// Find the size class index for a layout, or None if too large for slabs.
#[allow(clippy::inline_always)]
#[inline(always)]
const fn size_class_index(layout: Layout) -> Option<usize> {
    let s = layout.size();
    let a = layout.align();
    let size = if s > a { s } else { a };
    // Binary search through size classes
    let mut i = 0;
    while i < NUM_SIZE_CLASSES {
        if SIZE_CLASSES[i] >= size {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The block of pages for a layout too large for slabs, or None if no block
/// is large enough. Blocks are aligned to their own size.
const fn block_order(layout: Layout) -> Option<Order> {
    let size = if layout.size() > layout.align() {
        layout.size()
    } else {
        layout.align()
    };
    Order::containing(size.div_ceil(PAGE_SIZE))
}

/// Free object node stored inline in unused slab slots.
/// Minimum size class is 8 bytes, which fits a single pointer.
#[repr(C)]
struct FreeObject {
    next: *mut Self,
}

/// Per-size-class slab cache.
struct SlabCache {
    free_list: *mut FreeObject,
    object_size: usize,
}

// SAFETY: Only accessed under per-size-class IrqSpinlock.
unsafe impl Send for SlabCache {}

impl SlabCache {
    const fn new(object_size: usize) -> Self {
        Self {
            free_list: ptr::null_mut(),
            object_size,
        }
    }

    /// Allocate a new slab page and thread all its objects into the free list.
    #[allow(clippy::cast_ptr_alignment)]
    fn grow(&mut self) -> bool {
        let Some(page) = frame::alloc_frame() else {
            return false;
        };

        let base = page.as_u64() as *mut u8;
        let objects_per_page = PAGE_SIZE / self.object_size;

        // Thread objects backwards so the first object is at the head
        // (better cache locality for the next alloc).
        for i in (0..objects_per_page).rev() {
            let obj = unsafe { base.add(i * self.object_size) as *mut FreeObject };
            unsafe {
                (*obj).next = self.free_list;
            }
            self.free_list = obj;
        }

        true
    }

    fn alloc(&mut self) -> *mut u8 {
        if self.free_list.is_null() && !self.grow() {
            return ptr::null_mut();
        }

        let obj = self.free_list;
        unsafe {
            self.free_list = (*obj).next;
        }
        obj as *mut u8
    }

    #[allow(clippy::cast_ptr_alignment)]
    fn dealloc(&mut self, ptr: *mut u8) {
        let obj = ptr as *mut FreeObject;
        unsafe {
            (*obj).next = self.free_list;
        }
        self.free_list = obj;
    }
}

/// Kernel heap allocator with per-size-class slab caches.
///
/// Each size class has its own `IrqSpinlock`, so allocations of different
/// sizes never contend with each other.
pub struct KernelHeapAllocator {
    caches: [IrqSpinlock<SlabCache>; NUM_SIZE_CLASSES],
}

impl KernelHeapAllocator {
    pub const fn new() -> Self {
        Self {
            caches: [
                IrqSpinlock::new(SlabCache::new(8)),
                IrqSpinlock::new(SlabCache::new(16)),
                IrqSpinlock::new(SlabCache::new(32)),
                IrqSpinlock::new(SlabCache::new(64)),
                IrqSpinlock::new(SlabCache::new(128)),
                IrqSpinlock::new(SlabCache::new(256)),
                IrqSpinlock::new(SlabCache::new(512)),
                IrqSpinlock::new(SlabCache::new(1024)),
                IrqSpinlock::new(SlabCache::new(2048)),
            ],
        }
    }
}

unsafe impl GlobalAlloc for KernelHeapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if let Some(idx) = size_class_index(layout) {
            return self.caches[idx].lock().alloc();
        }
        block_order(layout)
            .and_then(frame::alloc_pages)
            .map_or(ptr::null_mut(), |addr| addr.as_u64() as *mut u8)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(idx) = size_class_index(layout) {
            self.caches[idx].lock().dealloc(ptr);
        } else if let Some(order) = block_order(layout) {
            // SAFETY: `alloc` took this block with the same layout, and the
            // caller is done with it.
            unsafe { frame::dealloc_pages(PhysAddr::new(ptr as u64), order) };
        }
    }
}

#[global_allocator]
static ALLOCATOR: KernelHeapAllocator = KernelHeapAllocator::new();
