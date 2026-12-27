//! Lists directories.

#![no_std]
#![no_main]

use core::ffi::CStr;

use libsys::file::read_directory;
use libsys::io::{CLR_BLUE, CLR_RESET, print, print_bytes};
use libsys::program::{Arguments, run_on_paths};
use libsys::{Errno, FileType, entry_point};

entry_point!(list_directories);

fn list_directories(paths: Arguments) -> u8 {
    if paths.is_empty() {
        run_on_paths("ls", [c"."], list_directory)
    } else {
        run_on_paths("ls", paths, list_directory)
    }
}

fn list_directory(path: &CStr) -> Result<(), Errno> {
    for entry in read_directory(path)? {
        if entry.file_type == FileType::Directory {
            print(CLR_BLUE);
            print_bytes(entry.name());
            print("/");
            print(CLR_RESET);
        } else {
            print_bytes(entry.name());
        }
        print("\n");
    }
    Ok(())
}
