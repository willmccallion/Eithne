//! The test cases, grouped by the part of the kernel they exercise.

mod addresses;
mod allocation;
mod cpu;
mod descriptors;
mod devices;
mod disk;
mod faults;
mod files;
mod memory;
mod pipes;
mod processes;
mod programs;
mod shortage;
mod signals;

use crate::check::Failure;

/// One test, run in its own process.
pub struct Case {
    pub name: &'static str,
    pub run: fn() -> Result<(), Failure>,
}

/// Lists functions as test cases named after themselves.
macro_rules! cases {
    ($($function:ident),+ $(,)?) => {
        &[$(crate::cases::Case { name: stringify!($function), run: $function }),+]
    };
}
use cases;

pub const SUITES: &[&[Case]] = &[
    addresses::CASES,
    allocation::CASES,
    cpu::CASES,
    descriptors::CASES,
    devices::CASES,
    disk::CASES,
    faults::CASES,
    files::CASES,
    memory::CASES,
    pipes::CASES,
    processes::CASES,
    programs::CASES,
    shortage::CASES,
    signals::CASES,
];
