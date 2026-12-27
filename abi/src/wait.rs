//! How a process ended, as reported by `wait4`.

use crate::Signal;

const SIGNAL_MASK: i32 = 0x7F;
const EXIT_CODE_SHIFT: u32 = 8;

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
            Self::Exited(code) => (code as i32) << EXIT_CODE_SHIFT,
            Self::Signaled(signal) => signal.number() as i32,
        }
    }

    /// Unpacks a value written by [`Self::to_raw`], or `None` if its signal
    /// number is unknown.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        let signal_number = (raw & SIGNAL_MASK) as u8;
        if signal_number == 0 {
            return Some(Self::Exited((raw >> EXIT_CODE_SHIFT) as u8));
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
