//! Prints files, or what comes in through standard input.

#![no_std]
#![no_main]

use core::ffi::CStr;

use libsys::file::{OpenFile, STDIN, STDOUT, copy};
use libsys::io::report;
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS};
use libsys::program::{Arguments, run_on_paths};
use libsys::{Errno, OpenFlags, entry_point};

entry_point!(print_files);

fn print_files(paths: Arguments) -> u8 {
    if !paths.is_empty() {
        return run_on_paths("cat", paths, print_file);
    }
    match copy(STDIN, STDOUT) {
        Ok(()) => EXIT_SUCCESS,
        Err(errno) => {
            report("cat", c"standard input", errno);
            EXIT_FAILURE
        }
    }
}

fn print_file(path: &CStr) -> Result<(), Errno> {
    let file = OpenFile::open(path, OpenFlags::READ_ONLY)?;
    copy(file.fd(), STDOUT)
}
