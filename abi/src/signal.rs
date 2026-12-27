//! Signals and how a process responds to them.

numbered_enum! {
    /// A signal the kernel can deliver to a process.
    Signal: u8 {
        /// Ctrl+C was pressed.
        Interrupt = 2,
        /// The process ran an invalid instruction.
        IllegalInstruction = 4,
        /// The process ran a breakpoint or a single step, meant for a debugger.
        Trap = 5,
        /// An arithmetic error such as a division by zero.
        ArithmeticError = 8,
        /// End the process; it cannot be caught or ignored.
        Kill = 9,
        /// The process touched memory it may not access.
        SegmentationFault = 11,
        /// The process wrote to a pipe that has no reader.
        BrokenPipe = 13,
        /// A polite request to end the process.
        Terminate = 15,
        /// A child process ended.
        ChildExited = 17,
    }
}

/// A set of signals, with one bit for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SignalSet(u32);

impl SignalSet {
    /// No signals.
    pub const EMPTY: Self = Self(0);

    /// This set and `signal`.
    #[must_use]
    pub const fn with(self, signal: Signal) -> Self {
        Self(self.0 | 1 << signal.number())
    }

    /// This set without `signal`.
    #[must_use]
    pub const fn without(self, signal: Signal) -> Self {
        Self(self.0 & !(1 << signal.number()))
    }

    /// Whether `signal` is in this set.
    #[must_use]
    pub const fn contains(self, signal: Signal) -> bool {
        self.0 & 1 << signal.number() != 0
    }

    /// The signals in either set.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The signals in this set that are not in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The signal with the lowest number, unless the set is empty.
    #[must_use]
    pub const fn first(self) -> Option<Signal> {
        Signal::from_number(self.0.trailing_zeros() as u8)
    }
}

/// What a process wants to happen when a signal arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalResponse {
    /// Whatever the signal does by itself, which is mostly to end the process.
    Default,
    /// Nothing.
    Ignore,
    /// Call the function at this address.
    Call(usize),
}

/// The argument of `sigaction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SignalAction {
    /// A function's address or one of the two numbers below.
    handler: usize,
    /// Where the handler returns to: code that calls `sigreturn`.
    pub restorer: usize,
    /// Signals that wait until the handler is done, besides its own.
    pub blocked: SignalSet,
    reserved: u32,
}

const _: () = assert!(size_of::<SignalAction>() == 24);

impl SignalAction {
    const DEFAULT_HANDLER: usize = 0;
    const IGNORE_HANDLER: usize = 1;

    /// Do what the signal does by itself.
    pub const DEFAULT: Self = Self::call(Self::DEFAULT_HANDLER, 0);
    /// Ignore the signal.
    pub const IGNORE: Self = Self::call(Self::IGNORE_HANDLER, 0);

    /// Call the function at `handler`, which returns to `restorer`.
    #[must_use]
    pub const fn call(handler: usize, restorer: usize) -> Self {
        Self {
            handler,
            restorer,
            blocked: SignalSet::EMPTY,
            reserved: 0,
        }
    }

    /// What to do when the signal arrives.
    #[must_use]
    pub const fn response(self) -> SignalResponse {
        match self.handler {
            Self::DEFAULT_HANDLER => SignalResponse::Default,
            Self::IGNORE_HANDLER => SignalResponse::Ignore,
            address => SignalResponse::Call(address),
        }
    }
}

numbered_enum! {
    /// How `sigprocmask` changes the set of blocked signals.
    MaskChange: usize {
        /// Block the given signals too.
        Block = 0,
        /// Stop blocking the given signals.
        Unblock = 1,
        /// Block the given signals and no others.
        Replace = 2,
    }
}

#[cfg(test)]
mod tests {
    use super::{Signal, SignalAction, SignalResponse, SignalSet};

    const TWO_SIGNALS: SignalSet = SignalSet::EMPTY
        .with(Signal::Terminate)
        .with(Signal::Interrupt);

    #[test]
    fn first_is_the_lowest_signal() {
        assert_eq!(TWO_SIGNALS.first(), Some(Signal::Interrupt));
        assert_eq!(SignalSet::EMPTY.first(), None);
    }

    #[test]
    fn signals_can_be_taken_out_again() {
        let one_signal = TWO_SIGNALS.without(Signal::Interrupt);
        assert_eq!(one_signal, SignalSet::EMPTY.with(Signal::Terminate));
        assert_eq!(
            TWO_SIGNALS.difference(one_signal).first(),
            Some(Signal::Interrupt)
        );
    }

    #[test]
    fn actions_say_what_to_do() {
        assert_eq!(SignalAction::DEFAULT.response(), SignalResponse::Default);
        assert_eq!(SignalAction::IGNORE.response(), SignalResponse::Ignore);
        assert_eq!(
            SignalAction::call(0x1000, 0x2000).response(),
            SignalResponse::Call(0x1000)
        );
    }
}
