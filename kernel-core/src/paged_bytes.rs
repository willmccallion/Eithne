//! The contents of a file in memory.

use alloc::vec::Vec;
use core::ops::Range;

use abi::Errno;

use crate::addr::PAGE_SIZE;
use crate::fallible::{try_push, try_zeros};

/// Bytes in pages that can be anywhere in memory, so that they can grow without
/// being moved for as long as there are pages left.
#[derive(Debug)]
pub struct PagedBytes {
    /// Each one has `PAGE_SIZE` bytes. Those past the end are zeros.
    pages: Vec<Vec<u8>>,
    length: usize,
}

impl PagedBytes {
    pub const fn new() -> Self {
        Self {
            pages: Vec::new(),
            length: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.length
    }

    /// Fills `target` from `offset` on, as far as the bytes go. Returns how many
    /// there were.
    pub fn read_at(&self, offset: usize, target: &mut [u8]) -> usize {
        let start = offset.min(self.length);
        let end = start.saturating_add(target.len()).min(self.length);
        let mut filled = 0;
        for (page, range) in page_ranges(start, end) {
            let part = &mut target[filled..][..range.len()];
            filled += range.len();
            part.copy_from_slice(&self.pages[page][range]);
        }
        filled
    }

    /// Stores `source` from `offset` on. Zeros fill the space between the old
    /// end and `offset`.
    ///
    /// # Errors
    /// [`Errno::NoMemory`], which leaves the bytes as they were.
    pub fn write_at(&mut self, offset: usize, source: &[u8]) -> Result<(), Errno> {
        let end = offset.checked_add(source.len()).ok_or(Errno::NoMemory)?;
        self.add_pages_up_to(end)?;
        let mut stored = 0;
        for (page, range) in page_ranges(offset, end) {
            let part = &source[stored..][..range.len()];
            stored += range.len();
            self.pages[page][range].copy_from_slice(part);
        }
        self.length = self.length.max(end);
        Ok(())
    }

    fn add_pages_up_to(&mut self, end: usize) -> Result<(), Errno> {
        let old_count = self.pages.len();
        let missing = end.div_ceil(PAGE_SIZE).saturating_sub(old_count);
        self.pages
            .try_reserve(missing)
            .map_err(|_| Errno::NoMemory)?;
        let added = (0..missing).try_for_each(|_| try_push(&mut self.pages, try_zeros(PAGE_SIZE)?));
        if added.is_err() {
            self.pages.truncate(old_count);
        }
        added
    }
}

/// The pages that the bytes from `start` to `end` are in, and the part of each.
fn page_ranges(start: usize, end: usize) -> impl Iterator<Item = (usize, Range<usize>)> {
    (start / PAGE_SIZE..end.div_ceil(PAGE_SIZE)).map(move |page| {
        let page_start = page * PAGE_SIZE;
        let from = start.saturating_sub(page_start);
        let to = (end - page_start).min(PAGE_SIZE);
        (page, from..to)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(bytes: &PagedBytes) -> Vec<u8> {
        let mut target = std::vec![0; bytes.len()];
        assert_eq!(bytes.read_at(0, &mut target), bytes.len());
        target
    }

    #[test]
    fn writes_and_reads_agree_with_plain_bytes_around_page_borders() {
        let edges = [0, 1, PAGE_SIZE - 1, PAGE_SIZE, PAGE_SIZE + 1, 2 * PAGE_SIZE];
        let source: Vec<u8> = (1..=250).cycle().take(2 * PAGE_SIZE + 1).collect();
        for start in edges {
            for length in edges {
                let written = &source[..length];
                let mut bytes = PagedBytes::new();
                bytes.write_at(start, written).unwrap();
                let mut plain = std::vec![0; start];
                plain.extend_from_slice(written);
                assert_eq!(contents(&bytes), plain, "{length} bytes at {start}");

                let mut target = std::vec![0; PAGE_SIZE + 2];
                let count = bytes.read_at(start, &mut target);
                assert_eq!(target[..count], written[..length.min(PAGE_SIZE + 2)]);
            }
        }
    }

    #[test]
    fn writes_in_the_middle_keep_the_rest() {
        let mut bytes = PagedBytes::new();
        bytes.write_at(0, &[1; 3 * PAGE_SIZE]).unwrap();
        bytes.write_at(PAGE_SIZE - 1, &[2; PAGE_SIZE + 2]).unwrap();
        let mut expected = std::vec![1; 3 * PAGE_SIZE];
        expected[PAGE_SIZE - 1..=2 * PAGE_SIZE].fill(2);
        assert_eq!(contents(&bytes), expected);
    }

    #[test]
    fn reads_past_the_end_find_nothing() {
        let mut bytes = PagedBytes::new();
        assert_eq!(bytes.read_at(0, &mut [0; 1]), 0);
        bytes.write_at(0, b"abc").unwrap();
        for offset in [3, PAGE_SIZE, usize::MAX] {
            assert_eq!(bytes.read_at(offset, &mut [0; 1]), 0);
        }
    }
}
