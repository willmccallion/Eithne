//! What a test case checks and how it fails.

use core::fmt;
use core::panic::Location;

use libsys::Errno;

/// Why a test case failed.
#[derive(Debug)]
pub enum Failure {
    /// A system call that should succeed returned an error.
    Call {
        place: &'static Location<'static>,
        errno: Errno,
    },
    /// Something the case expected was not true.
    Expectation(&'static str),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call { place, errno } => write!(f, "the call at {place} returned {errno:?}"),
            Self::Expectation(expectation) => write!(f, "expected that {expectation}"),
        }
    }
}

impl From<Errno> for Failure {
    /// Remembers where the `?` is that calls this.
    #[track_caller]
    fn from(errno: Errno) -> Self {
        Self::Call {
            place: Location::caller(),
            errno,
        }
    }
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
pub fn failed_with<T>(returned: Result<T, Errno>, errno: Errno) -> bool {
    returned.err() == Some(errno)
}
