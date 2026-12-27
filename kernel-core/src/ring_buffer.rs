//! Bytes that wait to be read in the order in which they were written.

/// A queue of up to `CAPACITY` bytes.
#[derive(Debug)]
pub struct RingBuffer<const CAPACITY: usize> {
    bytes: [u8; CAPACITY],
    start: usize,
    length: usize,
}

impl<const CAPACITY: usize> RingBuffer<CAPACITY> {
    /// An empty queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; CAPACITY],
            start: 0,
            length: 0,
        }
    }

    /// Whether there is nothing to read.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Forgets what was not read yet.
    pub const fn clear(&mut self) {
        self.length = 0;
    }

    /// Takes in as much of `source` as there is space for, and returns how much.
    pub fn write(&mut self, source: &[u8]) -> usize {
        let count = source.len().min(CAPACITY - self.length);
        for &byte in &source[..count] {
            self.bytes[(self.start + self.length) % CAPACITY] = byte;
            self.length += 1;
        }
        count
    }

    /// Moves as much to `target` as there is and fits, and returns how much.
    pub fn read(&mut self, target: &mut [u8]) -> usize {
        let count = target.len().min(self.length);
        for byte in &mut target[..count] {
            *byte = self.bytes[self.start];
            self.start = (self.start + 1) % CAPACITY;
        }
        self.length -= count;
        count
    }
}

impl<const CAPACITY: usize> Default for RingBuffer<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::RingBuffer;

    #[test]
    fn an_empty_buffer_has_nothing_to_read() {
        let mut buffer = RingBuffer::<4>::new();
        assert!(buffer.is_empty());
        assert_eq!(buffer.read(&mut [0; 4]), 0);
    }

    #[test]
    fn a_short_read_leaves_the_rest() {
        let mut buffer = RingBuffer::<4>::new();
        assert_eq!(buffer.write(b"abc"), 3);
        let mut target = [0; 2];
        assert_eq!(buffer.read(&mut target), 2);
        assert_eq!(&target, b"ab");
        assert_eq!(buffer.read(&mut target), 1);
        assert_eq!(target[0], b'c');
    }

    #[test]
    fn bytes_keep_their_order_past_the_end_of_the_storage() {
        let mut buffer = RingBuffer::<4>::new();
        assert_eq!(buffer.write(b"xxx"), 3);
        assert_eq!(buffer.read(&mut [0; 3]), 3);
        assert_eq!(buffer.write(b"abc"), 3);
        let mut target = [0; 3];
        assert_eq!(buffer.read(&mut target), 3);
        assert_eq!(&target, b"abc");
    }

    #[test]
    fn a_full_buffer_takes_no_more() {
        let mut buffer = RingBuffer::<4>::new();
        assert_eq!(buffer.write(b"abcdef"), 4);
        assert_eq!(buffer.write(b"g"), 0);
        let mut target = [0; 6];
        assert_eq!(buffer.read(&mut target), 4);
        assert_eq!(&target[..4], b"abcd");
    }

    #[test]
    fn clearing_drops_what_was_not_read() {
        let mut buffer = RingBuffer::<4>::new();
        assert_eq!(buffer.write(b"abc"), 3);
        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.write(b"wxyz"), 4);
    }
}
