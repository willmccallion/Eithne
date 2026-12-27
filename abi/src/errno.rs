//! Error numbers and how a system call result is packed into one register.

numbered_enum! {
    /// Why a system call failed.
    Errno: u16 {
        /// The operation is not permitted on this object.
        PermissionDenied = 1,
        /// No such file, directory or process.
        NotFound = 2,
        /// A signal arrived before the call could finish.
        Interrupted = 4,
        /// A device or an internal invariant failed.
        Io = 5,
        /// A program's arguments do not fit on its stack.
        ArgumentsTooLong = 7,
        /// The file is not a program this kernel can run.
        NotExecutable = 8,
        /// The caller has no matching child process.
        NoChildren = 10,
        /// Out of memory or table space.
        NoMemory = 12,
        /// A pointer leads to memory the program cannot use that way.
        BadAddress = 14,
        /// The path already exists.
        AlreadyExists = 17,
        /// A path component is not a directory.
        NotADirectory = 20,
        /// The operation needs a file but found a directory.
        IsADirectory = 21,
        /// An argument is malformed or out of range.
        InvalidArgument = 22,
        /// The device is full.
        NoSpace = 28,
        /// The pipe has no reader left.
        BrokenPipe = 32,
        /// A path component is longer than [`NAME_MAX`](crate::NAME_MAX).
        NameTooLong = 36,
        /// There is no system call with this number.
        InvalidSyscall = 38,
    }
}

/// What a system call returns.
pub type SyscallResult = Result<usize, Errno>;

/// Raw return values from here up to `usize::MAX` are negated error numbers.
const FIRST_ERROR: usize = usize::MAX - 4094;

/// Packs a result into the return register: errors become negative numbers.
#[must_use]
pub const fn encode_result(result: SyscallResult) -> usize {
    match result {
        Ok(value) => value,
        Err(errno) => (errno.number() as usize).wrapping_neg(),
    }
}

/// Unpacks a return register written by [`encode_result`].
///
/// An error number this crate does not know is reported as [`Errno::Io`].
///
/// # Errors
///
/// Returns the error the kernel reported.
pub const fn decode_result(raw: usize) -> SyscallResult {
    if raw < FIRST_ERROR {
        return Ok(raw);
    }
    match Errno::from_number(raw.wrapping_neg() as u16) {
        Some(errno) => Err(errno),
        None => Err(Errno::Io),
    }
}

#[cfg(test)]
mod tests {
    use super::{Errno, FIRST_ERROR, decode_result, encode_result};

    #[test]
    fn successful_values_survive_the_round_trip() {
        for value in [0, 1, 4096, FIRST_ERROR - 1] {
            assert_eq!(decode_result(encode_result(Ok(value))), Ok(value));
        }
    }

    #[test]
    fn errors_survive_the_round_trip() {
        for errno in [Errno::PermissionDenied, Errno::InvalidSyscall] {
            assert_eq!(decode_result(encode_result(Err(errno))), Err(errno));
        }
    }

    #[test]
    fn errors_are_encoded_as_negative_numbers() {
        assert_eq!(encode_result(Err(Errno::Interrupted)).cast_signed(), -4);
    }

    #[test]
    fn unknown_error_numbers_decode_as_io() {
        assert_eq!(decode_result(FIRST_ERROR), Err(Errno::Io));
    }
}
