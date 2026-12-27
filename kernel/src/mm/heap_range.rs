//! The part of a process's memory that `brk` grows and shrinks.

use abi::Errno;

use super::addr::{PAGE_SIZE, VirtAddr, pages};
use crate::arch::paging::{AddressSpace, MapError, PagePermissions};

/// A process's heap. It is mapped from `start` to `end`, the program break,
/// and can grow up to `limit`. All three are page boundaries.
#[derive(Debug, Clone, Copy)]
pub struct HeapRange {
    start: VirtAddr,
    end: VirtAddr,
    limit: VirtAddr,
}

impl HeapRange {
    /// An empty heap between two page boundaries.
    pub const fn new(start: VirtAddr, limit: VirtAddr) -> Self {
        Self {
            start,
            end: start,
            limit,
        }
    }

    /// The program break.
    pub const fn end(&self) -> VirtAddr {
        self.end
    }

    /// Move the program break to the first page boundary from `requested` on.
    /// If this fails, the heap stays as it was.
    pub fn move_end(
        &mut self,
        requested: VirtAddr,
        memory: &mut AddressSpace,
    ) -> Result<(), Errno> {
        if requested < self.start || requested > self.limit {
            return Err(Errno::NoMemory);
        }
        let new_end = requested.align_up(PAGE_SIZE as u64);
        if add_pages(self.end, new_end, memory).is_err() {
            free_pages(self.end, new_end, memory);
            return Err(Errno::NoMemory);
        }
        free_pages(new_end, self.end, memory);
        self.end = new_end;
        Ok(())
    }
}

/// Map pages that have their memory from the start, so that a program learns
/// here that there is not enough.
fn add_pages(start: VirtAddr, end: VirtAddr, memory: &mut AddressSpace) -> Result<(), MapError> {
    for page in pages(start, end) {
        memory.reserve_page(page, PagePermissions::READ_WRITE)?;
        let _ = memory.page_to_write(page)?;
    }
    Ok(())
}

fn free_pages(start: VirtAddr, end: VirtAddr, memory: &mut AddressSpace) {
    for page in pages(start, end) {
        memory.free_page(page);
    }
}
