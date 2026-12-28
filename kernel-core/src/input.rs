//! What was typed at the console and not read yet.

use crate::ring_buffer::RingBuffer;

const CAPACITY: usize = 256;

/// The control character that keyboards and terminals send for Ctrl+C.
const CTRL_C: u8 = 0x03;

/// Holds typed bytes until a program reads them.
#[derive(Debug)]
pub struct InputBuffer {
    typed: RingBuffer<[u8; CAPACITY]>,
    is_interrupted: bool,
}

/// What a read finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// This many bytes.
    Typed(usize),
    /// A request to interrupt the program that reads.
    Interrupt,
}

impl InputBuffer {
    /// Nothing typed yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            typed: RingBuffer::new([0; CAPACITY]),
            is_interrupted: false,
        }
    }

    /// Adds a byte, or drops it if the buffer is full.
    ///
    /// Ctrl+C replaces everything before it by a request to interrupt the
    /// reader.
    pub fn push(&mut self, byte: u8) {
        if byte == CTRL_C {
            self.typed.clear();
            self.is_interrupted = true;
        } else {
            let _ = self.typed.write(&[byte]);
        }
    }

    /// Lets `accept` have a request to interrupt instead of the next reader. If
    /// it returns false, the request goes on waiting.
    pub fn offer_interrupt(&mut self, accept: impl FnOnce() -> bool) {
        self.is_interrupted = self.is_interrupted && !accept();
    }

    /// Moves as much to `out` as there is and fits. `None` if that is nothing.
    pub fn read(&mut self, out: &mut [u8]) -> Option<Input> {
        if self.is_interrupted {
            self.is_interrupted = false;
            return Some(Input::Interrupt);
        }
        let count = self.typed.read(out);
        (count > 0).then_some(Input::Typed(count))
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
        assert_eq!(InputBuffer::new().read(&mut [0; 4]), None);
    }

    #[test]
    fn typed_bytes_are_read_in_order() {
        let mut input = InputBuffer::new();
        type_text(&mut input, b"abc");
        let mut out = [0; 4];
        assert_eq!(input.read(&mut out), Some(Input::Typed(3)));
        assert_eq!(&out[..3], b"abc");
    }

    #[test]
    fn a_full_buffer_drops_new_bytes() {
        let mut input = InputBuffer::new();
        type_text(&mut input, &[b'x'; CAPACITY]);
        input.push(b'y');
        let mut out = [0; CAPACITY + 1];
        assert_eq!(input.read(&mut out), Some(Input::Typed(CAPACITY)));
        assert!(!out.contains(&b'y'));
    }

    #[test]
    fn an_interrupt_waits_for_a_reader() {
        let mut input = InputBuffer::new();
        input.push(CTRL_C);
        assert_eq!(input.read(&mut [0; 4]), Some(Input::Interrupt));
        assert_eq!(input.read(&mut [0; 4]), None);
    }

    #[test]
    fn an_interrupt_is_offered_until_it_is_accepted() {
        let mut input = InputBuffer::new();
        input.offer_interrupt(|| unreachable!("nothing was typed"));
        input.push(CTRL_C);
        input.offer_interrupt(|| false);
        let mut is_offered = false;
        input.offer_interrupt(|| {
            is_offered = true;
            true
        });
        assert!(is_offered);
        assert_eq!(input.read(&mut [0; 4]), None);
    }

    #[test]
    fn an_interrupt_drops_only_what_was_typed_before_it() {
        let mut input = InputBuffer::new();
        type_text(&mut input, &[b'x'; CAPACITY]);
        type_text(&mut input, &[CTRL_C, b'a']);
        let mut out = [0; 4];
        assert_eq!(input.read(&mut out), Some(Input::Interrupt));
        assert_eq!(input.read(&mut out), Some(Input::Typed(1)));
        assert_eq!(out[0], b'a');
    }
}
