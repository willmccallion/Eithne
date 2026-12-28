//! Boots eithne in QEMU and drives it over the serial console.
//!
//! `cargo run --release -- boot-test` builds what these tests boot and runs
//! them.

mod console;
mod disk;
mod error;
mod machine;
mod monitor;

pub use disk::PrivateDisk;
pub use error::BootError;
pub use machine::Machine;
pub use xtask::{DiskState, Image, check_disk};
