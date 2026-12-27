use core::panic::PanicInfo;

use crate::arch::cpu::halt;
use crate::println;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    println!("[eithne] KERNEL PANIC: {}", info);
    halt()
}
