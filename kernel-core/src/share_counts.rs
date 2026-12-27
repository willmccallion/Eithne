//! Counts who uses the frames that several address spaces share.

use crate::addr::{MemoryRegion, PAGE_SIZE, PhysAddr};

/// How many owners each frame has besides the first one.
#[derive(Debug)]
pub struct ShareCounts {
    first_frame: PhysAddr,
    counts: &'static mut [u16],
}

impl ShareCounts {
    /// How many counts the frames in `covered` need.
    #[must_use]
    pub const fn count_for(covered: &MemoryRegion) -> usize {
        covered.page_count as usize
    }

    /// Keeps the counts of the frames from `first_frame` on in `counts`, which
    /// must be zero.
    #[must_use]
    pub const fn new(first_frame: PhysAddr, counts: &'static mut [u16]) -> Self {
        Self {
            first_frame,
            counts,
        }
    }

    /// Adds an owner. Returns `None` if the frame has too many to count.
    #[must_use]
    pub fn add_owner(&mut self, frame: PhysAddr) -> Option<()> {
        let count = self.count_mut(frame);
        *count = count.checked_add(1)?;
        Some(())
    }

    /// Takes an owner away. Returns whether that was the last one.
    #[must_use]
    pub fn remove_owner(&mut self, frame: PhysAddr) -> bool {
        let count = self.count_mut(frame);
        let was_last = *count == 0;
        *count = count.saturating_sub(1);
        was_last
    }

    /// Whether the frame has more than one owner.
    #[must_use]
    pub fn is_shared(&self, frame: PhysAddr) -> bool {
        self.counts[self.index_of(frame)] > 0
    }

    fn count_mut(&mut self, frame: PhysAddr) -> &mut u16 {
        &mut self.counts[self.index_of(frame)]
    }

    const fn index_of(&self, frame: PhysAddr) -> usize {
        (frame.as_u64() - self.first_frame.as_u64()) as usize / PAGE_SIZE
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    const FIRST: PhysAddr = PhysAddr::new(0x10_0000);
    const SECOND: PhysAddr = FIRST.offset(PAGE_SIZE as u64);

    fn counts_for_two_frames() -> ShareCounts {
        ShareCounts::new(FIRST, vec![0; 2].leak())
    }

    #[test]
    fn a_frame_starts_with_one_owner() {
        let mut shares = counts_for_two_frames();
        assert!(!shares.is_shared(FIRST));
        assert!(shares.remove_owner(FIRST));
    }

    #[test]
    fn a_frame_is_shared_until_one_owner_is_left() {
        let mut shares = counts_for_two_frames();
        shares.add_owner(FIRST).unwrap();
        shares.add_owner(FIRST).unwrap();
        assert!(!shares.remove_owner(FIRST));
        assert!(shares.is_shared(FIRST));
        assert!(!shares.remove_owner(FIRST));
        assert!(!shares.is_shared(FIRST));
        assert!(shares.remove_owner(FIRST));
    }

    #[test]
    fn frames_are_counted_apart_from_each_other() {
        let mut shares = counts_for_two_frames();
        shares.add_owner(SECOND).unwrap();
        assert!(!shares.is_shared(FIRST));
        assert!(shares.is_shared(SECOND));
    }

    #[test]
    fn a_frame_with_too_many_owners_takes_no_more() {
        let mut shares = counts_for_two_frames();
        for _ in 0..u16::MAX {
            shares.add_owner(FIRST).unwrap();
        }
        assert!(shares.add_owner(FIRST).is_none());
        assert!(!shares.remove_owner(FIRST));
        assert!(shares.is_shared(FIRST));
    }
}
