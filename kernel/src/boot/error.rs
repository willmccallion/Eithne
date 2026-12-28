//! Why the kernel cannot start.

use core::fmt;

use abi::Errno;
use kernel_core::ext2::MountError;

/// What did not work, in words that follow "cannot", and why.
pub enum BootError {
    Firmware(&'static str, uefi::Error),
    Kernel(&'static str, Errno),
    NoDisk,
    Disk(MountError),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Firmware(attempt, error) => write!(f, "{attempt}: {}", error.status()),
            Self::Kernel(attempt, errno) => write!(f, "{attempt}: {errno:?}"),
            Self::NoDisk => f.write_str("go on without a disk"),
            Self::Disk(error) => write!(f, "use the files on the disk: {error:?}"),
        }
    }
}
