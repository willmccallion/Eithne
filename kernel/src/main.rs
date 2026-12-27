//! eithne, a kernel that UEFI firmware starts.

#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod boot;
mod console;
mod drivers;
mod fs;
mod mm;
mod panic;
mod process;
mod sched;
mod sync;
mod syscall;
