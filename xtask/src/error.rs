use std::error::Error;
use std::fmt;
use std::io;
use std::process::ExitStatus;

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
        }
    }
}

impl Error for TaskError {}
