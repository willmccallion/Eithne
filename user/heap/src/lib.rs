//! The heap of eithne's user programs, after Doug Lea's malloc.
//!
//! Memory is divided into chunks that know their size and whether the one
//! before them is free, so a freed chunk merges with its neighbours at once.
//! Free chunks wait in bins by size, except the last one: that is the top,
//! which is used only when nothing else fits, and grows at the end.

#![no_std]

#[cfg(test)]
extern crate std;

mod bins;
mod chunk;
#[cfg(test)]
mod tests;

use core::alloc::Layout;
use core::ptr::NonNull;

use bins::Bins;
use chunk::{ALIGNMENT, Chunk, Free, MIN_CHUNK_SIZE, Used, chunk_size_for, first_start_in};

/// What the size of every region that the heap asks for is a multiple of.
pub const PAGE_SIZE: usize = 4096;

/// The least memory to ask for at once. Small, because every program has a heap
/// of its own and each fork copies it.
const MIN_GROWTH: usize = 4 * PAGE_SIZE;

/// Hands out memory from regions that `G` gets for it.
///
/// `G` is called with a size, a multiple of [`PAGE_SIZE`], and returns the
/// start of a new region, or `None` if there is no more memory.
#[derive(Debug)]
pub struct Heap<G> {
    grow: G,
    bins: Bins,
    /// The chunk at the end of the newest region. It counts as in use, because
    /// it is in no bin, and so does the one before it. It is never empty.
    top: Option<Chunk<Used>>,
    /// The address after the newest region.
    end: usize,
}

impl<G: FnMut(usize) -> Option<NonNull<u8>>> Heap<G> {
    /// A heap without any memory yet.
    ///
    /// # Safety
    ///
    /// The regions that `grow` returns must be as large as it was asked for,
    /// and nothing else may use them while the heap exists.
    pub const unsafe fn new(grow: G) -> Self {
        Self {
            grow,
            bins: Bins::new(),
            top: None,
            end: 0,
        }
    }

    /// Returns new memory for `layout`, or `None` if there is not enough.
    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let size = chunk_size_for(layout.size())?;
        let chunk = if layout.align() <= ALIGNMENT {
            self.take(size)?
        } else {
            self.take_aligned(size, layout.align())?
        };
        // SAFETY: the chunk was just taken for this size.
        unsafe { self.shrink(chunk, size) };
        Some(chunk.payload())
    }

    /// Takes back memory.
    ///
    /// # Safety
    ///
    /// `payload` must have come from this heap and not have been freed since.
    pub unsafe fn free(&mut self, payload: NonNull<u8>) {
        // SAFETY: the heap gives out only payloads of chunks in use.
        let chunk = unsafe { Chunk::from_payload(payload) };
        // SAFETY: the caller gives the chunk back.
        unsafe { self.release(chunk) };
    }

    /// Changes the size of memory that was allocated for `layout`, which may
    /// move it. If this returns `None`, the memory stays as it was.
    ///
    /// # Safety
    ///
    /// `payload` must have come from this heap for this layout, and not have
    /// been freed since.
    pub unsafe fn reallocate(
        &mut self,
        payload: NonNull<u8>,
        layout: Layout,
        new_size: usize,
    ) -> Option<NonNull<u8>> {
        let size = chunk_size_for(new_size)?;
        // SAFETY: the heap gives out only payloads of chunks in use.
        let chunk = unsafe { Chunk::from_payload(payload) };
        if size <= chunk.size() {
            // SAFETY: the chunk is large enough, as was just checked.
            unsafe { self.shrink(chunk, size) };
            return Some(payload);
        }

        let new_layout = Layout::from_size_align(new_size, layout.align()).ok()?;
        let new_payload = self.allocate(new_layout)?;
        // SAFETY: both are in use, and the new one is larger than the layout.
        unsafe { payload.copy_to_nonoverlapping(new_payload, layout.size()) };
        // SAFETY: the caller only uses the new memory from here on.
        unsafe { self.release(chunk) };
        Some(new_payload)
    }

    /// Returns a chunk with at least `size` bytes.
    fn take(&mut self, size: usize) -> Option<Chunk<Used>> {
        let Some(chunk) = self.bins.take(size) else {
            return self.take_from_top(size);
        };
        // SAFETY: the chunk is no longer in a bin.
        Some(unsafe { chunk.into_used() })
    }

    /// Returns a chunk with at least `size` bytes, whose payload is a multiple
    /// of `alignment`.
    fn take_aligned(&mut self, size: usize, alignment: usize) -> Option<Chunk<Used>> {
        let chunk = self.take(size.checked_add(alignment)?.checked_add(ALIGNMENT)?)?;
        let mut gap = chunk.payload().align_offset(alignment);
        if gap == 0 {
            return Some(chunk);
        }
        if gap < MIN_CHUNK_SIZE {
            gap += alignment;
        }
        // SAFETY: the chunk has room for the gap and `size` more bytes, and both
        // payloads are aligned.
        let aligned = unsafe { chunk.split(gap) };
        // SAFETY: nobody has been given the gap.
        unsafe { self.release(chunk) };
        Some(aligned)
    }

    /// Splits off the start of the top, which grows if it has to.
    fn take_from_top(&mut self, size: usize) -> Option<Chunk<Used>> {
        let needed = size.checked_add(ALIGNMENT)?;
        let chunk = match self.top.filter(|top| top.size() >= needed) {
            Some(top) => top,
            None => self.grow_top(needed)?,
        };
        // SAFETY: at least `ALIGNMENT` bytes are left for the new top.
        self.top = Some(unsafe { chunk.split(size) });
        Some(chunk)
    }

    /// Gets a new region and returns a top with at least `needed` bytes.
    fn grow_top(&mut self, needed: usize) -> Option<Chunk<Used>> {
        let growth = needed
            .checked_add(ALIGNMENT)?
            .max(MIN_GROWTH)
            .checked_next_multiple_of(PAGE_SIZE)?;
        let region = (self.grow)(growth)?;
        let is_continued = region.addr().get() == self.end;
        self.end = region.addr().get() + growth;

        let start = if let Some(top) = self.top.filter(|_| is_continued) {
            top.start()
        } else {
            self.retire_top();
            // SAFETY: a region has at least a page.
            unsafe { first_start_in(region) }
        };
        let room = self.end - start.addr().get();
        // SAFETY: the heap owns the memory up to the new end, and the old top is
        // gone.
        let top = unsafe { Chunk::<Used>::new(start, room - room % ALIGNMENT) };
        self.top = Some(top);
        Some(top)
    }

    /// Makes the top an ordinary free chunk, because the next region does not
    /// continue its own. A small chunk in use stays behind it, so that nothing
    /// looks for a chunk outside the region.
    fn retire_top(&mut self) {
        let is_large_enough = |top: &Chunk<Used>| top.size() >= MIN_CHUNK_SIZE + ALIGNMENT;
        let Some(top) = self.top.take().filter(is_large_enough) else {
            return;
        };
        // SAFETY: both parts have at least `ALIGNMENT` bytes.
        let _ = unsafe { top.split(top.size() - ALIGNMENT) };
        // SAFETY: nobody has been given the top, and a chunk follows it now.
        unsafe { self.release(top) };
    }

    /// Splits off what a chunk has beyond `size` bytes, if that is enough for
    /// another chunk.
    ///
    /// # Safety
    /// The chunk must have at least `size` bytes, a multiple of `ALIGNMENT`, and
    /// nothing may use those beyond.
    unsafe fn shrink(&mut self, chunk: Chunk<Used>, size: usize) {
        if chunk.size() - size < MIN_CHUNK_SIZE {
            return;
        }
        // SAFETY: the rest is large enough for a chunk, as was just checked.
        let rest = unsafe { chunk.split(size) };
        // SAFETY: the caller guarantees that nothing uses the rest.
        unsafe { self.release(rest) };
    }

    /// Frees a chunk and merges it with the free ones around it.
    ///
    /// # Safety
    /// Nothing may use the chunk any more, and it must not be the last one of
    /// its region.
    unsafe fn release(&mut self, chunk: Chunk<Used>) {
        let mut start = chunk.start();
        let mut size = chunk.size();
        if let Some(before) = chunk.free_before() {
            self.bins.remove(before);
            start = before.start();
            size += before.size();
        }
        if let Some(top) = self
            .top
            .filter(|top| top.start().addr().get() == chunk.end())
        {
            // SAFETY: the chunk, and what is around it, becomes the new top.
            self.top = Some(unsafe { Chunk::<Used>::new(start, size + top.size()) });
            return;
        }
        // SAFETY: the caller guarantees that another chunk follows.
        if let Some(after) = unsafe { chunk.next() }.free() {
            self.bins.remove(after);
            size += after.size();
        }
        // SAFETY: nothing uses the merged chunks, which are in no bin.
        self.bins.insert(unsafe { Chunk::<Free>::new(start, size) });
    }
}
