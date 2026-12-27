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

use core::fmt::{Arguments, Write};

use libsys::WaitStatus;
use libsys::io::Stdout;
use libsys::syscall::sys_exit;

use cases::{Case, SUITES};
use child::run_in_child;

const PASSED: WaitStatus = WaitStatus::Exited(0);

#[unsafe(no_mangle)]
extern "C" fn main(_argc: usize, _argv: *const *const u8) -> ! {
    report(format_args!("selftest: started\n"));
    for case in SUITES.iter().copied().flatten() {
        report_case(case);
    }
    report(format_args!("selftest: finished\n"));
    sys_exit(0);
}

fn report_case(case: &Case) {
    match run_in_child(|| exit_code(case)) {
        Ok(PASSED) => report(format_args!("{}: ok\n", case.name)),
        Ok(status) => report(format_args!("{}: FAILED, ended as {status:?}\n", case.name)),
        Err(failure) => report(format_args!("{}: FAILED, {failure}\n", case.name)),
    }
}

fn exit_code(case: &Case) -> u8 {
    match (case.run)() {
        Ok(()) => 0,
        Err(failure) => {
            report(format_args!("{}: {failure}\n", case.name));
            1
        }
    }
}

fn report(message: Arguments<'_>) {
    // The console write has nowhere to report its own failure.
    let _ = Stdout.write_fmt(message);
}
