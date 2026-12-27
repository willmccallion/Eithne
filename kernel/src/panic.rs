use core::hint::spin_loop;
use core::panic::PanicInfo;

use crate::println;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    println!("[eithne] KERNEL PANIC: {}", info);
    loop {
        spin_loop();
    }
}
