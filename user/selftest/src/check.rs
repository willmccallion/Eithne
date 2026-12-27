//! What a test case checks and how it fails.

use core::fmt;

use libsys::{Errno, decode_result};

/// Why a test case failed.
#[derive(Debug)]
pub enum Failure {
    /// A system call that should succeed returned an error.
    Call { name: &'static str, errno: Errno },
    /// Something the case expected was not true.
    Expectation(&'static str),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call { name, errno } => write!(f, "{name} returned {errno:?}"),
            Self::Expectation(expectation) => write!(f, "expected that {expectation}"),
        }
    }
}

/// Requires the system call `name`, which returned `returned`, to have worked.
pub fn succeeds(name: &'static str, returned: isize) -> Result<usize, Failure> {
    decode_result(returned as usize).map_err(|errno| Failure::Call { name, errno })
}

/// Requires `is_true`, described by `expectation`.
pub const fn expect(is_true: bool, expectation: &'static str) -> Result<(), Failure> {
    if is_true {
        Ok(())
    } else {
        Err(Failure::Expectation(expectation))
    }
}

/// Whether a system call returned exactly this error.
pub fn failed_with(returned: isize, errno: Errno) -> bool {
    decode_result(returned as usize) == Err(errno)
}
