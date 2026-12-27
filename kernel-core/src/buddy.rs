//! Buddy allocator for physical frames.
//!
//! Memory is handed out in blocks of 2^order pages, each aligned to its own
//! size. Splitting a block gives two buddies, which merge again once both are
//! free. Free blocks are linked through their own first bytes.

use core::ptr::NonNull;
use core::{ptr, slice};

use crate::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, VirtAddr};

/// Number of block sizes: 4 KiB up to 4 MiB.
const ORDER_COUNT: usize = 11;

/// Block sizes that have a buddy to merge with, which the largest does not.
const MERGING_ORDER_COUNT: usize = ORDER_COUNT - 1;

/// The size of a block, as a power of two of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Order(usize);

impl Order {
    /// A single page.
    pub const PAGE: Self = Self(0);

    const LARGEST: Self = Self(ORDER_COUNT - 1);

    /// The smallest block that holds `pages`, if there is one that large.
    #[must_use]
    pub const fn containing(pages: usize) -> Option<Self> {
        if pages > Self::LARGEST.page_count() {
            return None;
        }
        Some(Self(pages.next_power_of_two().trailing_zeros() as usize))
    }

    /// Pages in a block of this order.
    #[must_use]
    pub const fn page_count(self) -> usize {
        1 << self.0
    }

    const fn size_bytes(self) -> u64 {
        (self.page_count() * PAGE_SIZE) as u64
    }

    const fn smaller(self) -> Option<Self> {
        match self.0.checked_sub(1) {
            Some(order) => Some(Self(order)),
            None => None,
        }
    }

    const fn larger(self) -> Option<Self> {
        if self.0 < Self::LARGEST.0 {
            Some(Self(self.0 + 1))
        } else {
            None
        }
    }
}

/// List node at the start of every free block.
struct FreeBlock {
    next: Option<NonNull<Self>>,
    prev: Option<NonNull<Self>>,
}

/// The free blocks of one order.
#[derive(Debug, Clone, Copy)]
struct FreeList {
    head: Option<NonNull<FreeBlock>>,
}

impl FreeList {
    const EMPTY: Self = Self { head: None };

    /// # Safety
    /// The block must be writable, unused and in no list.
    const unsafe fn push(&mut self, block: NonNull<FreeBlock>) {
        let node = FreeBlock {
            next: self.head,
            prev: None,
        };
        // SAFETY: the caller hands over a writable, page-aligned block.
        unsafe { block.write(node) };
        if let Some(mut next) = self.head {
            // SAFETY: blocks in the list hold a valid node nothing else borrows.
            unsafe { next.as_mut() }.prev = Some(block);
        }
        self.head = Some(block);
    }

    fn pop(&mut self) -> Option<NonNull<FreeBlock>> {
        let block = self.head?;
        // SAFETY: the head is in this list.
        unsafe { self.remove(block) };
        Some(block)
    }

    /// # Safety
    /// The block must be in this list.
    const unsafe fn remove(&mut self, block: NonNull<FreeBlock>) {
        // SAFETY: blocks in the list hold a valid node.
        let FreeBlock { next, prev } = unsafe { block.read() };
        match prev {
            // SAFETY: neighbours are in the list, and nothing else borrows them.
            Some(mut prev) => unsafe { prev.as_mut() }.next = next,
            None => self.head = next,
        }
        if let Some(mut next) = next {
            // SAFETY: as above.
            unsafe { next.as_mut() }.prev = prev;
        }
    }
}

/// Where the bits of each order's buddy pairs lie in the bitmap.
#[derive(Debug, Clone, Copy)]
struct BitmapLayout {
    /// Page frame number that pair indexes count from.
    base_frame: u64,
    first_bit: [usize; MERGING_ORDER_COUNT],
    size_bytes: usize,
}

impl BitmapLayout {
    /// Lays out a bitmap for the frames in `covered`.
    fn new(covered: &MemoryRegion) -> Self {
        // Pairs are found by address, so counting starts at a multiple of the
        // largest block.
        let base = covered.start.as_u64() & !(Order::LARGEST.size_bytes() - 1);
        let frame_count = ((covered.end().as_u64() - base) / PAGE_SIZE as u64) as usize;

        let mut bit_count = 0;
        let mut first_bit = [0; MERGING_ORDER_COUNT];
        for (order, first) in first_bit.iter_mut().enumerate() {
            *first = bit_count;
            bit_count += frame_count.div_ceil(Order(order).page_count() * 2);
        }

        Self {
            base_frame: base / PAGE_SIZE as u64,
            first_bit,
            size_bytes: bit_count.div_ceil(8),
        }
    }

    const fn page_count(&self) -> u64 {
        self.size_bytes.div_ceil(PAGE_SIZE) as u64
    }

    /// The bit of the pair that holds the block at `addr`. `None` for the
    /// largest blocks, which have no buddy.
    fn pair_bit(&self, addr: PhysAddr, order: Order) -> Option<usize> {
        let first_bit = self.first_bit.get(order.0)?;
        let frame = addr.as_u64() / PAGE_SIZE as u64 - self.base_frame;
        Some(first_bit + (frame as usize >> (order.0 + 1)))
    }
}

/// Hands out blocks of physical frames.
#[derive(Debug)]
pub struct BuddyAllocator {
    free_lists: [FreeList; ORDER_COUNT],
    /// One bit per pair of buddies, set while exactly one of them is free.
    pair_bits: &'static mut [u8],
    layout: BitmapLayout,
    /// Where physical address 0 is mapped.
    memory_start: VirtAddr,
    free_page_count: usize,
}

// SAFETY: the list pointers lead to memory that only the allocator uses.
unsafe impl Send for BuddyAllocator {}

impl BuddyAllocator {
    /// Takes over the memory in `regions`, using part of one for bookkeeping.
    /// More can be [added](Self::add) later, as long as it is in `covered`.
    /// Returns `None` if no region is large enough for the bookkeeping.
    ///
    /// # Safety
    /// The regions must be in `covered`, and not overlap or be used by anything
    /// else. Every address in `covered` must be mapped `memory_start` further
    /// on, which is not 0, for as long as the allocator or its blocks are in
    /// use.
    #[must_use]
    pub unsafe fn new(
        covered: &MemoryRegion,
        memory_start: VirtAddr,
        regions: impl Iterator<Item = MemoryRegion> + Clone,
    ) -> Option<Self> {
        let layout = BitmapLayout::new(covered);
        let bitmap_start = regions
            .clone()
            .find(|region| region.page_count >= layout.page_count())?
            .start;

        let bitmap = memory_start.offset(bitmap_start.as_u64()).as_mut_ptr();
        // SAFETY: the region is unused memory with room for the bitmap.
        unsafe { ptr::write_bytes(bitmap, 0, layout.size_bytes) };
        // SAFETY: the bytes were just written, and no block will cover them.
        let pair_bits = unsafe { slice::from_raw_parts_mut(bitmap, layout.size_bytes) };

        let mut allocator = Self {
            free_lists: [FreeList::EMPTY; ORDER_COUNT],
            pair_bits,
            layout,
            memory_start,
            free_page_count: 0,
        };
        for region in regions {
            let has_bitmap = region.start == bitmap_start;
            let used_pages = if has_bitmap { layout.page_count() } else { 0 };
            // SAFETY: the caller hands over the region, past the bitmap.
            unsafe { allocator.add(region.without_first(used_pages)) };
        }
        Some(allocator)
    }

    /// Takes over the memory in `region`, in blocks as large as their alignment
    /// allows.
    ///
    /// # Safety
    /// The region must be in the memory that the allocator covers. Nothing else
    /// may use it, and the allocator must not have it already.
    pub unsafe fn add(&mut self, region: MemoryRegion) {
        let mut block = region.start;
        while block < region.end() {
            let mut order = Order::PAGE;
            while let Some(larger) = order.larger()
                && block.is_aligned(larger.size_bytes())
                && block.offset(larger.size_bytes()) <= region.end()
            {
                order = larger;
            }
            // SAFETY: the caller hands over the whole region.
            unsafe { self.free(block, order) };
            block = block.offset(order.size_bytes());
        }
    }

    /// Takes a block of `order`, or returns `None` if there is none left.
    #[must_use]
    pub fn allocate(&mut self, order: Order) -> Option<PhysAddr> {
        let (addr, mut block_order) = self.take_smallest_block(order)?;
        while block_order > order
            && let Some(half) = block_order.smaller()
        {
            // SAFETY: the upper half of a block just taken is unused.
            unsafe { self.add_free_block(addr.offset(half.size_bytes()), half) };
            block_order = half;
        }
        self.free_page_count -= order.page_count();
        Some(addr)
    }

    /// Gives back the block at `addr`, merging it with its free buddies.
    ///
    /// # Safety
    /// The block must have come from [`allocate`](Self::allocate) with the same
    /// order, and nothing may use it any more.
    pub unsafe fn free(&mut self, addr: PhysAddr, order: Order) {
        self.free_page_count += order.page_count();

        let mut block = addr;
        let mut block_order = order;
        while self.toggle_pair_bit(block, block_order)
            && let Some(merged_order) = block_order.larger()
        {
            let buddy = PhysAddr::new(block.as_u64() ^ block_order.size_bytes());
            let free_buddy = self.block_at(buddy);
            // SAFETY: the bit was set and `block` was not free, so `buddy` is.
            unsafe { self.free_lists[block_order.0].remove(free_buddy) };
            block = block.min(buddy);
            block_order = merged_order;
        }
        let free_block = self.block_at(block);
        // SAFETY: the caller hands over the block, and its merged buddies have
        // left their lists.
        unsafe { self.free_lists[block_order.0].push(free_block) };
    }

    /// Number of pages that are not handed out.
    #[must_use]
    pub const fn free_page_count(&self) -> usize {
        self.free_page_count
    }

    /// Where the block at `addr` is mapped.
    const fn block_at(&self, addr: PhysAddr) -> NonNull<FreeBlock> {
        let block = self.memory_start.offset(addr.as_u64()).as_mut_ptr();
        // SAFETY: memory is mapped behind an address that is not 0.
        unsafe { NonNull::new_unchecked(block) }
    }

    /// The physical address of a mapped block.
    fn address_of(&self, block: NonNull<FreeBlock>) -> PhysAddr {
        PhysAddr::new(block.addr().get() as u64 - self.memory_start.as_u64())
    }

    /// Takes a free block of the smallest order that is at least `order`.
    fn take_smallest_block(&mut self, order: Order) -> Option<(PhysAddr, Order)> {
        let mut candidate = order;
        loop {
            if let Some(block) = self.free_lists[candidate.0].pop() {
                let addr = self.address_of(block);
                let _ = self.toggle_pair_bit(addr, candidate);
                return Some((addr, candidate));
            }
            candidate = candidate.larger()?;
        }
    }

    /// Lists a block as free without looking at its buddy.
    ///
    /// # Safety
    /// The block must be unused, and its buddy must not be free.
    unsafe fn add_free_block(&mut self, addr: PhysAddr, order: Order) {
        let _ = self.toggle_pair_bit(addr, order);
        let block = self.block_at(addr);
        // SAFETY: the caller hands over the block.
        unsafe { self.free_lists[order.0].push(block) };
    }

    /// Records that a block became free or used. For one that became free,
    /// returns whether its buddy is free too.
    fn toggle_pair_bit(&mut self, addr: PhysAddr, order: Order) -> bool {
        let Some(bit) = self.layout.pair_bit(addr, order) else {
            return false;
        };
        let byte = &mut self.pair_bits[bit / 8];
        let mask = 1 << (bit % 8);
        *byte ^= mask;
        *byte & mask == 0
    }
}

#[cfg(test)]
mod tests {
    use std::alloc::{Layout, alloc};
    use std::iter::{self, once};
    use std::vec::Vec;

    use super::*;

    const LARGEST_PAGES: usize = Order::LARGEST.page_count();

    /// How far the host's addresses are from the physical ones in these tests.
    const MEMORY_START: VirtAddr = VirtAddr::new(3 * Order::LARGEST.size_bytes());

    /// Leaks page-aligned memory whose first page is a multiple of the largest
    /// block.
    fn leak_region(page_count: usize) -> MemoryRegion {
        let align = Order::LARGEST.size_bytes() as usize;
        let layout = Layout::from_size_align(page_count * PAGE_SIZE, align).unwrap();
        // SAFETY: the size is not zero.
        let memory = unsafe { alloc(layout) };
        assert!(!memory.is_null());
        MemoryRegion {
            start: PhysAddr::new(memory as u64 - MEMORY_START.as_u64()),
            page_count: page_count as u64,
        }
    }

    /// An allocator for `covered`, of which it has `regions`.
    fn allocator_with(covered: &MemoryRegion, regions: &[MemoryRegion]) -> BuddyAllocator {
        // SAFETY: the regions are leaked, so nothing else ever uses them.
        unsafe { BuddyAllocator::new(covered, MEMORY_START, regions.iter().copied()) }.unwrap()
    }

    fn allocator(region: &MemoryRegion) -> BuddyAllocator {
        allocator_with(region, slice::from_ref(region))
    }

    fn free(allocator: &mut BuddyAllocator, addr: PhysAddr, order: Order) {
        // SAFETY: the tests free only blocks they hold, and once each.
        unsafe { allocator.free(addr, order) };
    }

    fn take_all_pages(allocator: &mut BuddyAllocator) -> Vec<PhysAddr> {
        iter::from_fn(|| allocator.allocate(Order::PAGE)).collect()
    }

    /// The next number of a fixed pseudo-random sequence (xorshift64).
    const fn next_random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state as usize
    }

    #[test]
    fn order_is_the_smallest_that_fits() {
        assert_eq!(Order::containing(1), Some(Order(0)));
        assert_eq!(Order::containing(2), Some(Order(1)));
        assert_eq!(Order::containing(3), Some(Order(2)));
        assert_eq!(Order::containing(LARGEST_PAGES), Some(Order::LARGEST));
        assert_eq!(Order::containing(LARGEST_PAGES + 1), None);
    }

    #[test]
    fn reusing_a_page_leaves_its_used_buddy_alone() {
        let region = leak_region(LARGEST_PAGES);
        let mut allocator = allocator(&region);
        let pages = take_all_pages(&mut allocator);
        let page = region.start.offset(2 * PAGE_SIZE as u64);
        let buddy = region.start.offset(3 * PAGE_SIZE as u64);
        assert!(pages.contains(&page) && pages.contains(&buddy));

        free(&mut allocator, page, Order::PAGE);
        assert_eq!(allocator.allocate(Order::PAGE), Some(page));
        free(&mut allocator, page, Order::PAGE);

        assert_eq!(allocator.allocate(Order(1)), None);
        assert_eq!(allocator.allocate(Order::PAGE), Some(page));
    }

    #[test]
    fn freed_pages_merge_into_the_largest_block() {
        let mut allocator = allocator(&leak_region(2 * LARGEST_PAGES));
        let free_at_start = allocator.free_page_count();
        for page in take_all_pages(&mut allocator) {
            free(&mut allocator, page, Order::PAGE);
        }
        assert_eq!(allocator.free_page_count(), free_at_start);
        assert!(allocator.allocate(Order::LARGEST).is_some());
    }

    #[test]
    fn exhausted_memory_gives_none() {
        let mut allocator = allocator(&leak_region(8));
        assert_eq!(take_all_pages(&mut allocator).len(), 7);
        assert_eq!(allocator.free_page_count(), 0);
        assert_eq!(allocator.allocate(Order::PAGE), None);
    }

    #[test]
    fn regions_too_small_for_the_bookkeeping_give_none() {
        let covered = MemoryRegion {
            start: PhysAddr::new(0),
            page_count: 1 << 18,
        };
        let page = MemoryRegion {
            page_count: 1,
            ..covered
        };
        // SAFETY: tracking 1 GiB takes several pages, so this one is not touched.
        let allocator = unsafe { BuddyAllocator::new(&covered, MEMORY_START, once(page)) };
        assert!(allocator.is_none());
    }

    #[test]
    fn memory_added_later_merges_with_the_rest() {
        let whole = leak_region(2 * LARGEST_PAGES);
        let start = MemoryRegion {
            page_count: 3,
            ..whole
        };
        let mut allocator = allocator_with(&whole, &[start]);
        assert_eq!(allocator.allocate(Order::LARGEST), None);

        // SAFETY: the allocator has only the pages before these.
        unsafe { allocator.add(whole.without_first(start.page_count)) };
        assert_eq!(allocator.free_page_count(), 2 * LARGEST_PAGES - 1);
        assert_eq!(
            allocator.allocate(Order::LARGEST),
            Some(whole.without_first(LARGEST_PAGES as u64).start)
        );
        assert_eq!(take_all_pages(&mut allocator).len(), LARGEST_PAGES - 1);
    }

    #[test]
    fn a_region_of_odd_length_is_used_to_its_last_page() {
        let region = leak_region(LARGEST_PAGES + 3);
        let mut allocator = allocator(&region);
        let pages = take_all_pages(&mut allocator);
        assert_eq!(pages.len(), LARGEST_PAGES + 2);
        let last_page = region
            .start
            .offset((LARGEST_PAGES + 2) as u64 * PAGE_SIZE as u64);
        assert!(pages.contains(&last_page));
        for page in pages {
            free(&mut allocator, page, Order::PAGE);
        }
        assert_eq!(allocator.free_page_count(), LARGEST_PAGES + 2);
    }

    #[test]
    fn blocks_never_cross_the_gap_between_regions() {
        let whole = leak_region(LARGEST_PAGES);
        let gap_page = 101;
        let before = MemoryRegion {
            page_count: gap_page,
            ..whole
        };
        let after = whole.without_first(gap_page + 1);
        let mut allocator = allocator_with(&whole, &[before, after]);
        for _ in 0..2 {
            let pages = take_all_pages(&mut allocator);
            assert!(!pages.contains(&before.end()));
            for page in pages {
                free(&mut allocator, page, Order::PAGE);
            }
        }
    }

    /// Marks the pages of a block as held or free, checking that they were not
    /// so already.
    fn mark_pages(is_held: &mut [bool], first_page: usize, order: Order, now_held: bool) {
        for page in &mut is_held[first_page..first_page + order.page_count()] {
            assert_ne!(*page, now_held);
            *page = now_held;
        }
    }

    #[test]
    fn random_use_never_hands_out_a_page_twice() {
        const STEPS: usize = 50_000;
        const MAX_HELD: usize = 200;
        const ORDERS_USED: usize = 6;
        let region = leak_region(2 * LARGEST_PAGES + 77);
        let page_index =
            |addr: PhysAddr| (addr.as_u64() - region.start.as_u64()) as usize / PAGE_SIZE;
        let mut allocator = allocator(&region);
        let free_at_start = allocator.free_page_count();
        let mut is_held = std::vec![false; region.page_count as usize];
        let mut held: Vec<(PhysAddr, Order)> = Vec::new();
        let mut random = 0x9E37_79B9_7F4A_7C15;

        for _ in 0..STEPS {
            let is_freeing = held.len() == MAX_HELD || next_random(&mut random).is_multiple_of(2);
            if is_freeing && !held.is_empty() {
                let (addr, order) = held.swap_remove(next_random(&mut random) % held.len());
                mark_pages(&mut is_held, page_index(addr), order, false);
                free(&mut allocator, addr, order);
                continue;
            }
            let order = Order(next_random(&mut random) % ORDERS_USED);
            if let Some(addr) = allocator.allocate(order) {
                assert!(addr.is_aligned(order.size_bytes()));
                mark_pages(&mut is_held, page_index(addr), order, true);
                held.push((addr, order));
            }
        }

        for (addr, order) in held {
            free(&mut allocator, addr, order);
        }
        assert_eq!(allocator.free_page_count(), free_at_start);
    }
}
