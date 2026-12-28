//! Reads a machine's serial output as plain text.

use std::io::Read;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::BootError;

/// Longest wait for any one piece of output, booting included. Software
/// emulation on a busy machine is slow.
pub const TIME_LIMIT: Duration = Duration::from_mins(2);

/// Printed by the kernel's panic handler.
const PANIC_MARKER: &str = "KERNEL PANIC";

/// How long to keep reading after a panic, so the whole message is captured.
const PANIC_MESSAGE_TIME: Duration = Duration::from_secs(1);

/// Why the expected text did not appear.
#[derive(Debug, PartialEq, Eq)]
enum Interruption {
    Panicked,
    TimedOut,
    Stopped,
}

/// Everything a machine has printed, and how much of it the test has consumed.
#[derive(Debug)]
pub struct Console {
    chunks: Receiver<Vec<u8>>,
    filter: EscapeFilter,
    transcript: String,
    consumed: usize,
}

impl Console {
    /// Collects `output` on a thread of its own until it ends.
    pub fn new(mut output: impl Read + Send + 'static) -> Self {
        let (sender, chunks) = channel();
        let _reader = thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(length @ 1..) = output.read(&mut buffer) {
                if sender.send(buffer[..length].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            chunks,
            filter: EscapeFilter::Text,
            transcript: String::new(),
            consumed: 0,
        }
    }

    /// Returns the text printed before the next `expected`, and moves past it.
    /// The error shows everything that was printed.
    pub fn wait_for(&mut self, expected: &str) -> Result<String, BootError> {
        self.read_until(expected, TIME_LIMIT)
            .map_err(|interruption| self.describe(&interruption, expected))
    }

    fn describe(&self, interruption: &Interruption, expected: &str) -> BootError {
        let transcript = self.transcript.clone();
        let expected = expected.to_owned();
        match interruption {
            Interruption::Panicked => BootError::Panicked { transcript },
            Interruption::TimedOut => BootError::TimedOut {
                expected,
                transcript,
            },
            Interruption::Stopped => BootError::Stopped {
                expected,
                transcript,
            },
        }
    }

    fn read_until(&mut self, expected: &str, time_limit: Duration) -> Result<String, Interruption> {
        let deadline = Instant::now() + time_limit;
        loop {
            let unread = &self.transcript[self.consumed..];
            if let Some(offset) = unread.find(expected) {
                let text = unread[..offset].to_owned();
                self.consumed += offset + expected.len();
                return Ok(text);
            }
            if unread.contains(PANIC_MARKER) {
                self.collect_until(Instant::now() + PANIC_MESSAGE_TIME);
                return Err(Interruption::Panicked);
            }
            self.receive(deadline)?;
        }
    }

    fn collect_until(&mut self, deadline: Instant) {
        while self.receive(deadline).is_ok() {}
    }

    fn receive(&mut self, deadline: Instant) -> Result<(), Interruption> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let chunk = self
            .chunks
            .recv_timeout(remaining)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => Interruption::TimedOut,
                RecvTimeoutError::Disconnected => Interruption::Stopped,
            })?;
        for byte in chunk {
            self.transcript.extend(self.filter.push(byte));
        }
        Ok(())
    }
}

/// Drops carriage returns and ANSI escape sequences from a byte stream.
#[derive(Debug, Clone, Copy)]
enum EscapeFilter {
    Text,
    Escape,
    ControlSequence,
}

impl EscapeFilter {
    const ESCAPE: u8 = 0x1B;

    /// Returns the character to show for `byte`, if any.
    const fn push(&mut self, byte: u8) -> Option<char> {
        match (*self, byte) {
            (Self::Text, Self::ESCAPE) => *self = Self::Escape,
            (Self::Text, b'\r') => {}
            (Self::Text, _) => return Some(byte as char),
            (Self::Escape, b'[') => *self = Self::ControlSequence,
            (Self::Escape, _) | (Self::ControlSequence, 0x40..=0x7E) => *self = Self::Text,
            (Self::ControlSequence, _) => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Console, Interruption};
    use std::io::Cursor;
    use std::time::Duration;

    const TIME_LIMIT: Duration = Duration::from_secs(10);

    fn console(output: &str) -> Console {
        Console::new(Cursor::new(output.as_bytes().to_vec()))
    }

    #[test]
    fn returns_the_text_before_the_match_and_moves_past_it() {
        let mut console = console("one two three");
        assert_eq!(console.read_until("two", TIME_LIMIT).unwrap(), "one ");
        assert_eq!(console.read_until("three", TIME_LIMIT).unwrap(), " ");
    }

    #[test]
    fn hides_colours_and_carriage_returns() {
        let mut console = console("\x1b[1;34mblue\x1b[0m\r\nend");
        assert_eq!(console.read_until("end", TIME_LIMIT).unwrap(), "blue\n");
    }

    #[test]
    fn reports_a_panic_with_its_whole_message() {
        let mut console = console("KERNEL PANIC: out of\nmemory\n");
        let interruption = console.read_until("prompt", TIME_LIMIT).unwrap_err();
        assert_eq!(interruption, Interruption::Panicked);
        assert!(console.transcript.ends_with("memory\n"));
    }

    #[test]
    fn reports_the_end_of_the_output() {
        let mut console = console("goodbye");
        let interruption = console.read_until("prompt", TIME_LIMIT).unwrap_err();
        assert_eq!(interruption, Interruption::Stopped);
    }
}
