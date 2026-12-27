//! Boots eithne in QEMU and drives it over the serial console.
//!
//! `make boot-test` builds the disk images these tests boot and runs them.

mod console;
mod error;
mod machine;

pub use error::BootError;
pub use machine::{Image, Machine};
