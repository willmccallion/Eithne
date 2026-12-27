//! The kernel's heap.
//!
//! Small allocations share pages that are divided into objects of one size.
//! Larger ones get a block of pages each.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{self, NonNull};

use kernel_core::buddy::Order;

use super::addr::{PAGE_SIZE, PhysAddr};
use super::frame;
use crate::sync::IrqSpinlock;

/// Objects have a power of two as their size, from this one on.
const SMALLEST_OBJECT: usize = 8;
const OBJECT_SIZE_COUNT: usize = 9;
const LARGEST_OBJECT: usize = SMALLEST_OBJECT << (OBJECT_SIZE_COUNT - 1);

const _: () = assert!(size_of::<FreeObject>() <= SMALLEST_OBJECT);

/// What an allocation gets, which is always aligned to its own size.
enum Space {
    /// An object, whose size is the smallest one shifted by this.
    Object(usize),
    Block(Order),
}

impl Space {
    /// `None` if there are no blocks that large.
    fn containing(layout: Layout) -> Option<Self> {
        let size = layout.size().max(layout.align()).max(SMALLEST_OBJECT);
        if size > LARGEST_OBJECT {
            return Order::containing(size.div_ceil(PAGE_SIZE)).map(Self::Block);
        }
        let shift = size.next_power_of_two().ilog2() - SMALLEST_OBJECT.ilog2();
        Some(Self::Object(shift as usize))
    }
}

/// What an object holds while it is free.
struct FreeObject {
    next: Option<NonNull<Self>>,
}

/// The free objects of one size.
struct ObjectList {
    first: Option<NonNull<FreeObject>>,
}

// SAFETY: free objects belong to their list, whichever task uses it.
unsafe impl Send for ObjectList {}

impl ObjectList {
    fn take(&mut self, object_size: usize) -> Option<NonNull<u8>> {
        if self.first.is_none() {
            self.add_page(object_size)?;
        }
        let object = self.first?;
        // SAFETY: objects in the list are valid, and nothing else uses them.
        self.first = unsafe { object.read() }.next;
        Some(object.cast())
    }

    /// # Safety
    /// The object must have the size that this list is for, and nothing may use
    /// it any more.
    const unsafe fn put(&mut self, object: NonNull<u8>) {
        let object = object.cast::<FreeObject>();
        // SAFETY: the caller hands the object over, which is large enough.
        unsafe { object.write(FreeObject { next: self.first }) };
        self.first = Some(object);
    }

    fn add_page(&mut self, object_size: usize) -> Option<()> {
        let page = pointer_to(frame::alloc_frame()?)?;
        // The list hands out the last one first, so that is the lowest address.
        for offset in (0..PAGE_SIZE).step_by(object_size).rev() {
            // SAFETY: the offset is within the page.
            let object = unsafe { page.add(offset) };
            // SAFETY: the page is new, and its size is a multiple of an object's.
            unsafe { self.put(object) };
        }
        Some(())
    }
}

/// The kernel reaches its heap where the memory is physically.
const fn pointer_to(memory: PhysAddr) -> Option<NonNull<u8>> {
    NonNull::new(ptr::with_exposed_provenance_mut(memory.as_u64() as usize))
}

struct KernelHeap {
    /// A list for each size, so allocations of different sizes never wait for
    /// each other.
    objects: [IrqSpinlock<ObjectList>; OBJECT_SIZE_COUNT],
}

// SAFETY: objects and blocks are large enough, aligned to their size, and handed
// out only once until they are freed.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let memory = Space::containing(layout).and_then(|space| match space {
            Space::Object(shift) => self.objects[shift].lock().take(SMALLEST_OBJECT << shift),
            Space::Block(order) => pointer_to(frame::alloc_pages(order)?),
        });
        memory.map_or(ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        let (Some(space), Some(memory)) = (Space::containing(layout), NonNull::new(memory)) else {
            return;
        };
        match space {
            // SAFETY: `alloc` took the object from this list for the same
            // layout, and the caller is done with it.
            Space::Object(shift) => unsafe { self.objects[shift].lock().put(memory) },
            Space::Block(order) => {
                let block = PhysAddr::new(memory.addr().get() as u64);
                // SAFETY: as for an object.
                unsafe { frame::dealloc_pages(block, order) };
            }
        }
    }
}

#[global_allocator]
static KERNEL_HEAP: KernelHeap = KernelHeap {
    objects: [const { IrqSpinlock::new(ObjectList { first: None }) }; OBJECT_SIZE_COUNT],
};
