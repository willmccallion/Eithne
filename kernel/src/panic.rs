use core::alloc::Layout;
use core::panic::PanicInfo;

use crate::arch::cpu::halt;
use crate::println;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    println!("[eithne] KERNEL PANIC: {}", info);
    halt()
}

unsafe extern "C" {
    /// This does not exist, so the kernel links only if nothing calls it.
    fn use_kernel_core_fallible_to_allocate() -> !;
}

/// What `alloc` calls when there is no memory, unless the caller handles that.
#[alloc_error_handler]
fn refuse_to_link(_layout: Layout) -> ! {
    // SAFETY: a kernel that could get here does not link.
    unsafe { use_kernel_core_fallible_to_allocate() }
}
