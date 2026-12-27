//! The machine that the kernel runs on. The rest of the kernel names these
//! modules without saying which machine it is.

mod x86_64;

pub use x86_64::{cpu, gdt, init_interrupts, io, paging, serial, syscall};
