//! The heap that a program grows and shrinks with `brk`.

use core::slice;

use libsys::syscall::sys_sbrk;

use super::{Case, cases};
use crate::check::{Failure, expect};

pub const CASES: &[Case] = cases![
    heap_grows_with_zeroed_memory,
    heap_shrinks_back_to_its_start,
    break_below_the_heap_is_refused,
    failed_growth_leaves_the_heap_usable,
];

const TWO_PAGES: isize = 2 * 4096;

/// More than the boot tests' machine has.
const TOO_MUCH: isize = 1 << 30;

fn heap_grows_with_zeroed_memory() -> Result<(), Failure> {
    let start = sys_sbrk(TWO_PAGES);
    expect(!start.is_null(), "the heap grows")?;
    // SAFETY: the heap just grew by this many bytes, and nothing else uses them.
    let grown = unsafe { slice::from_raw_parts_mut(start, TWO_PAGES as usize) };
    expect(grown.iter().all(|&byte| byte == 0), "new memory is zeroed")?;
    grown.fill(1);
    expect(
        grown.iter().all(|&byte| byte == 1),
        "new memory is writable",
    )
}

fn heap_shrinks_back_to_its_start() -> Result<(), Failure> {
    let start = sys_sbrk(TWO_PAGES);
    expect(!sys_sbrk(-TWO_PAGES).is_null(), "the heap shrinks")?;
    expect(sys_sbrk(0) == start, "the break is back where it was")
}

fn break_below_the_heap_is_refused() -> Result<(), Failure> {
    let start = sys_sbrk(0);
    expect(sys_sbrk(-TWO_PAGES).is_null(), "the program stays mapped")?;
    expect(sys_sbrk(0) == start, "the break does not move")
}

fn failed_growth_leaves_the_heap_usable() -> Result<(), Failure> {
    let start = sys_sbrk(0);
    expect(sys_sbrk(TOO_MUCH).is_null(), "there is not enough memory")?;
    expect(
        sys_sbrk(TWO_PAGES) == start,
        "a smaller request still works",
    )
}
