//! Why the kernel cannot start.

use core::fmt;

use abi::Errno;

/// What did not work, in words that follow "cannot", and why.
pub enum BootError {
    Firmware(&'static str, uefi::Error),
    Kernel(&'static str, Errno),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Firmware(attempt, error) => write!(f, "{attempt}: {}", error.status()),
            Self::Kernel(attempt, errno) => write!(f, "{attempt}: {errno:?}"),
        }
    }
}
