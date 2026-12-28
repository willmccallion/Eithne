//! Kernel stacks.
//!
//! Each one lies above a page that is never mapped. A stack that grows too
//! large therefore ends in a double fault, which has a stack of its own,
//! instead of overwriting something else.

use alloc::vec::Vec;

use abi::Errno;
use kernel_core::fallible::try_push;

use crate::arch::context::call_on_stack;
use crate::arch::paging::{add_kernel_page, remove_kernel_page};
use crate::arch::trap_frame::TrapFrame;
use crate::mm::addr::{PAGE_SIZE, VirtAddr, pages};
use crate::mm::layout::KERNEL_STACKS_START;
use crate::sync::IrqSpinlock;

/// Size of a stack. The boot tests were measured to use less than 5 KiB of it.
const STACK_SIZE: usize = 16 * 1024;

/// The distance between two stacks.
const SLOT_SIZE: usize = PAGE_SIZE + STACK_SIZE;

/// Which slots have a stack. Whoever has the lock may add and remove pages.
static USED_SLOTS: IrqSpinlock<Vec<bool>> = IrqSpinlock::new(Vec::new());

/// A task's kernel stack, freed when dropped.
pub struct TaskStack {
    slot: usize,
}

impl TaskStack {
    pub fn allocate() -> Result<Self, Errno> {
        let mut used_slots = USED_SLOTS.lock();
        let stack = Self {
            slot: take_free_slot(&mut used_slots)?,
        };
        let added = stack.pages().try_for_each(|page| {
            // SAFETY: the slot was free, so it has no pages, and the lock is
            // held. The first stack is the one that the boot code runs on.
            unsafe { add_kernel_page(page) }
        });
        // Dropping the stack takes the lock.
        drop(used_slots);
        added?;
        Ok(stack)
    }

    fn pages(&self) -> impl Iterator<Item = VirtAddr> + use<> {
        let top = self.top();
        pages(VirtAddr::new(top.as_u64() - STACK_SIZE as u64), top)
    }

    /// The first address past the stack, which grows down from there.
    pub const fn top(&self) -> VirtAddr {
        KERNEL_STACKS_START.offset(((self.slot + 1) * SLOT_SIZE) as u64)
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
        let mut used_slots = USED_SLOTS.lock();
        for page in self.pages() {
            // SAFETY: only a task that no longer runs is dropped, and the lock
            // is held.
            unsafe { remove_kernel_page(page) };
        }
        used_slots[self.slot] = false;
    }
}

fn take_free_slot(used_slots: &mut Vec<bool>) -> Result<usize, Errno> {
    if let Some(slot) = used_slots.iter().position(|is_used| !is_used) {
        used_slots[slot] = true;
        return Ok(slot);
    }
    try_push(used_slots, true)?;
    Ok(used_slots.len() - 1)
}
