pub mod traits;

#[cfg(target_arch = "x86_64")]
pub mod x86_64;
#[cfg(target_arch = "x86_64")]
use x86_64 as platform;

use traits::ArchPlatform;

#[cfg(target_arch = "x86_64")]
pub const ARCH_NAME: &str = "x86_64";

pub fn early_init() {
    platform::Platform::early_init();
}

pub fn halt() -> ! {
    platform::Platform::halt()
}

pub fn write_serial(text: &[u8]) {
    platform::Platform::write_serial(text);
}

pub fn init_interrupts() {
    platform::Platform::init_interrupts();
}

pub fn enable_interrupts() {
    platform::Platform::enable_interrupts();
}

pub fn disable_interrupts() {
    platform::Platform::disable_interrupts();
}

/// Execute a single `hlt`-equivalent instruction and return after the next
/// interrupt.  Used by the idle task to avoid busy-spinning.
pub fn halt_once() {
    platform::Platform::halt_once();
}

/// Set up the higher-half direct mapping of all physical memory.
pub fn init_higher_half(max_phys: u64) {
    platform::Platform::init_higher_half(max_phys);
}

/// Snapshot the boot page table so new address spaces get clean kernel
/// mappings without user-space contamination.
///
/// Must be called after `init_higher_half` but before any user processes.
pub fn save_boot_mappings() {
    #[cfg(target_arch = "x86_64")]
    x86_64::paging::save_boot_mappings();
}

/// Initialize the fast system call interface.
pub fn init_syscalls() {
    platform::Platform::init_syscalls();
}

/// Update the kernel RSP used on syscall/exception entry for the current task.
pub fn set_syscall_stack(rsp_top: u64) {
    platform::Platform::set_syscall_stack(rsp_top);
}

/// Enable serial port receive interrupts.
pub fn enable_serial_rx() {
    platform::Platform::enable_serial_rx();
}
