//! The heap behind `Box`, `Vec` and the other types of the `alloc` crate.
//!
//! Signal handlers must not allocate or free memory: they can interrupt the
//! program while it changes the heap.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::{self, NonNull};

use heap::Heap;

use crate::syscall::sys_sbrk;

type Grow = fn(usize) -> Option<NonNull<u8>>;

struct ProgramHeap(UnsafeCell<Heap<Grow>>);

// SAFETY: a program has only one thread, and its signal handlers do not use the
// heap.
unsafe impl Sync for ProgramHeap {}

#[global_allocator]
// SAFETY: every region that `grow_program` returns is new.
static PROGRAM_HEAP: ProgramHeap = ProgramHeap(UnsafeCell::new(unsafe { Heap::new(grow_program) }));

fn grow_program(size: usize) -> Option<NonNull<u8>> {
    NonNull::new(sys_sbrk(isize::try_from(size).ok()?))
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
        // SAFETY: nothing else uses the heap during this call, and the caller
        // guarantees that the memory came from it, so it is not null.
        unsafe { (*self.0.get()).free(NonNull::new_unchecked(memory)) };
    }

    unsafe fn realloc(&self, memory: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc`, and the memory has this layout.
        pointer_or_null(unsafe {
            (*self.0.get()).reallocate(NonNull::new_unchecked(memory), layout, new_size)
        })
    }
}
