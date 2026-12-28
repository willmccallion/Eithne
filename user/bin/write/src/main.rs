//! Writes its arguments to a file.

#![no_std]
#![no_main]

use core::ffi::CStr;

use libsys::file::{OpenFile, write_all};
use libsys::io::{report, report_usage};
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS};
use libsys::program::Arguments;
use libsys::{Errno, OpenFlags, entry_point};

entry_point!(write_arguments);

fn write_arguments(mut arguments: Arguments) -> u8 {
    let path = arguments.next();
    let Some(path) = path.filter(|_| !arguments.is_empty()) else {
        report_usage("write", "<path> <text> ...");
        return EXIT_FAILURE;
    };
    match write_words(path, arguments) {
        Ok(()) => EXIT_SUCCESS,
        Err(errno) => {
            report("write", path, errno);
            EXIT_FAILURE
        }
    }
}

/// Replaces the contents of a file by `words` with spaces between them.
fn write_words(path: &CStr, words: Arguments) -> Result<(), Errno> {
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    let file = OpenFile::open(path, flags)?;
    for (position, word) in words.enumerate() {
        if position > 0 {
            write_all(file.fd(), b" ")?;
        }
        write_all(file.fd(), word.to_bytes())?;
    }
    Ok(())
}
