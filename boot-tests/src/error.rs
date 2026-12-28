use std::error::Error;
use std::fmt;
use std::io;

use xtask::TaskError;

/// Why a boot test could not go on.
pub enum BootError {
    /// Something on the host is missing or failed.
    Host {
        /// What the harness was doing.
        attempt: String,
        /// Why it failed.
        source: io::Error,
    },
    /// The machine could not be set up.
    Setup(TaskError),
    /// QEMU did not do what the test asked it to.
    Refused {
        /// The command for QEMU's monitor.
        command: String,
        /// What QEMU said about it.
        answer: String,
    },
    /// The kernel panicked.
    Panicked {
        /// Everything the machine printed.
        transcript: String,
    },
    /// The expected text did not appear in time.
    TimedOut {
        /// The text the test waited for.
        expected: String,
        /// Everything the machine printed.
        transcript: String,
    },
    /// QEMU stopped before the expected text appeared.
    Stopped {
        /// The text the test waited for.
        expected: String,
        /// Everything the machine printed.
        transcript: String,
    },
    /// The machine went on after `poweroff`.
    StillOn {
        /// What it printed instead of stopping.
        output: String,
    },
}

impl BootError {
    pub(crate) fn host(attempt: &str, source: io::Error) -> Self {
        Self::Host {
            attempt: attempt.to_owned(),
            source,
        }
    }
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host { attempt, source } => write!(f, "could not {attempt}: {source}"),
            Self::Setup(error) => write!(f, "could not set up the machine: {error}"),
            Self::Refused { command, answer } => {
                write!(f, "QEMU answered {command:?} with {answer:?}")
            }
            Self::Panicked { transcript } => {
                write!(f, "the kernel panicked; it printed:\n{transcript}")
            }
            Self::TimedOut {
                expected,
                transcript,
            } => write!(f, "{expected:?} never appeared in:\n{transcript}"),
            Self::Stopped {
                expected,
                transcript,
            } => write!(
                f,
                "QEMU stopped before {expected:?}; it printed:\n{transcript}"
            ),
            Self::StillOn { output } => {
                write!(f, "the machine went on after poweroff, with:\n{output}")
            }
        }
    }
}

/// Same as [`Display`](fmt::Display), so that a failed test prints a readable
/// transcript.
impl fmt::Debug for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for BootError {}
