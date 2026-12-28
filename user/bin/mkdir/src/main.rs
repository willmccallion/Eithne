//! Creates directories.

#![no_std]
#![no_main]

use libsys::entry_point;
use libsys::file::sys_mkdir;
use libsys::io::report_usage;
use libsys::process::EXIT_FAILURE;
use libsys::program::{Arguments, run_on_paths};

entry_point!(create_directories);

fn create_directories(paths: Arguments) -> u8 {
    if paths.is_empty() {
        report_usage("mkdir", "<path> ...");
        return EXIT_FAILURE;
    }
    run_on_paths("mkdir", paths, sys_mkdir)
}
