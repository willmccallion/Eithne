//! Bytes that wait to be read in the order in which they were written.

/// A queue of as many bytes as there are in its storage, which is an array or on
/// the heap.
#[derive(Debug)]
pub struct RingBuffer<Storage> {
    bytes: Storage,
    start: usize,
    length: usize,
}

impl<Storage> RingBuffer<Storage> {
    /// An empty queue, whatever the storage holds.
    pub const fn new(storage: Storage) -> Self {
        Self {
            bytes: storage,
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
}

impl<Storage: AsRef<[u8]> + AsMut<[u8]>> RingBuffer<Storage> {
    /// Takes in as much of `source` as there is space for, and returns how much.
    pub fn write(&mut self, source: &[u8]) -> usize {
        let bytes = self.bytes.as_mut();
        let count = source.len().min(bytes.len() - self.length);
        for &byte in &source[..count] {
            bytes[(self.start + self.length) % bytes.len()] = byte;
            self.length += 1;
        }
        count
    }

    /// Moves as much to `target` as there is and fits, and returns how much.
    pub fn read(&mut self, target: &mut [u8]) -> usize {
        let bytes = self.bytes.as_ref();
        let count = target.len().min(self.length);
        for byte in &mut target[..count] {
            *byte = bytes[self.start];
            self.start = (self.start + 1) % bytes.len();
        }
        self.length -= count;
        count
    }
}

#[cfg(test)]
mod tests {
    use super::RingBuffer;

    #[test]
    fn an_empty_buffer_has_nothing_to_read() {
        let mut buffer = RingBuffer::new([0; 4]);
        assert!(buffer.is_empty());
        assert_eq!(buffer.read(&mut [0; 4]), 0);
    }

    #[test]
    fn a_short_read_leaves_the_rest() {
        let mut buffer = RingBuffer::new([0; 4]);
        assert_eq!(buffer.write(b"abc"), 3);
        let mut target = [0; 2];
        assert_eq!(buffer.read(&mut target), 2);
        assert_eq!(&target, b"ab");
        assert_eq!(buffer.read(&mut target), 1);
        assert_eq!(target[0], b'c');
    }

    #[test]
    fn bytes_keep_their_order_past_the_end_of_the_storage() {
        let mut buffer = RingBuffer::new([0; 4]);
        assert_eq!(buffer.write(b"xxx"), 3);
        assert_eq!(buffer.read(&mut [0; 3]), 3);
        assert_eq!(buffer.write(b"abc"), 3);
        let mut target = [0; 3];
        assert_eq!(buffer.read(&mut target), 3);
        assert_eq!(&target, b"abc");
    }

    #[test]
    fn a_full_buffer_takes_no_more() {
        let mut buffer = RingBuffer::new([0; 4]);
        assert_eq!(buffer.write(b"abcdef"), 4);
        assert_eq!(buffer.write(b"g"), 0);
        let mut target = [0; 6];
        assert_eq!(buffer.read(&mut target), 4);
        assert_eq!(&target[..4], b"abcd");
    }

    #[test]
    fn clearing_drops_what_was_not_read() {
        let mut buffer = RingBuffer::new([0; 4]);
        assert_eq!(buffer.write(b"abc"), 3);
        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.write(b"wxyz"), 4);
    }
}
