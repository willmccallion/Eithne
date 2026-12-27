//! Uses heaps in memory of the host, and checks all their chunks after each
//! step.

use core::alloc::Layout;
use core::ptr::NonNull;
use std::alloc::alloc;
use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use super::chunk::Unknown;
use super::{ALIGNMENT, Chunk, Heap, MIN_GROWTH, PAGE_SIZE, Used, first_start_in};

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
        .map(|region| check_region(*region))
        .sum::<usize>();
    assert_eq!(heap.bins.check(), free_count);
    assert!(heap.top.is_none_or(Chunk::is_previous_used));
}

/// Checks the chunks of a region and returns how many of them are free.
fn check_region(region: Region) -> usize {
    let end = region.start.addr().get() + region.size;
    let mut free_count = 0;
    let mut free_before = None;
    // SAFETY: a region has at least a page.
    let first = unsafe { first_start_in(region.start) };
    // SAFETY: the heap has made this place a chunk.
    let mut chunk = unsafe { Chunk::<Unknown>::at(first) };
    while chunk.end() + ALIGNMENT <= end {
        let free = chunk.free();
        assert!(chunk.size() >= ALIGNMENT);
        assert_eq!(chunk.is_previous_used(), free_before.is_none());
        assert!(free.is_none() || free_before.is_none(), "free chunks merge");
        free_count += usize::from(free.is_some());
        // SAFETY: there is room for another chunk, so this is not the last.
        chunk = unsafe { chunk.next() };
        if free.is_some() {
            // SAFETY: the chunk after a free one is in use.
            let used = unsafe { Chunk::<Used>::at(chunk.start()) };
            assert_eq!(used.free_before(), free);
        }
        free_before = free;
    }
    assert!(chunk.end() <= end);
    assert_eq!(chunk.free(), None, "the last chunk counts as in use");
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
            let place = unsafe { self.start.add(index) };
            // SAFETY: the block has been filled.
            assert_eq!(unsafe { place.read() }, self.fill);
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

/// A program that chooses at random what it does with its blocks.
struct RandomProgram<G> {
    heap: Heap<G>,
    blocks: Vec<Block>,
    random: u64,
}

impl<G: FnMut(usize) -> Option<NonNull<u8>>> RandomProgram<G> {
    fn allocate(&mut self, fill: u8) {
        let size = random_size(&mut self.random);
        let alignment = random_alignment(&mut self.random);
        let layout = Layout::from_size_align(size, alignment).unwrap();
        let start = self.heap.allocate(layout).unwrap();
        self.blocks.push(Block::new(start, layout, fill));
    }

    fn free(&mut self) {
        let block = self.take_block();
        // SAFETY: the block is not used again.
        unsafe { self.heap.free(block.start) };
    }

    fn resize(&mut self, fill: u8) {
        let old = self.take_block();
        let size = random_size(&mut self.random);
        // SAFETY: the old block is replaced by the one that this returns.
        let start = unsafe { self.heap.reallocate(old.start, old.layout, size) }.unwrap();
        let moved = Block { start, ..old };
        moved.check(size.min(old.layout.size()));
        let layout = Layout::from_size_align(size, old.layout.align()).unwrap();
        self.blocks.push(Block::new(start, layout, fill));
    }

    /// Takes one of the blocks, which nothing else may have written to.
    fn take_block(&mut self) -> Block {
        let index = next_random(&mut self.random) % self.blocks.len();
        let block = self.blocks.swap_remove(index);
        block.check(block.layout.size());
        block
    }
}

/// Allocates, resizes and frees at random, and then frees everything.
fn use_at_random(gap: usize) {
    const STEPS: usize = 20_000;
    const MAX_BLOCKS: usize = 60;
    let (heap, regions) = heap_with(MEMORY_SIZE, gap);
    let mut program = RandomProgram {
        heap,
        blocks: Vec::new(),
        random: 0x9E37_79B9_7F4A_7C15,
    };

    for step in 0..STEPS {
        let fill = step as u8;
        match next_random(&mut program.random) % 5 {
            _ if program.blocks.is_empty() => program.allocate(fill),
            0 | 1 if program.blocks.len() < MAX_BLOCKS => program.allocate(fill),
            2 => program.resize(fill),
            _ => program.free(),
        }
        check(&program.heap, &regions);
    }

    while !program.blocks.is_empty() {
        program.free();
    }
    check(&program.heap, &regions);
    // One chunk is left in each region: the top or, in older ones, a free one.
    assert_eq!(program.heap.bins.check(), regions.borrow().len() - 1);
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
