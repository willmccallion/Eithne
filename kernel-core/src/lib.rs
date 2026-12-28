//! Kernel logic that does not depend on the hardware, so it can be tested on
//! the host.

#![no_std]
#![feature(allocator_api, vec_push_within_capacity)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod addr;
pub mod ansi;
pub mod arguments;
pub mod block_device;
pub mod buddy;
pub mod elf;
pub mod ext2;
pub mod fallible;
pub mod fd_table;
pub mod file_system;
pub mod input;
pub mod keyboard;
mod little_endian;
mod paged_bytes;
pub mod path;
pub mod pe;
pub mod ram_tree;
pub mod ring_buffer;
pub mod share_counts;
pub mod signal;
pub mod terminal;
