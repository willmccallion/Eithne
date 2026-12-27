//! eithne self-test, run as the first process by the boot tests.
//!
//! Every case runs in a child process of its own, so a case that crashes is
//! reported and the rest still run.

#![no_std]
#![no_main]

extern crate alloc;

mod cases;
mod check;
mod child;

use core::fmt::{self, Write};

use libsys::io::Stdout;
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS};
use libsys::program::Arguments;
use libsys::{WaitStatus, entry_point};

use cases::{Case, SUITES};
use child::run_in_child;

/// What a case exits with if it passes. A process that went astray because the
/// kernel is broken could easily end with 0, but hardly with this.
const PASSED: u8 = 77;

entry_point!(run_all_cases);

fn run_all_cases(_arguments: Arguments) -> u8 {
    report(format_args!("selftest: started\n"));
    for case in SUITES.iter().copied().flatten() {
        report_case(case);
    }
    report(format_args!("selftest: finished\n"));
    EXIT_SUCCESS
}

fn report_case(case: &Case) {
    match run_in_child(|| exit_code(case)) {
        Ok(WaitStatus::Exited(PASSED)) => report(format_args!("{}: ok\n", case.name)),
        Ok(status) => report(format_args!("{}: FAILED, ended as {status:?}\n", case.name)),
        Err(errno) => report(format_args!("{}: FAILED to run, {errno:?}\n", case.name)),
    }
}

fn exit_code(case: &Case) -> u8 {
    match (case.run)() {
        Ok(()) => PASSED,
        Err(failure) => {
            report(format_args!("{}: {failure}\n", case.name));
            EXIT_FAILURE
        }
    }
}

fn report(message: fmt::Arguments<'_>) {
    // The console write has nowhere to report its own failure.
    let _ = Stdout.write_fmt(message);
}
