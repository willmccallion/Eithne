//! eithne `stat` utility -- display file status.

#![no_std]
#![no_main]

use core::slice;

use libsys::FileType;
use libsys::io::{print, print_bytes, print_error, print_num, println};
use libsys::path::bytes_to_str;
use libsys::syscall::{sys_exit, sys_stat};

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

/// Print stat information for a single path.
fn stat_path(path: &[u8]) {
    let stat = match sys_stat(bytes_to_str(path)) {
        Ok(stat) => stat,
        Err(errno) => {
            print("stat: ");
            print_bytes(path);
            print(": ");
            print_error("failed", -(errno.number() as isize));
            return;
        }
    };

    print("  type:  ");
    println(type_name(stat.file_type));
    print("  size:  ");
    print_num(stat.size);
    print("\n");
    print("  inode: ");
    print_num(stat.inode);
    print("\n");
}

const fn type_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Regular => "file",
        FileType::Directory => "dir",
        FileType::CharDevice => "cdev",
        FileType::BlockDevice => "bdev",
        FileType::Pipe => "fifo",
    }
}

/// Entry point.
#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) -> ! {
    if argc <= 1 {
        println("usage: stat <path> ...");
        sys_exit(1);
    }

    let mut i = 1;
    while i < argc {
        if let Some(arg) = unsafe { get_arg(argv, i) } {
            stat_path(arg);
        }
        i += 1;
    }
    sys_exit(0);
}
