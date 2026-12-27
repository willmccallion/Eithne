//! The console: the serial port, the screen and the keyboard as one.

use core::fmt;

use abi::{Errno, Signal};
use kernel_core::input::Input;

use crate::arch::serial;
use crate::drivers::fb::console::fb_write;
use crate::drivers::serial::read as read_typed;
use crate::process::signal::signal_current;

/// The console as a target for formatted text.
pub struct Writer;

impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write(s.as_bytes());
        Ok(())
    }
}

/// Read what was typed, waiting until there is something.
///
/// Ctrl+C interrupts the program that reads it, which may be later than when
/// it was typed.
pub fn read(target: &mut [u8]) -> Result<usize, Errno> {
    loop {
        match read_typed(target)? {
            Input::Typed(length) => return Ok(length),
            Input::Interrupt => signal_current(Signal::Interrupt)?,
        }
    }
}

/// Write text to the serial port and the screen.
pub fn write(text: &[u8]) {
    serial::write(text);
    fb_write(text);
}

/// Prints formatted text to the console.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = write!($crate::console::Writer, $($arg)*);
    }};
}

/// Prints formatted text to the console with a trailing newline.
#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => {{
        $crate::print!("{}\n", format_args!($($arg)*));
    }};
}
