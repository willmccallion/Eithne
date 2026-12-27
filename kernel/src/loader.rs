//! Loads programs into address spaces of their own.

use abi::Errno;
use kernel_core::addr::pages;
use kernel_core::elf::{Program, Segment};

use crate::arch::x86_64::AddressSpace;
use crate::arch::x86_64::paging::{MapError, PagePermissions};
use crate::mm::addr::{PAGE_SIZE, VirtAddr};
use crate::mm::heap_range::HeapRange;

/// A program that is ready to run.
pub struct LoadedProgram {
    pub memory: AddressSpace,
    pub entry_point: VirtAddr,
    pub stack_top: VirtAddr,
    pub heap: HeapRange,
}

/// Size of a program's stack.
pub const STACK_SIZE: usize = 64 * 1024;
/// The first address after the stack, counted like the others here from the
/// start of the program's memory.
const STACK_TOP: u64 = 0x7FFF_0000;
const STACK_BOTTOM: u64 = STACK_TOP - STACK_SIZE as u64;
/// The end of the memory for the program itself and its heap. The page after
/// it stays unmapped, so that a full stack does not run into the heap.
const HEAP_LIMIT: u64 = STACK_BOTTOM - PAGE_SIZE as u64;

/// Load the program in `file` into a new address space.
pub fn load(file: &[u8]) -> Result<LoadedProgram, Errno> {
    let program = Program::parse(file, HEAP_LIMIT).ok_or(Errno::NotExecutable)?;
    let mut memory = AddressSpace::new()?;
    let base = memory.find_free_user_base().ok_or(Errno::NoMemory)?;

    for segment in &program.segments {
        load_segment(&mut memory, base, segment)?;
    }
    for relocation in &program.relocations {
        let target = base.as_u64().wrapping_add(relocation.target);
        memory
            .write(base.offset(relocation.address), &target.to_le_bytes())
            .map_err(|_| Errno::NotExecutable)?;
    }
    for page in pages(base.offset(STACK_BOTTOM), base.offset(STACK_TOP)) {
        memory.map_zeroed_page(page, PagePermissions::READ_WRITE)?;
    }

    let heap_start = base.offset(program.end()).align_up(PAGE_SIZE as u64);
    Ok(LoadedProgram {
        memory,
        entry_point: base.offset(program.entry_point),
        stack_top: base.offset(STACK_TOP),
        heap: HeapRange::new(heap_start, base.offset(HEAP_LIMIT)),
    })
}

fn load_segment(
    memory: &mut AddressSpace,
    base: VirtAddr,
    segment: &Segment<'_>,
) -> Result<(), MapError> {
    let start = base.offset(segment.address);
    let permissions = PagePermissions {
        writable: segment.is_writable,
        executable: segment.is_executable,
    };
    for page in pages(start, base.offset(segment.end())) {
        // Segments can share a page, which the first of them has mapped.
        if memory.user_page(page).is_none() {
            memory.map_zeroed_page(page, permissions)?;
        }
    }
    memory.write(start, segment.contents)
}
