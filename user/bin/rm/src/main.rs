//! Removes files.

#![no_std]
#![no_main]

use libsys::entry_point;
use libsys::file::sys_unlink;
use libsys::io::report_usage;
use libsys::process::EXIT_FAILURE;
use libsys::program::{Arguments, run_on_paths};

entry_point!(remove_files);

fn remove_files(paths: Arguments) -> u8 {
    if paths.is_empty() {
        report_usage("rm", "<path> ...");
        return EXIT_FAILURE;
    }
    run_on_paths("rm", paths, sys_unlink)
}
