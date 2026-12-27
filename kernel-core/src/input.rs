//! What was typed at the console and not read yet.

const CAPACITY: usize = 256;

/// Holds typed bytes until a program reads them.
#[derive(Debug)]
pub struct InputBuffer {
    bytes: [u8; CAPACITY],
    start: usize,
    length: usize,
    is_interrupted: bool,
}

/// What a read finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// This many bytes.
    Typed(usize),
    /// A request to interrupt the program that reads.
    Interrupt,
    /// Nothing yet.
    Nothing,
}

impl InputBuffer {
    /// Nothing typed yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; CAPACITY],
            start: 0,
            length: 0,
            is_interrupted: false,
        }
    }

    /// Adds a byte, or drops it if the buffer is full.
    pub const fn push(&mut self, byte: u8) {
        if self.length < CAPACITY {
            self.bytes[(self.start + self.length) % CAPACITY] = byte;
            self.length += 1;
        }
    }

    /// Replaces what was typed so far by a request to interrupt the reader.
    pub const fn interrupt(&mut self) {
        self.length = 0;
        self.is_interrupted = true;
    }

    /// Moves as much to `out` as there is and fits.
    pub fn read(&mut self, out: &mut [u8]) -> Input {
        if self.is_interrupted {
            self.is_interrupted = false;
            return Input::Interrupt;
        }
        let count = self.length.min(out.len());
        for byte in &mut out[..count] {
            *byte = self.bytes[self.start];
            self.start = (self.start + 1) % CAPACITY;
        }
        self.length -= count;
        if count == 0 {
            Input::Nothing
        } else {
            Input::Typed(count)
        }
    }

    /// Whether a read would find nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.length == 0 && !self.is_interrupted
    }
}

impl Default for InputBuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(input: &mut InputBuffer, text: &[u8]) {
        for &byte in text {
            input.push(byte);
        }
    }

    #[test]
    fn an_empty_buffer_has_nothing_to_read() {
        let mut input = InputBuffer::new();
        assert!(input.is_empty());
        assert_eq!(input.read(&mut [0; 4]), Input::Nothing);
    }

    #[test]
    fn a_short_read_leaves_the_rest() {
        let mut input = InputBuffer::new();
        type_text(&mut input, b"abc");
        let mut out = [0; 2];
        assert_eq!(input.read(&mut out), Input::Typed(2));
        assert_eq!(&out, b"ab");
        assert_eq!(input.read(&mut out), Input::Typed(1));
        assert_eq!(out[0], b'c');
        assert!(input.is_empty());
    }

    #[test]
    fn bytes_keep_their_order_past_the_end_of_the_storage() {
        let mut input = InputBuffer::new();
        type_text(&mut input, &[b'x'; CAPACITY - 1]);
        let _ = input.read(&mut [0; CAPACITY]);
        type_text(&mut input, b"abc");
        let mut out = [0; 3];
        assert_eq!(input.read(&mut out), Input::Typed(3));
        assert_eq!(&out, b"abc");
    }

    #[test]
    fn a_full_buffer_drops_new_bytes() {
        let mut input = InputBuffer::new();
        type_text(&mut input, &[b'x'; CAPACITY]);
        input.push(b'y');
        let mut out = [0; CAPACITY + 1];
        assert_eq!(input.read(&mut out), Input::Typed(CAPACITY));
        assert!(!out.contains(&b'y'));
    }

    #[test]
    fn an_interrupt_waits_for_a_reader() {
        let mut input = InputBuffer::new();
        input.interrupt();
        assert!(!input.is_empty());
        assert_eq!(input.read(&mut [0; 4]), Input::Interrupt);
        assert_eq!(input.read(&mut [0; 4]), Input::Nothing);
    }

    #[test]
    fn an_interrupt_drops_only_what_was_typed_before_it() {
        let mut input = InputBuffer::new();
        type_text(&mut input, &[b'x'; CAPACITY]);
        input.interrupt();
        input.push(b'a');
        let mut out = [0; 4];
        assert_eq!(input.read(&mut out), Input::Interrupt);
        assert_eq!(input.read(&mut out), Input::Typed(1));
        assert_eq!(out[0], b'a');
    }
}
