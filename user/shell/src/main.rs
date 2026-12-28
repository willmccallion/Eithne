//! eithne's shell.

#![no_std]
#![no_main]

extern crate alloc;

mod builtins;
mod line;
mod run;
mod syntax;

use libsys::io::{CLR_CYAN, CLR_RED, CLR_RESET, eprintln, print};
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS, sys_setforeground};
use libsys::program::Arguments;
use libsys::signal::{call_handler, sys_sigaction};
use libsys::{Errno, Signal, entry_point};

use line::read_line;
use run::run;
use syntax::parse;

/// Handles Ctrl+C at the prompt. It interrupts the read that `read_line` waits
/// in, which is all that has to happen.
const extern "C" fn give_up_line(_signal: i32) {}

entry_point!(serve_user);

fn serve_user(_arguments: Arguments) -> u8 {
    match run_lines() {
        Ok(()) => EXIT_SUCCESS,
        Err(errno) => {
            print_error(errno.name());
            EXIT_FAILURE
        }
    }
}

/// Run each line until there are no more.
fn run_lines() -> Result<(), Errno> {
    sys_sigaction(Signal::Interrupt, &call_handler(give_up_line))?;
    print(CLR_CYAN);
    print("eithne");
    print(CLR_RESET);
    print(" shell v0.2\n\n");

    loop {
        // Whatever the last line or an earlier shell started, Ctrl+C is for the
        // prompt again.
        sys_setforeground(None)?;
        let Some(line) = read_line()? else {
            return Ok(());
        };
        match parse(&line) {
            Ok(commands) => run(&commands),
            Err(error) => print_error(error.message()),
        }
    }
}

fn print_error(message: &str) {
    eprintln(&[
        CLR_RED.as_bytes(),
        b"error",
        CLR_RESET.as_bytes(),
        b": ",
        message.as_bytes(),
    ]);
}
