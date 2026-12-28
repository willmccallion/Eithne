use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;

use kernel_core::ext2::MountError;

/// Why a task could not be completed.
#[derive(Debug)]
pub enum TaskError {
    /// Something on this computer is missing or does not work.
    Host {
        /// What was being done.
        attempt: String,
        /// Why it failed.
        source: io::Error,
    },
    /// The environment does not say where the UEFI firmware is.
    MissingFirmware {
        /// The variable that should.
        variable: &'static str,
    },
    /// A program reported a failure.
    Failed {
        /// The program and its arguments.
        command: String,
        /// How it ended.
        status: ExitStatus,
    },
    /// The kernel is larger than it may be.
    KernelTooLarge {
        /// How large it is.
        size_bytes: u64,
        /// How large it may be.
        limit_bytes: u64,
    },
    /// Another task uses the disk.
    DiskInUse {
        /// Where the disk is.
        path: PathBuf,
    },
    /// The disk needs more than a simple repair.
    DamagedDisk {
        /// Where the disk is.
        path: PathBuf,
    },
    /// The files on a disk could not be changed.
    Disk {
        /// What was being done.
        attempt: String,
        /// Why it failed.
        reason: MountError,
    },
}

impl TaskError {
    pub(crate) const fn host(attempt: String, source: io::Error) -> Self {
        Self::Host { attempt, source }
    }
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host { attempt, source } => write!(f, "could not {attempt}: {source}"),
            Self::MissingFirmware { variable } => write!(
                f,
                "{variable} is not set; load the dev shell with `direnv allow` or `nix develop`"
            ),
            Self::Failed { command, status } => write!(f, "{status} from {command}"),
            Self::KernelTooLarge {
                size_bytes,
                limit_bytes,
            } => write!(
                f,
                "the kernel has {size_bytes} bytes, {} more than it may",
                size_bytes - limit_bytes
            ),
            Self::DiskInUse { path } => write!(
                f,
                "{} is in use; turn off the machine that uses it",
                path.display()
            ),
            Self::DamagedDisk { path } => write!(
                f,
                "{0} is damaged or not a disk of eithne; repair it with `e2fsck {0}`, or move it \
                 away to get a new one",
                path.display()
            ),
            Self::Disk { attempt, reason } => write!(f, "could not {attempt}: {reason:?}"),
        }
    }
}

impl Error for TaskError {}
