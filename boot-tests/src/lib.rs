//! Boots eithne in QEMU and drives it over the serial console.
//!
//! `cargo run --release -- boot-test` builds what these tests boot and runs
//! them.

mod console;
mod error;
mod machine;
mod monitor;

pub use error::BootError;
pub use machine::Machine;
pub use xtask::Image;
