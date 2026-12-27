//! eithne `ls` utility -- list directory contents.

#![no_std]
#![no_main]

use core::mem::MaybeUninit;
use core::slice;

use libsys::io::{CLR_BLUE, CLR_RESET, print, print_bytes, print_error};
use libsys::path::bytes_to_str;
use libsys::syscall::{sys_exit, sys_readdir};
use libsys::{DirEntry, FileType};

const MAX_ENTRIES: usize = 64;

/// Extract the argument at `index` from the argv array.
const unsafe fn get_arg(argv: *const *const u8, index: usize) -> Option<&'static [u8]> {
    let ptr = unsafe { *argv.add(index) };
    if ptr.is_null() {
        return None;
    }
    let mut len = 0;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        Some(slice::from_raw_parts(ptr, len))
    }
}

/// List the contents of a directory.
#[allow(clippy::large_stack_arrays)]
fn list_dir(path: &[u8]) {
    let mut buffer = [const { MaybeUninit::<DirEntry>::uninit() }; MAX_ENTRIES];
    let entries = match sys_readdir(bytes_to_str(path), &mut buffer) {
        Ok(entries) => entries,
        Err(errno) => {
            print_error("ls", -(errno.number() as isize));
            return;
        }
    };

    for entry in entries {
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
}

/// Entry point.
#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) -> ! {
    if argc <= 1 {
        list_dir(b".");
    } else if let Some(arg) = unsafe { get_arg(argv, 1) } {
        list_dir(arg);
    }
    sys_exit(0);
}
