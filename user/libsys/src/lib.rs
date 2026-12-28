//! The library that every eithne program is built on: system calls, a heap, and
//! the way from the kernel to the program's own code and back.

#![no_std]

extern crate alloc;

mod allocator;
pub mod file;
pub mod io;
pub mod memory;
pub mod power;
pub mod process;
pub mod program;
pub mod signal;
pub mod syscall;

use core::arch::naked_asm;
use core::panic::PanicInfo;

pub use abi::{
    DirEntry, Errno, FileType, MaskChange, OpenFlags, Signal, SignalAction, SignalSet, Stat,
    Syscall, WaitStatus,
};

use file::{STDERR, write_all};
use process::{EXIT_FAILURE, sys_exit};

/// Where the kernel starts a program. [`entry_point`] defines `main`.
#[unsafe(no_mangle)]
#[unsafe(naked)]
extern "C" fn _start() -> ! {
    naked_asm!("call main", "ud2")
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    // There is nowhere to report that this failed too.
    let _ = write_all(STDERR, b"panic!\n");
    sys_exit(EXIT_FAILURE)
}
