//! The memory of a program: its heap, and pages that it uses for the first time.

use core::hint::black_box;
use core::slice;

use libsys::file::{sys_pipe, sys_read, sys_write};
use libsys::memory::{end, grow, shrink};
use libsys::{Errno, Signal, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    heap_grows_with_zeroed_memory,
    heap_shrinks_back_to_its_start,
    break_below_the_heap_is_refused,
    failed_growth_leaves_the_heap_usable,
    heap_grows_to_half_of_a_tiny_machine,
    calls_can_write_to_memory_never_used_before,
    calls_can_read_memory_never_used_before,
    a_page_without_memory_left_ends_the_process,
];

const PAGE: usize = 4096;
const TWO_PAGES: usize = 2 * PAGE;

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

/// Memory that the program has from the start, and that nothing has used yet.
fn unused_memory() -> &'static mut [u8; TWO_PAGES] {
    static mut UNUSED: [u8; TWO_PAGES] = [0; TWO_PAGES];
    let unused = &raw mut UNUSED;
    // SAFETY: each case runs in a process of its own and calls this once.
    unsafe { &mut *unused }
}

fn calls_can_write_to_memory_never_used_before() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let _ = sys_write(pipe.writer, b"hello")?;
    let buffer = unused_memory();
    expect(sys_read(pipe.reader, buffer)? == 5, "the message arrives")?;
    let (message, rest) = buffer.split_at(5);
    expect(message == b"hello", "the message is whole")?;
    expect(rest.iter().all(|&byte| byte == 0), "the rest is zeroed")
}

fn calls_can_read_memory_never_used_before() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let mut buffer = [1; 8];
    let _ = sys_write(pipe.writer, &unused_memory()[..buffer.len()])?;
    let _ = sys_read(pipe.reader, &mut buffer)?;
    expect(buffer == [0; 8], "unused memory is zeroed")
}

fn a_page_without_memory_left_ends_the_process() -> Result<(), Failure> {
    let status = run_in_child(|| {
        while grow(PAGE).is_ok() {}
        black_box(unused_memory()).fill(1);
        0
    })?;
    expect(
        status == WaitStatus::Signaled(Signal::Kill),
        "the kernel ends the process",
    )
}
