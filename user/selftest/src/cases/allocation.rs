//! The heap that libsys gives a program for `Box`, `Vec` and the like.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr;

use libsys::syscall::sys_sbrk;

use super::{Case, cases};
use crate::check::{Failure, expect};

pub const CASES: &[Case] = cases![
    vectors_keep_their_contents,
    freed_memory_is_used_again,
    large_alignments_are_respected,
    program_can_move_the_break_itself,
    program_goes_on_after_running_out_of_memory,
];

const PAGE_SIZE: usize = 4096;

/// More than the boot tests' machine has.
const TOO_MUCH: usize = 1 << 30;

#[repr(align(4096))]
struct Page([u8; PAGE_SIZE]);

/// Vectors of different lengths that grow in turn, so that they move past each
/// other all the time.
fn grow_in_turn(vectors: &mut [Vec<usize>], rounds: usize) {
    for round in 0..rounds {
        for (index, vector) in vectors.iter_mut().enumerate() {
            vector.extend((0..=index).map(|_| round));
        }
    }
}

fn has_grown_for(vector: &[usize], index: usize, rounds: usize) -> bool {
    vector.len() == rounds * (index + 1)
        && vector
            .chunks(index + 1)
            .enumerate()
            .all(|(round, chunk)| chunk.iter().all(|&number| number == round))
}

fn vectors_keep_their_contents() -> Result<(), Failure> {
    const ROUNDS: usize = 200;
    let mut vectors = [const { Vec::new() }; 12];
    grow_in_turn(&mut vectors, ROUNDS);
    for vector in vectors.iter_mut().step_by(3) {
        *vector = Vec::new();
    }
    for vector in vectors.iter_mut().step_by(3) {
        vector.resize(500, usize::MAX);
    }
    expect(
        vectors.iter().enumerate().all(|(index, vector)| {
            if index % 3 == 0 {
                vector.iter().all(|&number| number == usize::MAX)
            } else {
                has_grown_for(vector, index, ROUNDS)
            }
        }),
        "nothing else writes to a vector",
    )
}

fn freed_memory_is_used_again() -> Result<(), Failure> {
    drop(Vec::<u8>::with_capacity(PAGE_SIZE));
    let end = sys_sbrk(0);
    for _ in 0..1000 {
        drop(Vec::<u8>::with_capacity(PAGE_SIZE));
    }
    expect(sys_sbrk(0) == end, "the program does not grow")
}

fn large_alignments_are_respected() -> Result<(), Failure> {
    let _small = Box::new(1_u8);
    let mut pages = Vec::new();
    for fill in 0..4 {
        pages.push(Box::new(Page([fill; PAGE_SIZE])));
    }
    for (page, fill) in pages.iter().zip(0..) {
        expect(
            ptr::from_ref(&**page).addr().is_multiple_of(PAGE_SIZE),
            "a page starts at a multiple of its size",
        )?;
        expect(
            page.0.iter().all(|&byte| byte == fill),
            "nothing else writes to a page",
        )?;
    }
    Ok(())
}

fn program_can_move_the_break_itself() -> Result<(), Failure> {
    let mut vectors = [const { Vec::new() }; 4];
    grow_in_turn(&mut vectors, 10);

    let own_page = sys_sbrk(PAGE_SIZE as isize);
    expect(!own_page.is_null(), "the program grows")?;
    // SAFETY: the program just grew by this page, and nothing else uses it.
    let own_page = unsafe { &mut *own_page.cast::<[u8; PAGE_SIZE]>() };
    own_page.fill(1);

    let large = vec![2_u8; 16 * PAGE_SIZE];
    expect(
        own_page.iter().all(|&byte| byte == 1),
        "the heap leaves the program's own page alone",
    )?;
    expect(
        large.iter().all(|&byte| byte == 2),
        "new memory is usable to its end",
    )?;
    expect(
        vectors
            .iter()
            .enumerate()
            .all(|(index, vector)| has_grown_for(vector, index, 10)),
        "older memory keeps its contents",
    )
}

fn program_goes_on_after_running_out_of_memory() -> Result<(), Failure> {
    let mut bytes = vec![3_u8; 100];
    expect(
        bytes.try_reserve(TOO_MUCH).is_err(),
        "there is not enough memory",
    )?;
    bytes.resize(PAGE_SIZE, 3);
    expect(
        bytes.iter().all(|&byte| byte == 3),
        "the vector still grows and keeps its contents",
    )
}
