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
use core::ptr::{self, NonNull};

use bins::Bins;
use chunk::{ALIGNMENT, Chunk, MIN_CHUNK_SIZE, chunk_size_for};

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
    /// The free chunk at the end of the newest region. It is never empty, and
    /// the chunk before it is in use.
    top: Option<Chunk>,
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
        // SAFETY: the chunk was just taken, and has at least this size.
        unsafe {
            self.shrink(chunk, size);
            Some(chunk.payload())
        }
    }

    /// Takes back memory.
    ///
    /// # Safety
    ///
    /// `payload` must have come from this heap and not have been freed since.
    pub unsafe fn free(&mut self, payload: NonNull<u8>) {
        // SAFETY: the caller guarantees that this is the payload of a chunk in
        // use.
        unsafe { self.release(Chunk::from_payload(payload)) };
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
        // SAFETY: the caller guarantees that this is the payload of a chunk in
        // use, with as many bytes as the layout says.
        unsafe {
            let chunk = Chunk::from_payload(payload);
            if size <= chunk.size() {
                self.shrink(chunk, size);
                return Some(payload);
            }
            let new_layout = Layout::from_size_align(new_size, layout.align()).ok()?;
            let new_payload = self.allocate(new_layout)?;
            ptr::copy_nonoverlapping(payload.as_ptr(), new_payload.as_ptr(), layout.size());
            self.release(chunk);
            Some(new_payload)
        }
    }

    /// Returns a chunk in use with at least `size` bytes.
    fn take(&mut self, size: usize) -> Option<Chunk> {
        let Some(chunk) = self.bins.take(size) else {
            return self.take_from_top(size);
        };
        // SAFETY: chunks in bins are valid, and those around them are in use.
        unsafe {
            chunk.set_used(chunk.size(), true);
            chunk.mark_used_in_next();
        }
        Some(chunk)
    }

    /// Returns a chunk in use with at least `size` bytes, whose payload is a
    /// multiple of `alignment`.
    fn take_aligned(&mut self, size: usize, alignment: usize) -> Option<Chunk> {
        let chunk = self.take(size.checked_add(alignment)?.checked_add(ALIGNMENT)?)?;
        // SAFETY: the chunk has room for the gap in front and `size` bytes, and
        // the one before it is in use, like it is for every chunk just taken.
        unsafe {
            let mut gap = chunk.payload().align_offset(alignment);
            if gap == 0 {
                return Some(chunk);
            }
            if gap < MIN_CHUNK_SIZE {
                gap += alignment;
            }
            let aligned = chunk.offset(gap);
            aligned.set_used(chunk.size() - gap, true);
            chunk.set_used(gap, true);
            self.release(chunk);
            Some(aligned)
        }
    }

    /// Splits off the start of the top, which grows if it has to.
    fn take_from_top(&mut self, size: usize) -> Option<Chunk> {
        let needed = size.checked_add(ALIGNMENT)?;
        // SAFETY: the top is a valid chunk.
        let top = match self.top.filter(|top| unsafe { top.size() } >= needed) {
            Some(top) => top,
            None => self.grow_top(needed)?,
        };
        // SAFETY: the top has room for the chunk and a new top.
        unsafe {
            let new_top = top.offset(size);
            new_top.set_top(top.size() - size);
            self.top = Some(new_top);
            top.set_used(size, true);
        }
        Some(top)
    }

    /// Gets a new region and returns a top with at least `needed` bytes.
    fn grow_top(&mut self, needed: usize) -> Option<Chunk> {
        let growth = needed
            .checked_add(ALIGNMENT)?
            .max(MIN_GROWTH)
            .checked_next_multiple_of(PAGE_SIZE)?;
        let region = (self.grow)(growth)?;
        let is_continued = region.addr().get() == self.end;
        self.end = region.addr().get() + growth;

        // SAFETY: the memory from the top's start to the new end is the heap's.
        unsafe {
            let top = match self.top.take() {
                Some(top) if is_continued => top,
                old_top => {
                    if let Some(old_top) = old_top {
                        self.retire_top(old_top);
                    }
                    Chunk::first_in(region)
                }
            };
            let room = self.end - top.address();
            top.set_top(room - room % ALIGNMENT);
            self.top = Some(top);
            Some(top)
        }
    }

    /// Makes the end of a region that others do not continue an ordinary
    /// chunk. A small chunk in use stays behind it, so that nothing looks for a
    /// chunk outside the region.
    ///
    /// # Safety
    /// `top` must be the last chunk of a region, and no longer be `self.top`.
    unsafe fn retire_top(&mut self, top: Chunk) {
        // SAFETY: both chunks lie within the old top.
        unsafe {
            let size = top.size();
            if size < MIN_CHUNK_SIZE + ALIGNMENT {
                top.set_used(size, true);
                return;
            }
            let last = top.offset(size - ALIGNMENT);
            last.set_used(ALIGNMENT, true);
            top.set_used(size - ALIGNMENT, true);
            self.release(top);
        }
    }

    /// Splits off what a chunk has beyond `size` bytes, if that is enough for
    /// another chunk.
    ///
    /// # Safety
    /// The chunk must be in use and have at least `size` bytes.
    unsafe fn shrink(&mut self, chunk: Chunk, size: usize) {
        // SAFETY: both parts lie within the chunk.
        unsafe {
            let rest_size = chunk.size() - size;
            if rest_size < MIN_CHUNK_SIZE {
                return;
            }
            let rest = chunk.offset(size);
            rest.set_used(rest_size, true);
            chunk.set_used(size, chunk.is_previous_used());
            self.release(rest);
        }
    }

    /// Frees a chunk and merges it with the free ones around it.
    ///
    /// # Safety
    /// The chunk must be in use, and nothing may use its payload any more.
    unsafe fn release(&mut self, chunk: Chunk) {
        // SAFETY: there is a chunk after every chunk in use, and those next to
        // each other are valid.
        unsafe {
            let next = chunk.next();
            let mut start = chunk;
            let mut size = chunk.size();
            if !chunk.is_previous_used() {
                start = chunk.previous();
                self.bins.remove(start);
                size += start.size();
            }
            if self.top == Some(next) {
                start.set_top(size + next.size());
                self.top = Some(start);
                return;
            }
            if !next.is_used() {
                self.bins.remove(next);
                size += next.size();
            }
            start.set_free(size);
            self.bins.insert(start);
        }
    }
}
