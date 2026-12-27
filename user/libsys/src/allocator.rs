//! The heap behind `Box`, `Vec` and the other types of the `alloc` crate.
//!
//! Signal handlers must not allocate or free memory: they can interrupt the
//! program while it changes the heap.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::{self, NonNull};

use heap::Heap;

use crate::memory::grow;

type Grow = fn(usize) -> Option<NonNull<u8>>;

struct ProgramHeap(UnsafeCell<Heap<Grow>>);

// SAFETY: a program has only one thread, and its signal handlers do not use the
// heap.
unsafe impl Sync for ProgramHeap {}

#[global_allocator]
// SAFETY: every region that `grow_program` returns is new.
static PROGRAM_HEAP: ProgramHeap = ProgramHeap(UnsafeCell::new(unsafe { Heap::new(grow_program) }));

fn grow_program(size: usize) -> Option<NonNull<u8>> {
    grow(size).ok()
}

fn pointer_or_null(memory: Option<NonNull<u8>>) -> *mut u8 {
    memory.map_or(ptr::null_mut(), NonNull::as_ptr)
}

// SAFETY: the heap returns memory that fits the layout and is not in use, and
// does not panic.
unsafe impl GlobalAlloc for ProgramHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: nothing else uses the heap during this call.
        let heap = unsafe { &mut *self.0.get() };
        pointer_or_null(heap.allocate(layout))
    }

    unsafe fn dealloc(&self, memory: *mut u8, _layout: Layout) {
        // SAFETY: nothing else uses the heap during this call.
        let heap = unsafe { &mut *self.0.get() };
        // SAFETY: the heap returned this pointer, so it is not null.
        let memory = unsafe { NonNull::new_unchecked(memory) };
        // SAFETY: the caller guarantees that this memory came from the heap.
        unsafe { heap.free(memory) };
    }

    unsafe fn realloc(&self, memory: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: nothing else uses the heap during this call.
        let heap = unsafe { &mut *self.0.get() };
        // SAFETY: the heap returned this pointer, so it is not null.
        let memory = unsafe { NonNull::new_unchecked(memory) };
        // SAFETY: the caller guarantees that this memory came from the heap, for
        // this layout.
        pointer_or_null(unsafe { heap.reallocate(memory, layout, new_size) })
    }
}
