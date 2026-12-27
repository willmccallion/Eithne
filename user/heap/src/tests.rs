//! Uses heaps in memory of the host, and checks all their chunks after each
//! step.

use core::alloc::Layout;
use core::ptr::NonNull;
use std::alloc::alloc;
use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use super::{ALIGNMENT, Chunk, Heap, MIN_GROWTH, PAGE_SIZE};

const MEMORY_SIZE: usize = 16 * 1024 * 1024;

/// A run of regions that follow each other.
#[derive(Clone, Copy)]
struct Region {
    start: NonNull<u8>,
    size: usize,
}

/// The memory that a heap has been given so far.
type Regions = Rc<RefCell<Vec<Region>>>;

/// A heap that can get up to `memory_size` bytes, with `gap` bytes that are not
/// its own after each region.
fn heap_with(
    memory_size: usize,
    gap: usize,
) -> (Heap<impl FnMut(usize) -> Option<NonNull<u8>>>, Regions) {
    let layout = Layout::from_size_align(memory_size, PAGE_SIZE).unwrap();
    // SAFETY: the size is not zero.
    let memory = NonNull::new(unsafe { alloc(layout) }).unwrap();
    let regions = Regions::default();
    let given = Rc::clone(&regions);
    let mut used = 0;
    let grow = move |size| {
        if size > memory_size - used {
            return None;
        }
        // SAFETY: that many bytes are left.
        let start = unsafe { memory.add(used) };
        used = memory_size.min(used + size + gap);
        add_region(&mut given.borrow_mut(), Region { start, size });
        Some(start)
    };
    // SAFETY: the memory is leaked, and no part of it is given out twice.
    (unsafe { Heap::new(grow) }, regions)
}

fn add_region(regions: &mut Vec<Region>, new: Region) {
    match regions.last_mut() {
        // SAFETY: a region ends within the memory or right after it.
        Some(last) if unsafe { last.start.add(last.size) } == new.start => last.size += new.size,
        _ => regions.push(new),
    }
}

/// Checks that the chunks fill every region without gaps, know their
/// neighbours, and are in a bin exactly if they are free.
fn check<G>(heap: &Heap<G>, regions: &Regions) {
    let free_count = regions
        .borrow()
        .iter()
        .map(|region| check_region(heap, *region))
        .sum::<usize>();
    assert_eq!(heap.bins.check(), free_count);
}

/// Checks the chunks of a region and returns how many of them are free.
fn check_region<G>(heap: &Heap<G>, region: Region) -> usize {
    let end = region.start.addr().get() + region.size;
    let mut free_count = 0;
    let mut is_previous_used = true;
    // SAFETY: each chunk leads to the next, up to the end of the region.
    unsafe {
        let mut chunk = Chunk::first_in(region.start);
        while chunk.address() + ALIGNMENT <= end {
            assert!(chunk.size() >= ALIGNMENT);
            assert_eq!(chunk.is_previous_used(), is_previous_used);
            assert!(chunk.is_used() || is_previous_used, "free chunks merge");
            if !chunk.is_used() && heap.top != Some(chunk) {
                assert_eq!(chunk.next().previous(), chunk);
                free_count += 1;
            }
            is_previous_used = chunk.is_used();
            chunk = chunk.next();
        }
        assert!(chunk.address() <= end);
    }
    free_count
}

/// Memory from a heap, filled with a byte of its own.
struct Block {
    start: NonNull<u8>,
    layout: Layout,
    fill: u8,
}

impl Block {
    fn new(start: NonNull<u8>, layout: Layout, fill: u8) -> Self {
        assert!(start.addr().get().is_multiple_of(layout.align()));
        // SAFETY: the heap gave out this memory for the layout.
        unsafe { start.write_bytes(fill, layout.size()) };
        Self {
            start,
            layout,
            fill,
        }
    }

    /// Checks that nothing else has written to the first `size` bytes.
    fn check(&self, size: usize) {
        for index in 0..size {
            // SAFETY: the block has at least `size` bytes.
            assert_eq!(unsafe { self.start.add(index).read() }, self.fill);
        }
    }
}

/// The next number of a fixed pseudo-random sequence (xorshift64).
const fn next_random(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state as usize
}

/// Mostly small sizes, and now and then a large one.
fn random_size(random: &mut u64) -> usize {
    let limit = [64, 64, 600, 5_000, 200_000][next_random(random) % 5];
    1 + next_random(random) % limit
}

/// Mostly what ordinary types need, and now and then up to a page.
fn random_alignment(random: &mut u64) -> usize {
    let limit = [5, 5, 5, 13][next_random(random) % 4];
    1 << (next_random(random) % limit)
}

/// Allocates, resizes and frees at random, and then frees everything.
fn use_at_random(gap: usize) {
    const STEPS: usize = 20_000;
    const MAX_HELD: usize = 60;
    let (mut heap, regions) = heap_with(MEMORY_SIZE, gap);
    let mut held: Vec<Block> = Vec::new();
    let mut random = 0x9E37_79B9_7F4A_7C15;

    for step in 0..STEPS {
        let fill = step as u8;
        let size = random_size(&mut random);
        let choice = next_random(&mut random) % 5;
        if held.is_empty() || (choice < 2 && held.len() < MAX_HELD) {
            let layout = Layout::from_size_align(size, random_alignment(&mut random)).unwrap();
            let start = heap.allocate(layout).unwrap();
            held.push(Block::new(start, layout, fill));
        } else {
            let mut block = held.swap_remove(next_random(&mut random) % held.len());
            block.check(block.layout.size());
            if choice < 4 {
                // SAFETY: the block is not used again.
                unsafe { heap.free(block.start) };
            } else {
                // SAFETY: the block is replaced by the one that this returns.
                let start = unsafe { heap.reallocate(block.start, block.layout, size) };
                block.start = start.unwrap();
                block.check(size.min(block.layout.size()));
                let layout = Layout::from_size_align(size, block.layout.align()).unwrap();
                held.push(Block::new(block.start, layout, fill));
            }
        }
        check(&heap, &regions);
    }

    for block in held {
        block.check(block.layout.size());
        // SAFETY: the block is not used again.
        unsafe { heap.free(block.start) };
    }
    check(&heap, &regions);
    // One chunk is left in each region: the top or, in older ones, a free one.
    assert_eq!(heap.bins.check(), regions.borrow().len() - 1);
}

#[test]
fn random_use_keeps_the_heap_intact() {
    use_at_random(0);
}

#[test]
fn random_use_keeps_a_heap_with_gaps_intact() {
    use_at_random(PAGE_SIZE);
}

#[test]
fn freed_memory_is_used_again() {
    let (mut heap, regions) = heap_with(MEMORY_SIZE, 0);
    let layout = Layout::new::<[u64; 100]>();
    for _ in 0..1000 {
        let start = heap.allocate(layout).unwrap();
        // SAFETY: the memory is not used again.
        unsafe { heap.free(start) };
    }
    assert_eq!(regions.borrow()[0].size, MIN_GROWTH);
}

#[test]
fn shrinking_frees_the_rest() {
    let (mut heap, regions) = heap_with(MEMORY_SIZE, 0);
    let layout = Layout::new::<[u8; 1000]>();
    let block = heap.allocate(layout).unwrap();
    let _keeps_the_block_from_the_top = heap.allocate(layout).unwrap();
    // SAFETY: the block has this layout.
    let shrunk = unsafe { heap.reallocate(block, layout, 100) };
    assert_eq!(shrunk, Some(block));
    check(&heap, &regions);
    let in_the_rest = heap.allocate(Layout::new::<[u8; 800]>()).unwrap();
    assert!(in_the_rest.addr().get() < block.addr().get() + 1000);
}

#[test]
fn a_heap_goes_on_after_it_runs_out_of_memory() {
    let (mut heap, regions) = heap_with(256 * 1024, 0);
    let layout = Layout::new::<[u8; 10_000]>();
    let mut held = Vec::new();
    while let Some(start) = heap.allocate(layout) {
        held.push(Block::new(start, layout, held.len() as u8));
    }
    assert!(held.len() >= 20);
    check(&heap, &regions);

    let block = held.swap_remove(3);
    // SAFETY: the block has this layout.
    let moved = unsafe { heap.reallocate(block.start, layout, 20_000) };
    assert_eq!(moved, None);
    block.check(layout.size());
    // SAFETY: the block is not used again.
    unsafe { heap.free(block.start) };
    assert_eq!(heap.allocate(layout), Some(block.start));
}

#[test]
fn impossible_sizes_are_refused() {
    let (mut heap, _) = heap_with(MEMORY_SIZE, 0);
    for alignment in [1, PAGE_SIZE] {
        let largest = isize::MAX as usize - (alignment - 1);
        let layout = Layout::from_size_align(largest, alignment).unwrap();
        assert_eq!(heap.allocate(layout), None);
    }
}
