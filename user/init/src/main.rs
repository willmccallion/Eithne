//! The first program. It starts a shell whenever there is none, and collects
//! the processes whose parents have ended.

#![no_std]
#![no_main]

use core::ffi::CStr;
use core::ptr;

use libsys::file::{STDIN, sys_read};
use libsys::io::{println, report};
use libsys::process::{EXIT_FAILURE, spawn, sys_exec, sys_waitpid};
use libsys::program::Arguments;
use libsys::{Errno, entry_point};

const SHELL: &CStr = c"/bin/shell";

entry_point!(keep_shell_running);

fn keep_shell_running(_arguments: Arguments) -> u8 {
    loop {
        if let Err(errno) = run_shell() {
            report("init", SHELL, errno);
            // The end of another process may make room for a shell.
            if sys_waitpid(None).is_err() {
                return EXIT_FAILURE;
            }
        }
    }
}

/// Start a shell, and collect processes until the shell is one of them.
fn run_shell() -> Result<(), Errno> {
    let shell = spawn(become_shell)?;
    while sys_waitpid(None)?.0 != shell {}
    Ok(())
}

/// Returns only if there is no shell to run, and not before a key is pressed,
/// so that the attempts do not follow each other without end.
fn become_shell() -> u8 {
    let arguments = [SHELL.as_ptr(), ptr::null()];
    report("init", SHELL, sys_exec(SHELL, arguments.as_ptr()));
    println("init: press a key to try again");
    let _ = sys_read(STDIN, &mut [0; 1]);
    EXIT_FAILURE
}
