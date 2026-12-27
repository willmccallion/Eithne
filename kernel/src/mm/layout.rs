//! Kernel virtual memory layout constants.
//!
//! Defines the virtual address space partitioning between kernel and user space.

use super::addr::VirtAddr;

/// Start of the kernel's virtual address space (the x86_64 upper half).
pub const KERNEL_VIRT_BASE: u64 = 0xFFFF_8000_0000_0000;

/// First address past the half that programs can use.
pub const USER_SPACE_END: VirtAddr = VirtAddr::new(0x0000_8000_0000_0000);
