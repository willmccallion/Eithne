//! The heap that a program grows and shrinks with `brk`.

use core::slice;

use libsys::Errno;
use libsys::memory::{end, grow, shrink};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};

pub const CASES: &[Case] = cases![
    heap_grows_with_zeroed_memory,
    heap_shrinks_back_to_its_start,
    break_below_the_heap_is_refused,
    failed_growth_leaves_the_heap_usable,
    heap_grows_to_half_of_a_tiny_machine,
];

const TWO_PAGES: usize = 2 * 4096;

/// Half of the memory of the smallest machine in the boot tests.
const HALF_OF_TINY: usize = 24 << 20;

/// More than the boot tests' machine has.
const TOO_MUCH: usize = 1 << 30;

fn heap_grows_with_zeroed_memory() -> Result<(), Failure> {
    let start = grow(TWO_PAGES)?;
    // SAFETY: the heap just grew by this many bytes, and nothing else uses them.
    let grown = unsafe { slice::from_raw_parts_mut(start.as_ptr(), TWO_PAGES) };
    expect(grown.iter().all(|&byte| byte == 0), "new memory is zeroed")?;
    grown.fill(1);
    expect(
        grown.iter().all(|&byte| byte == 1),
        "new memory is writable",
    )
}

fn heap_shrinks_back_to_its_start() -> Result<(), Failure> {
    let start = grow(TWO_PAGES)?;
    // SAFETY: nothing uses the memory from the line above.
    unsafe { shrink(TWO_PAGES) }?;
    expect(end()? == start.addr().get(), "the end is back where it was")
}

fn break_below_the_heap_is_refused() -> Result<(), Failure> {
    let end_before = end()?;
    // SAFETY: the kernel must refuse to take the program's own memory.
    let returned = unsafe { shrink(TWO_PAGES) };
    expect(returned.is_err(), "the program stays mapped")?;
    expect(end()? == end_before, "the end does not move")
}

fn failed_growth_leaves_the_heap_usable() -> Result<(), Failure> {
    let end_before = end()?;
    expect(
        failed_with(grow(TOO_MUCH), Errno::NoMemory),
        "there is not enough memory",
    )?;
    expect(
        grow(TWO_PAGES)?.addr().get() == end_before,
        "a smaller request still works",
    )
}

fn heap_grows_to_half_of_a_tiny_machine() -> Result<(), Failure> {
    let _start = grow(HALF_OF_TINY)?;
    Ok(())
}
