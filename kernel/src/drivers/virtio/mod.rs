//! Devices that are made for virtual machines.

mod blk;
mod transport;

pub use blk::{disk, init};

/// Why a device cannot be used.
#[derive(Debug)]
enum SetupError {
    /// The device does not say where all of its registers are.
    MissingStructure,
    ResetTimedOut,
    /// The device is from before version 1 of the standard.
    TooOld,
    FeaturesRefused,
    QueueTooSmall,
    NoMemory,
}
