//! Free chunks, sorted by size so that a fitting one is found quickly.

use crate::chunk::{ALIGNMENT, Chunk, Links};

/// Chunks below this size are in a bin with others of exactly the same size.
const SMALL_LIMIT: usize = SMALL_BIN_COUNT * ALIGNMENT;
const SMALL_BIN_COUNT: usize = 32;
/// One bit in `Bins::occupied` for each bin.
const BIN_COUNT: usize = u64::BITS as usize;

/// Lists of free chunks.
///
/// Each bin from `SMALL_BIN_COUNT` on is for sizes from one power of two up to
/// the next, smallest first. The last one also takes everything larger.
#[derive(Debug)]
pub struct Bins {
    first: [Option<Chunk>; BIN_COUNT],
    /// Which bins are not empty.
    occupied: u64,
}

impl Bins {
    pub const fn new() -> Self {
        Self {
            first: [None; BIN_COUNT],
            occupied: 0,
        }
    }

    /// Add a chunk.
    ///
    /// # Safety
    /// The chunk must be free and in no bin.
    pub unsafe fn insert(&mut self, chunk: Chunk) {
        // SAFETY: the caller guarantees a valid chunk, and so are those in bins.
        unsafe {
            let bin = bin_for(chunk.size());
            let mut previous = None;
            let mut next = self.first[bin];
            while let Some(smaller) = next.filter(|other| other.size() < chunk.size()) {
                previous = next;
                next = smaller.links().next;
            }
            chunk.set_links(Links { next, previous });
            self.connect(bin, previous, Some(chunk));
            self.connect(bin, Some(chunk), next);
        }
    }

    /// Take a chunk out of its bin.
    ///
    /// # Safety
    /// The chunk must be in a bin.
    pub const unsafe fn remove(&mut self, chunk: Chunk) {
        // SAFETY: the caller guarantees that the chunk has links.
        unsafe {
            let Links { next, previous } = chunk.links();
            self.connect(bin_for(chunk.size()), previous, next);
        }
    }

    /// Take out the smallest chunk with at least `size` bytes.
    pub fn take(&mut self, size: usize) -> Option<Chunk> {
        let bin = bin_for(size);
        let chunk = self.first_fit(bin, size).or_else(|| {
            let larger_bins = u64::MAX.checked_shl(bin as u32 + 1).unwrap_or(0);
            let next_bin = (self.occupied & larger_bins).trailing_zeros() as usize;
            *self.first.get(next_bin)?
        })?;
        // SAFETY: the chunk was just found in a bin.
        unsafe { self.remove(chunk) };
        Some(chunk)
    }

    fn first_fit(&self, bin: usize, size: usize) -> Option<Chunk> {
        let mut candidate = self.first[bin];
        // SAFETY: chunks in bins are valid and have links.
        while let Some(chunk) = candidate.filter(|chunk| unsafe { chunk.size() } < size) {
            // SAFETY: as above.
            candidate = unsafe { chunk.links() }.next;
        }
        candidate
    }

    /// Make two chunks neighbours in a bin. `None` stands for its start or end.
    const unsafe fn connect(&mut self, bin: usize, left: Option<Chunk>, right: Option<Chunk>) {
        // SAFETY: the caller guarantees that both are free chunks.
        unsafe {
            match left {
                Some(chunk) => chunk.set_links(Links {
                    next: right,
                    ..chunk.links()
                }),
                None => self.set_first(bin, right),
            }
            if let Some(chunk) = right {
                chunk.set_links(Links {
                    previous: left,
                    ..chunk.links()
                });
            }
        }
    }

    /// Checks that every chunk is in the right bin and place, and returns how
    /// many there are.
    #[cfg(test)]
    pub fn check(&self) -> usize {
        let mut count = 0;
        for (bin, first) in self.first.iter().enumerate() {
            assert_eq!(self.occupied & 1 << bin != 0, first.is_some());
            let mut previous: Option<Chunk> = None;
            let mut current = *first;
            while let Some(chunk) = current {
                // SAFETY: chunks in bins are valid and have links.
                unsafe {
                    assert!(!chunk.is_used());
                    assert_eq!(bin_for(chunk.size()), bin);
                    assert_eq!(chunk.links().previous, previous);
                    assert!(previous.is_none_or(|other| other.size() <= chunk.size()));
                    previous = current;
                    current = chunk.links().next;
                }
                count += 1;
            }
        }
        count
    }

    const fn set_first(&mut self, bin: usize, chunk: Option<Chunk>) {
        self.first[bin] = chunk;
        if chunk.is_some() {
            self.occupied |= 1 << bin;
        } else {
            self.occupied &= !(1 << bin);
        }
    }
}

/// The bin for chunks of `size` bytes.
const fn bin_for(size: usize) -> usize {
    if size < SMALL_LIMIT {
        return size / ALIGNMENT;
    }
    let bin = SMALL_BIN_COUNT + (size.ilog2() - SMALL_LIMIT.ilog2()) as usize;
    if bin < BIN_COUNT { bin } else { BIN_COUNT - 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_sizes_have_a_bin_each() {
        assert_eq!(bin_for(32), 2);
        assert_eq!(bin_for(48), 3);
        assert_eq!(bin_for(SMALL_LIMIT - ALIGNMENT), SMALL_BIN_COUNT - 1);
    }

    #[test]
    fn larger_sizes_share_a_bin_up_to_the_next_power_of_two() {
        assert_eq!(bin_for(SMALL_LIMIT), SMALL_BIN_COUNT);
        assert_eq!(bin_for(2 * SMALL_LIMIT - ALIGNMENT), SMALL_BIN_COUNT);
        assert_eq!(bin_for(2 * SMALL_LIMIT), SMALL_BIN_COUNT + 1);
    }

    #[test]
    fn the_last_bin_takes_every_larger_size() {
        assert_eq!(bin_for(usize::MAX), BIN_COUNT - 1);
    }

    #[test]
    fn nothing_fits_in_empty_bins() {
        let mut bins = Bins::new();
        assert_eq!(bins.take(32), None);
        assert_eq!(bins.take(usize::MAX), None);
    }
}
