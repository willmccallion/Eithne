use core::fmt;

use crate::arch::serial;
use crate::drivers::fb::console::fb_write;

/// The console as a target for formatted text.
pub struct Writer;

impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write(s.as_bytes());
        Ok(())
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
