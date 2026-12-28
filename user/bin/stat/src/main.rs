//! Describes files.

#![no_std]
#![no_main]

use core::ffi::CStr;

use libsys::file::sys_stat;
use libsys::io::{print, print_num, println, report_usage};
use libsys::process::EXIT_FAILURE;
use libsys::program::{Arguments, run_on_paths};
use libsys::{Errno, FileType, entry_point};

entry_point!(describe_files);

fn describe_files(paths: Arguments) -> u8 {
    if paths.is_empty() {
        report_usage("stat", "<path> ...");
        return EXIT_FAILURE;
    }
    run_on_paths("stat", paths, describe_file)
}

fn describe_file(path: &CStr) -> Result<(), Errno> {
    let stat = sys_stat(path)?;
    print("  type:  ");
    println(type_name(stat.file_type));
    print("  size:  ");
    print_num(stat.size);
    print("\n  inode: ");
    print_num(stat.inode);
    print("\n");
    Ok(())
}

const fn type_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Regular => "file",
        FileType::Directory => "dir",
        FileType::CharDevice => "cdev",
        FileType::BlockDevice => "bdev",
        FileType::Pipe => "fifo",
        FileType::Symlink => "link",
        FileType::Socket => "sock",
    }
}
