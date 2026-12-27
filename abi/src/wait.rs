//! How a process ended, as reported by `wait4`.

use crate::Signal;

const SIGNAL_MASK: u8 = 0x7F;

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub enum WaitStatus {
    /// It called `exit` with this code.
    Exited(u8),
    /// A signal ended it.
    Signaled(Signal),
}

impl WaitStatus {
    /// Packs the status the way Unix does: exit code in bits 8 to 15, signal
    /// number in bits 0 to 6.
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        match self {
            Self::Exited(code) => i32::from_le_bytes([0, code, 0, 0]),
            Self::Signaled(signal) => i32::from_le_bytes([signal.number(), 0, 0, 0]),
        }
    }

    /// Unpacks a value written by [`Self::to_raw`], or `None` if its signal
    /// number is unknown.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        let [signal_bits, exit_code, ..] = raw.to_le_bytes();
        let signal_number = signal_bits & SIGNAL_MASK;
        if signal_number == 0 {
            return Some(Self::Exited(exit_code));
        }
        match Signal::from_number(signal_number) {
            Some(signal) => Some(Self::Signaled(signal)),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WaitStatus;
    use crate::Signal;

    #[test]
    fn statuses_survive_the_round_trip() {
        let statuses = [
            WaitStatus::Exited(0),
            WaitStatus::Exited(255),
            WaitStatus::Signaled(Signal::Kill),
        ];
        for status in statuses {
            assert_eq!(WaitStatus::from_raw(status.to_raw()), Some(status));
        }
    }

    #[test]
    fn exit_code_is_stored_above_the_signal_bits() {
        assert_eq!(WaitStatus::Exited(1).to_raw(), 0x100);
    }

    #[test]
    fn unknown_signal_numbers_are_rejected() {
        assert_eq!(WaitStatus::from_raw(0x7F), None);
    }
}
