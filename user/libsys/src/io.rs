//! Printing text.

use core::ffi::CStr;
use core::fmt;

use abi::Errno;

use crate::file::{STDERR, STDOUT, write_all};

/// Plain text again.
pub const CLR_RESET: &str = "\x1b[0m";
/// Bold text.
pub const CLR_BOLD: &str = "\x1b[1m";
/// Bold red text.
pub const CLR_RED: &str = "\x1b[1;31m";
/// Bold green text.
pub const CLR_GREEN: &str = "\x1b[1;32m";
/// Bold blue text.
pub const CLR_BLUE: &str = "\x1b[1;34m";
/// Bold cyan text.
pub const CLR_CYAN: &str = "\x1b[1;36m";

/// Standard output for `write!`. The functions here do without it, because the
/// code for formatting is larger than most programs.
#[derive(Debug)]
pub struct Stdout;

impl fmt::Write for Stdout {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        write_all(STDOUT, text.as_bytes()).map_err(|_| fmt::Error)
    }
}

/// Prints text to standard output.
pub fn print(text: &str) {
    print_bytes(text.as_bytes());
}

/// Prints bytes to standard output.
pub fn print_bytes(bytes: &[u8]) {
    // There is nowhere to report that the output is gone.
    let _ = write_all(STDOUT, bytes);
}

/// Prints text and ends the line.
pub fn println(text: &str) {
    print(text);
    print("\n");
}

/// Prints a number in decimal.
pub fn print_num(number: u64) {
    let mut digits = [0; u64::MAX.ilog10() as usize + 1];
    let mut rest = number;
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    print_bytes(&digits[start..]);
}

/// Prints the parts of a message to standard error, and ends the line.
pub fn eprintln(parts: &[&[u8]]) {
    for part in parts.iter().chain(&[b"\n".as_slice()]) {
        // There is nowhere to report that this failed too.
        let _ = write_all(STDERR, part);
    }
}

/// Tells the user what `program` could not do something with, and why.
pub fn report(program: &str, subject: &CStr, errno: Errno) {
    eprintln(&[
        program.as_bytes(),
        b": ",
        subject.to_bytes(),
        b": ",
        errno.name().as_bytes(),
    ]);
}

/// Tells the user which arguments `program` takes.
pub fn report_usage(program: &str, arguments: &str) {
    eprintln(&[b"usage: ", program.as_bytes(), b" ", arguments.as_bytes()]);
}
