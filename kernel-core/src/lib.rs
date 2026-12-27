//! Kernel logic that does not depend on the hardware, so it can be tested on
//! the host.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod addr;
pub mod buddy;
pub mod input;
pub mod signal;
