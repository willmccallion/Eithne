//! Console I/O helpers for user-space programs.

use core::ffi::CStr;
use core::fmt;

use abi::Errno;

use crate::file::{self, STDERR, write_all};
use crate::syscall::sys_write;

/// Maximum line length for command input buffers.
pub const LINE_MAX: usize = 256;
/// File descriptor for standard output.
pub const STDOUT: usize = 1;
/// File descriptor for standard input.
pub const STDIN: usize = 0;

// ANSI escape helpers

/// Reset all terminal attributes.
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

/// Known command names for tab completion (must be sorted).
pub const COMMANDS: &[&[u8]] = &[
    b"cat", b"cd", b"clear", b"echo", b"exit", b"help", b"kill", b"ls", b"mkdir", b"pwd", b"rm",
    b"stat", b"write",
];

/// Standard output as a [`fmt::Write`] target.
#[derive(Debug)]
pub struct Stdout;

impl fmt::Write for Stdout {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if sys_write(STDOUT, text.as_bytes()) < 0 {
            return Err(fmt::Error);
        }
        Ok(())
    }
}

/// Prints text to standard output.
pub fn print(text: &str) {
    print_bytes(text.as_bytes());
}

/// Prints bytes to standard output.
pub fn print_bytes(bytes: &[u8]) {
    // There is nowhere to report that the output is gone.
    let _ = write_all(file::STDOUT, bytes);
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

/// Tells the user what `program` could not do something with, and why.
pub fn report(program: &str, subject: &CStr, errno: Errno) {
    let parts = [
        program.as_bytes(),
        b": ",
        subject.to_bytes(),
        b": ",
        errno.name().as_bytes(),
        b"\n",
    ];
    for part in parts {
        // There is nowhere to report that this failed too.
        let _ = write_all(STDERR, part);
    }
}

/// Print a signed integer in decimal.
pub fn print_isize(v: isize) {
    if v < 0 {
        print("-");
        print_num(-(v as i64) as u64);
    } else {
        print_num(v as u64);
    }
}

/// Print a colored error message with errno value.
pub fn print_error(msg: &str, errno: isize) {
    print(CLR_RED);
    print("error");
    print(CLR_RESET);
    print(": ");
    print(msg);
    print(": errno ");
    print_isize(errno);
    print("\n");
}
