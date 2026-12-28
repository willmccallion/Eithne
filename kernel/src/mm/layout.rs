//! What is where in the virtual address space.

use super::addr::VirtAddr;

/// Where the kernel maps physical address 0, and all other memory from there
/// on. This is the start of the upper half, which programs cannot use.
pub const DIRECT_MAP_START: VirtAddr = VirtAddr::new(0xFFFF_8000_0000_0000);

/// Where the stacks of the kernel start. They have the last slot of the
/// top-level page table to themselves.
pub const KERNEL_STACKS_START: VirtAddr = VirtAddr::new(0xFFFF_FF80_0000_0000);

/// First address past the half that programs can use.
pub const USER_SPACE_END: VirtAddr = VirtAddr::new(0x0000_8000_0000_0000);
