//! Kernel stacks.

use kernel_core::buddy::Order;

use crate::arch::context::call_on_stack;
use crate::arch::trap_frame::TrapFrame;
use crate::mm::addr::{PAGE_SIZE, PhysAddr, VirtAddr, phys_to_virt};
use crate::mm::frame;

/// A task's kernel stack, freed when dropped.
pub struct TaskStack {
    bottom: PhysAddr,
}

impl TaskStack {
    const PAGES: usize = 16;

    pub fn allocate() -> Option<Self> {
        let bottom = frame::alloc_pages(Order::containing(Self::PAGES)?)?;
        Some(Self { bottom })
    }

    /// The first address past the stack, which grows down from there.
    pub const fn top(&self) -> VirtAddr {
        phys_to_virt(self.bottom).offset((Self::PAGES * PAGE_SIZE) as u64)
    }

    /// Leave the current stack for this one, and call `function` there.
    pub fn call<T>(self, function: fn(T) -> !, argument: T) -> ! {
        // SAFETY: nothing else uses the stack, which is made of whole pages.
        // As this never returns, the stack is never freed.
        unsafe { call_on_stack(self.top(), function, argument) }
    }

    /// Place the registers that a new task starts with at the top of its
    /// stack. Returns the RSP to resume it with.
    pub const fn place_frame(&self, frame: TrapFrame) -> u64 {
        let rsp = self.top().as_u64() - size_of::<TrapFrame>() as u64;
        // SAFETY: the stack is mapped, larger than a frame and not in use yet.
        unsafe { (rsp as *mut TrapFrame).write(frame) };
        rsp
    }
}

impl Drop for TaskStack {
    fn drop(&mut self) {
        if let Some(order) = Order::containing(Self::PAGES) {
            // SAFETY: `allocate` took the block with this order, and only a
            // task that no longer runs is dropped.
            unsafe { frame::dealloc_pages(self.bottom, order) };
        }
    }
}
