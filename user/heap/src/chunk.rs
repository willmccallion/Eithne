//! The pieces that a heap's memory is divided into.

use core::ptr::NonNull;

/// What every address that the heap hands out is a multiple of, and what chunk
/// sizes are a multiple of.
pub const ALIGNMENT: usize = 16;

/// Size of the word in front of a chunk's payload.
pub const HEADER_SIZE: usize = size_of::<usize>();

/// Room for what a free chunk holds: header, two links and footer.
pub const MIN_CHUNK_SIZE: usize = 4 * size_of::<usize>();

const FOOTER_SIZE: usize = size_of::<usize>();

/// This chunk is in use.
const USED: usize = 1;
/// The chunk before this one is in use, so it has no footer.
const PREVIOUS_USED: usize = 2;
const FLAGS: usize = USED | PREVIOUS_USED;

/// A chunk, known by the address of its header.
///
/// ```text
/// used:  [size and flags] [payload ...........................]
/// free:  [size and flags] [next free] [previous free] [...] [size]
/// ```
///
/// Chunks lie next to each other, so a chunk's size leads to the one after it,
/// and the footer of a free chunk leads back to its header. The payload is
/// aligned, and the header is right before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk(NonNull<u8>);

/// The links of a free chunk to others in the same bin.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Links {
    pub next: Option<Chunk>,
    pub previous: Option<Chunk>,
}

/// The size of the smallest chunk with `payload_size` bytes for its user, or
/// `None` if there is no such number.
pub fn chunk_size_for(payload_size: usize) -> Option<usize> {
    let size = payload_size
        .checked_add(HEADER_SIZE)?
        .checked_next_multiple_of(ALIGNMENT)?;
    Some(size.max(MIN_CHUNK_SIZE))
}

/// Every method that follows a chunk's address needs the chunk to be in a
/// heap's memory with a valid header, and the heap to be borrowed mutably.
impl Chunk {
    /// The first place for a chunk from `start` on.
    ///
    /// # Safety
    /// The memory at `start` must be at least `ALIGNMENT` bytes long.
    pub unsafe fn first_in(start: NonNull<u8>) -> Self {
        // SAFETY: the payload of an address below `start + ALIGNMENT` is
        // aligned.
        unsafe {
            let payload = start.add(HEADER_SIZE);
            let gap = payload.align_offset(ALIGNMENT);
            Self(start.add(gap))
        }
    }

    /// The chunk that `payload` belongs to.
    ///
    /// # Safety
    /// `payload` must be the payload of a chunk.
    pub const unsafe fn from_payload(payload: NonNull<u8>) -> Self {
        // SAFETY: a header lies in front of every payload.
        Self(unsafe { payload.sub(HEADER_SIZE) })
    }

    /// The memory that the chunk's user gets.
    pub const unsafe fn payload(self) -> NonNull<u8> {
        // SAFETY: every chunk is larger than its header.
        unsafe { self.0.add(HEADER_SIZE) }
    }

    pub fn address(self) -> usize {
        self.0.addr().get()
    }

    /// The size with the header.
    pub const unsafe fn size(self) -> usize {
        // SAFETY: the caller guarantees a valid header.
        unsafe { self.header() & !FLAGS }
    }

    pub const unsafe fn is_used(self) -> bool {
        // SAFETY: the caller guarantees a valid header.
        unsafe { self.header() & USED != 0 }
    }

    pub const unsafe fn is_previous_used(self) -> bool {
        // SAFETY: the caller guarantees a valid header.
        unsafe { self.header() & PREVIOUS_USED != 0 }
    }

    /// The place `size` bytes further on, where another chunk can start.
    pub const unsafe fn offset(self, size: usize) -> Self {
        // SAFETY: the caller guarantees that this is in the heap's memory.
        Self(unsafe { self.0.add(size) })
    }

    /// The chunk after this one.
    pub const unsafe fn next(self) -> Self {
        // SAFETY: the size of a chunk leads to the next one.
        unsafe { self.offset(self.size()) }
    }

    /// The chunk before this one, which has to be free.
    pub const unsafe fn previous(self) -> Self {
        // SAFETY: a free chunk ends with its size.
        unsafe {
            let size = self.0.sub(FOOTER_SIZE).cast::<usize>().read();
            Self(self.0.sub(size))
        }
    }

    /// Turn `size` bytes into a chunk in use. The chunk before it is in use
    /// too if `is_previous_used` says so.
    pub const unsafe fn set_used(self, size: usize, is_previous_used: bool) {
        let previous_flag = if is_previous_used { PREVIOUS_USED } else { 0 };
        // SAFETY: the caller guarantees room for the chunk.
        unsafe { self.set_header(size | USED | previous_flag) };
    }

    /// Turn `size` bytes into the chunk at the end of the heap, which counts as
    /// free but is in no bin. The chunk before it has to be in use.
    pub const unsafe fn set_top(self, size: usize) {
        // SAFETY: the caller guarantees room for the chunk.
        unsafe { self.set_header(size | PREVIOUS_USED) };
    }

    /// Turn `size` bytes into a free chunk between two chunks in use.
    pub const unsafe fn set_free(self, size: usize) {
        // SAFETY: the caller guarantees room for the chunk and one after it.
        unsafe {
            self.set_header(size | PREVIOUS_USED);
            let next = self.offset(size);
            next.0.sub(FOOTER_SIZE).cast::<usize>().write(size);
            next.set_header(next.header() & !PREVIOUS_USED);
        }
    }

    /// Tell the chunk after this one that this one is in use.
    pub const unsafe fn mark_used_in_next(self) {
        // SAFETY: the caller guarantees that there is a chunk after this one.
        unsafe {
            let next = self.next();
            next.set_header(next.header() | PREVIOUS_USED);
        }
    }

    /// The links of this chunk, which has to be free.
    pub const unsafe fn links(self) -> Links {
        // SAFETY: a free chunk in a bin has links in place of a payload.
        unsafe { self.payload().cast::<Links>().read() }
    }

    /// Change the links of this chunk, which has to be free.
    pub const unsafe fn set_links(self, links: Links) {
        // SAFETY: every chunk has room for links.
        unsafe { self.payload().cast::<Links>().write(links) };
    }

    const unsafe fn header(self) -> usize {
        // SAFETY: the caller guarantees a valid header, which is aligned.
        unsafe { self.0.cast::<usize>().read() }
    }

    const unsafe fn set_header(self, header: usize) {
        // SAFETY: the caller guarantees that the place belongs to the heap.
        unsafe { self.0.cast::<usize>().write(header) };
    }
}
