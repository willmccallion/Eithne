//! Everything that depends on the CPU.

pub mod context;
pub mod cpu;
mod exception;
mod gdt;
mod idt;
mod interrupts;
mod page_table;
pub mod paging;
pub mod port;
pub mod serial;
pub mod syscall;
pub mod trap_frame;

/// Handle system calls, exceptions and interrupts from here on.
pub fn init_interrupts() {
    gdt::init();
    idt::init();
    syscall::init();
    interrupts::init();
    serial::enable_interrupt();
    // SAFETY: there is a handler for every interrupt now.
    unsafe { cpu::enable_interrupts() };
}
