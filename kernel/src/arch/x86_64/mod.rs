pub mod context;
pub mod cpu;
mod exception;
mod gdt;
mod idt;
mod interrupts;
pub mod io;
mod page_table;
pub mod paging;
pub mod serial;
pub mod syscall;
pub mod trap_frame;

use crate::println;

/// Take interrupts and exceptions from here on.
pub fn init_interrupts() {
    gdt::init();
    idt::init();
    interrupts::init_pic();
    println!("[arch] enabling interrupts");
    // SAFETY: there is a handler for every interrupt now.
    unsafe { cpu::enable_interrupts() };
}
