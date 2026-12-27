//! eithne, a kernel that UEFI firmware starts.

#![no_std]
#![no_main]
#![feature(alloc_error_handler)]

extern crate alloc;

mod arch;
mod boot;
mod console;
mod drivers;
mod fs;
mod mm;
mod panic;
mod power;
mod process;
mod sched;
mod sync;
mod syscall;
