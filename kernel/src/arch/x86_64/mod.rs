pub mod boot;
pub mod cpu;
mod exception;
pub mod gdt;
pub mod idt;
pub mod interrupts;
pub mod io;
mod page_table;
pub mod paging;
pub mod serial;
pub mod syscall;

pub use paging::AddressSpace;

use core::arch::asm;

use super::traits::ArchPlatform;
use crate::println;

pub struct Platform;

impl ArchPlatform for Platform {
    fn early_init() {
        serial::init();
    }

    fn init_interrupts() {
        gdt::init();
        idt::init();
        interrupts::init_pic();
        println!("[arch] enabling interrupts");
        unsafe { asm!("sti", options(nomem, nostack)) };
    }

    fn halt() -> ! {
        loop {
            unsafe {
                asm!("hlt");
            }
        }
    }

    fn enable_interrupts() {
        unsafe {
            asm!("sti", options(nomem, nostack));
        }
    }

    fn disable_interrupts() {
        unsafe {
            asm!("cli", options(nomem, nostack));
        }
    }

    fn write_serial(text: &[u8]) {
        serial::write(text);
    }

    fn arch_name() -> &'static str {
        "x86_64"
    }

    fn halt_once() {
        cpu::halt_once();
    }

    fn init_higher_half(max_phys: u64) {
        paging::init_higher_half(max_phys);
    }

    fn init_syscalls() {
        syscall::init();
    }

    fn set_syscall_stack(rsp_top: u64) {
        syscall::set_syscall_stack(rsp_top);
    }

    fn enable_serial_rx() {
        serial::enable_rx_interrupt();
    }
}
