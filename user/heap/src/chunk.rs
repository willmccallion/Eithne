//! The pieces that a heap's memory is divided into.

use core::marker::PhantomData;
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

/// State of a chunk whose payload belongs to someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used;

/// State of a chunk that can be handed out. Those next to it are in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Free;

/// State of a chunk that has to be looked at to know whether it is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unknown;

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
///
/// There always is a chunk in this state at the address. What turns a chunk
/// into something else is unsafe, because it leaves copies of this behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<State> {
    start: NonNull<u8>,
    state: PhantomData<State>,
}

/// The links of a free chunk to others in the same bin.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Links {
    pub next: Option<Chunk<Free>>,
    pub previous: Option<Chunk<Free>>,
}

/// The size of the smallest chunk with `payload_size` bytes for its user, or
/// `None` if there is no such number.
pub fn chunk_size_for(payload_size: usize) -> Option<usize> {
    let size = payload_size
        .checked_add(HEADER_SIZE)?
        .checked_next_multiple_of(ALIGNMENT)?;
    Some(size.max(MIN_CHUNK_SIZE))
}

/// The first place in a region where a chunk can start.
///
/// # Safety
/// The region must be at least `ALIGNMENT` bytes long.
pub unsafe fn first_start_in(region: NonNull<u8>) -> NonNull<u8> {
    let address = region.addr().get();
    let start = (address + HEADER_SIZE).next_multiple_of(ALIGNMENT) - HEADER_SIZE;
    // SAFETY: the start is less than `ALIGNMENT` bytes into the region.
    unsafe { region.add(start - address) }
}

impl<State: Copy> Chunk<State> {
    /// # Safety
    /// There must be a chunk in this state at `start`.
    pub const unsafe fn at(start: NonNull<u8>) -> Self {
        Self {
            start,
            state: PhantomData,
        }
    }

    pub const fn start(self) -> NonNull<u8> {
        self.start
    }

    /// The size with the header.
    pub const fn size(self) -> usize {
        self.header() & !FLAGS
    }

    /// The address after the chunk.
    pub fn end(self) -> usize {
        self.start.addr().get() + self.size()
    }

    /// The chunk after this one.
    ///
    /// # Safety
    /// This must not be the last chunk of a region.
    pub const unsafe fn next(self) -> Chunk<Unknown> {
        // SAFETY: a chunk lies within its region.
        let end = unsafe { self.start.add(self.size()) };
        // SAFETY: the caller guarantees that another chunk follows.
        unsafe { Chunk::at(end) }
    }

    pub const fn is_previous_used(self) -> bool {
        self.header() & PREVIOUS_USED != 0
    }

    const fn header(self) -> usize {
        // SAFETY: every chunk starts with a header, which is aligned.
        unsafe { self.start.cast::<usize>().read() }
    }

    const fn set_header(self, header: usize) {
        // SAFETY: every chunk starts with a header, which is aligned.
        unsafe { self.start.cast::<usize>().write(header) };
    }
}

impl Chunk<Unknown> {
    /// This chunk, if it is free.
    pub const fn free(self) -> Option<Chunk<Free>> {
        if self.header() & USED != 0 {
            return None;
        }
        // SAFETY: the header says that the chunk is free.
        Some(unsafe { Chunk::at(self.start) })
    }
}

impl Chunk<Used> {
    /// Turn `size` bytes into a chunk. The one before it has to be in use.
    ///
    /// # Safety
    /// The memory must belong to the heap, and no other chunk may use it.
    pub const unsafe fn new(start: NonNull<u8>, size: usize) -> Self {
        // SAFETY: the next line makes this a chunk.
        let chunk = unsafe { Self::at(start) };
        chunk.set_header(size | USED | PREVIOUS_USED);
        chunk
    }

    /// The chunk that `payload` belongs to.
    ///
    /// # Safety
    /// `payload` must be the payload of a chunk in use.
    pub const unsafe fn from_payload(payload: NonNull<u8>) -> Self {
        // SAFETY: a header lies in front of every payload.
        let start = unsafe { payload.sub(HEADER_SIZE) };
        // SAFETY: the caller guarantees that this chunk is in use.
        unsafe { Self::at(start) }
    }

    /// The memory that the chunk's user gets.
    pub const fn payload(self) -> NonNull<u8> {
        // SAFETY: every chunk is larger than its header.
        unsafe { self.start.add(HEADER_SIZE) }
    }

    /// The chunk before this one, if it is free.
    pub const fn free_before(self) -> Option<Chunk<Free>> {
        if self.is_previous_used() {
            return None;
        }
        // SAFETY: the chunk before this one is free, so it has a footer.
        let footer = unsafe { self.start.sub(FOOTER_SIZE) }.cast::<usize>();
        // SAFETY: as above, and footers are aligned.
        let size = unsafe { footer.read() };
        // SAFETY: a footer holds the size of its chunk.
        let start = unsafe { self.start.sub(size) };
        // SAFETY: this is where the free chunk starts.
        Some(unsafe { Chunk::at(start) })
    }

    /// Cut the chunk off after `size` bytes, and return the rest as another
    /// chunk in use.
    ///
    /// # Safety
    /// Both sizes must be multiples of `ALIGNMENT` that are not zero.
    #[must_use]
    pub const unsafe fn split(self, size: usize) -> Self {
        // SAFETY: the rest starts within this chunk.
        let rest_start = unsafe { self.start.add(size) };
        // SAFETY: this chunk is cut off before the rest.
        let rest = unsafe { Self::new(rest_start, self.size() - size) };
        self.set_header(size | self.header() & FLAGS);
        rest
    }
}

impl Chunk<Free> {
    /// Turn `size` bytes between two chunks in use into a free chunk, which is
    /// not in a bin yet.
    ///
    /// # Safety
    /// The memory must belong to the heap, and nothing may use it or the chunks
    /// that were there.
    pub const unsafe fn new(start: NonNull<u8>, size: usize) -> Self {
        // SAFETY: the rest of this function makes this a free chunk.
        let chunk = unsafe { Self::at(start) };
        chunk.set_header(size | PREVIOUS_USED);
        chunk.set_links(Links {
            next: None,
            previous: None,
        });
        // SAFETY: a chunk is larger than its footer.
        let footer = unsafe { start.add(size - FOOTER_SIZE) }.cast::<usize>();
        // SAFETY: the footer is within the chunk, and aligned like its end.
        unsafe { footer.write(size) };

        // SAFETY: the caller guarantees that a chunk in use follows.
        let next = unsafe { chunk.next() };
        next.set_header(next.header() & !PREVIOUS_USED);
        chunk
    }

    /// Turn the chunk into one in use.
    ///
    /// # Safety
    /// The chunk must not be in a bin.
    pub const unsafe fn into_used(self) -> Chunk<Used> {
        self.set_header(self.header() | USED);
        // SAFETY: a chunk in use follows every free one.
        let next = unsafe { self.next() };
        next.set_header(next.header() | PREVIOUS_USED);
        // SAFETY: the chunk is now in use.
        unsafe { Chunk::at(self.start) }
    }

    pub const fn links(self) -> Links {
        // SAFETY: a free chunk has links in place of a payload.
        unsafe { self.links_place().read() }
    }

    pub const fn set_links(self, links: Links) {
        // SAFETY: a free chunk has links in place of a payload.
        unsafe { self.links_place().write(links) };
    }

    const fn links_place(self) -> NonNull<Links> {
        // SAFETY: every chunk is larger than its header.
        unsafe { self.start.add(HEADER_SIZE) }.cast()
    }
}
