//! The machine's memory and what the kernel and its programs have of it.

pub mod addr;
pub mod frame;
mod heap;
pub mod heap_range;
pub mod layout;
pub mod memory_map;
pub mod user_memory;
