//! Which signals a process has waiting, and what it does about them.

use abi::{MaskChange, Signal, SignalAction, SignalResponse, SignalSet};

/// One more than the highest signal number.
const SIGNAL_COUNT: usize = 32;

/// The signals of one process.
#[derive(Debug, Clone)]
pub struct SignalState {
    pending: SignalSet,
    blocked: SignalSet,
    actions: [SignalAction; SIGNAL_COUNT],
}

/// What a process has to do about a signal that it does not ignore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// End because of this signal.
    Terminate(Signal),
    /// Call a function.
    Call(HandlerCall),
}

/// A call to a signal handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandlerCall {
    /// The argument of the handler.
    pub signal: Signal,
    /// The handler's address.
    pub handler: usize,
    /// Where the handler returns to.
    pub restorer: usize,
    /// The set to block again once the handler is done.
    pub blocked_before: SignalSet,
}

impl SignalState {
    /// No signals waiting or blocked, and the default action for each.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pending: SignalSet::EMPTY,
            blocked: SignalSet::EMPTY,
            actions: [SignalAction::DEFAULT; SIGNAL_COUNT],
        }
    }

    /// The state for a new child of this process, which gets everything but
    /// the waiting signals.
    #[must_use]
    pub fn for_child(&self) -> Self {
        Self {
            pending: SignalSet::EMPTY,
            ..self.clone()
        }
    }

    /// Forgets the handlers, which are part of a program that is about to be
    /// replaced.
    pub fn forget_handlers(&mut self) {
        for signal in (0..SIGNAL_COUNT as u8).filter_map(Signal::from_number) {
            if matches!(self.action(signal).response(), SignalResponse::Call(_)) {
                self.set_action(signal, SignalAction::DEFAULT);
            }
        }
    }

    /// Adds a signal to those waiting, unless the process ignores it. It stays
    /// there while it is blocked.
    pub const fn post(&mut self, signal: Signal) {
        if !self.ignores(signal) {
            self.pending = self.pending.with(signal);
        }
    }

    /// Adds a signal that the process has to act on before it can go on. If it
    /// ignores or blocks the signal, that ends it.
    pub const fn force(&mut self, signal: Signal) {
        if self.ignores(signal) || self.blocked.contains(signal) {
            self.set_action(signal, SignalAction::DEFAULT);
            self.set_blocked(self.blocked.without(signal));
        }
        self.post(signal);
    }

    /// Whether a signal is waiting that is not blocked.
    #[must_use]
    pub const fn has_deliverable(&self) -> bool {
        self.next_deliverable().is_some()
    }

    /// Takes the next signal that the process has to act on. A handler's
    /// signal is blocked until [`set_blocked`](Self::set_blocked) undoes that.
    pub const fn take_next_delivery(&mut self) -> Option<Delivery> {
        let Some(signal) = self.next_deliverable() else {
            return None;
        };
        self.pending = self.pending.without(signal);
        let action = self.action(signal);
        let SignalResponse::Call(handler) = action.response() else {
            return Some(Delivery::Terminate(signal));
        };
        let blocked_before = self.blocked;
        self.set_blocked(blocked_before.union(action.blocked).with(signal));
        Some(Delivery::Call(HandlerCall {
            signal,
            handler,
            restorer: action.restorer,
            blocked_before,
        }))
    }

    /// The action for `signal`.
    #[must_use]
    pub const fn action(&self, signal: Signal) -> SignalAction {
        self.actions[signal.number() as usize]
    }

    /// Changes the action for `signal`. Has no effect on [`Signal::Kill`].
    pub const fn set_action(&mut self, signal: Signal, action: SignalAction) {
        if !matches!(signal, Signal::Kill) {
            self.actions[signal.number() as usize] = action;
        }
        if self.ignores(signal) {
            self.pending = self.pending.without(signal);
        }
    }

    const fn ignores(&self, signal: Signal) -> bool {
        match self.action(signal).response() {
            SignalResponse::Default => !ends_process(signal),
            SignalResponse::Ignore => true,
            SignalResponse::Call(_) => false,
        }
    }

    /// The blocked signals.
    #[must_use]
    pub const fn blocked(&self) -> SignalSet {
        self.blocked
    }

    /// Blocks `signals` and no others. [`Signal::Kill`] cannot be blocked.
    pub const fn set_blocked(&mut self, signals: SignalSet) {
        self.blocked = signals.without(Signal::Kill);
    }

    /// Changes the blocked signals.
    pub const fn change_blocked(&mut self, change: MaskChange, signals: SignalSet) {
        self.set_blocked(match change {
            MaskChange::Block => self.blocked.union(signals),
            MaskChange::Unblock => self.blocked.difference(signals),
            MaskChange::Replace => signals,
        });
    }

    const fn next_deliverable(&self) -> Option<Signal> {
        self.pending.difference(self.blocked).first()
    }
}

impl Default for SignalState {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a signal ends a process that has not asked for anything else.
const fn ends_process(signal: Signal) -> bool {
    !matches!(signal, Signal::ChildExited)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HANDLER: usize = 0x1000;
    const RESTORER: usize = 0x2000;

    fn state_with_handler(signal: Signal) -> SignalState {
        let mut state = SignalState::new();
        state.set_action(signal, SignalAction::call(HANDLER, RESTORER));
        state
    }

    fn called_signal(delivery: Option<Delivery>) -> Option<Signal> {
        match delivery {
            Some(Delivery::Call(call)) => Some(call.signal),
            _ => None,
        }
    }

    #[test]
    fn default_action_ends_the_process() {
        let mut state = SignalState::new();
        state.post(Signal::Terminate);
        assert_eq!(
            state.take_next_delivery(),
            Some(Delivery::Terminate(Signal::Terminate))
        );
        assert_eq!(state.take_next_delivery(), None);
    }

    #[test]
    fn an_ended_child_is_no_reason_to_act() {
        let mut state = SignalState::new();
        state.post(Signal::ChildExited);
        assert!(!state.has_deliverable());
    }

    #[test]
    fn ignored_signals_do_not_wait() {
        let mut state = SignalState::new();
        state.set_action(Signal::Interrupt, SignalAction::IGNORE);
        state.post(Signal::Interrupt);
        assert!(!state.has_deliverable());
    }

    #[test]
    fn ignoring_a_signal_drops_one_that_is_waiting() {
        let mut state = SignalState::new();
        state.post(Signal::Interrupt);
        state.set_action(Signal::Interrupt, SignalAction::IGNORE);
        assert!(!state.has_deliverable());
    }

    #[test]
    fn a_new_program_does_not_learn_of_an_earlier_child() {
        let mut state = state_with_handler(Signal::ChildExited);
        state.post(Signal::ChildExited);
        state.forget_handlers();
        assert!(!state.has_deliverable());
    }

    #[test]
    fn a_handler_is_called_with_its_signal() {
        let mut state = state_with_handler(Signal::Interrupt);
        state.post(Signal::Interrupt);
        assert_eq!(
            state.take_next_delivery(),
            Some(Delivery::Call(HandlerCall {
                signal: Signal::Interrupt,
                handler: HANDLER,
                restorer: RESTORER,
                blocked_before: SignalSet::EMPTY,
            }))
        );
    }

    #[test]
    fn a_signal_waits_while_its_handler_runs() {
        let mut state = state_with_handler(Signal::Interrupt);
        state.post(Signal::Interrupt);
        let _ = state.take_next_delivery();
        state.post(Signal::Interrupt);
        assert!(!state.has_deliverable());

        state.set_blocked(SignalSet::EMPTY);
        assert_eq!(
            called_signal(state.take_next_delivery()),
            Some(Signal::Interrupt)
        );
    }

    #[test]
    fn a_handler_can_block_other_signals() {
        let mut state = SignalState::new();
        let mut action = SignalAction::call(HANDLER, RESTORER);
        action.blocked = SignalSet::EMPTY.with(Signal::Terminate);
        state.set_action(Signal::Interrupt, action);
        state.post(Signal::Interrupt);
        let _ = state.take_next_delivery();

        state.post(Signal::Terminate);
        assert!(!state.has_deliverable());
    }

    #[test]
    fn a_forced_signal_reaches_its_handler() {
        let mut state = state_with_handler(Signal::SegmentationFault);
        state.force(Signal::SegmentationFault);
        assert_eq!(
            called_signal(state.take_next_delivery()),
            Some(Signal::SegmentationFault)
        );
    }

    #[test]
    fn a_forced_signal_ends_a_process_that_ignores_it() {
        let mut state = SignalState::new();
        state.set_action(Signal::SegmentationFault, SignalAction::IGNORE);
        state.force(Signal::SegmentationFault);
        assert_eq!(
            state.take_next_delivery(),
            Some(Delivery::Terminate(Signal::SegmentationFault))
        );
    }

    #[test]
    fn a_forced_signal_ends_a_process_that_blocks_it() {
        let mut state = state_with_handler(Signal::SegmentationFault);
        state.set_blocked(SignalSet::EMPTY.with(Signal::SegmentationFault));
        state.force(Signal::SegmentationFault);
        assert_eq!(
            state.take_next_delivery(),
            Some(Delivery::Terminate(Signal::SegmentationFault))
        );
    }

    #[test]
    fn kill_can_be_neither_blocked_nor_caught() {
        let mut state = state_with_handler(Signal::Kill);
        state.set_blocked(SignalSet::EMPTY.with(Signal::Kill));
        state.post(Signal::Kill);
        assert_eq!(
            state.take_next_delivery(),
            Some(Delivery::Terminate(Signal::Kill))
        );
    }

    #[test]
    fn blocked_signals_can_be_changed_one_by_one() {
        let interrupt = SignalSet::EMPTY.with(Signal::Interrupt);
        let terminate = SignalSet::EMPTY.with(Signal::Terminate);
        let mut state = SignalState::new();
        state.change_blocked(MaskChange::Replace, interrupt);
        state.change_blocked(MaskChange::Block, terminate);
        assert_eq!(state.blocked(), interrupt.union(terminate));
        state.change_blocked(MaskChange::Unblock, interrupt);
        assert_eq!(state.blocked(), terminate);
    }

    #[test]
    fn a_new_program_keeps_only_ignored_signals() {
        let mut state = state_with_handler(Signal::Interrupt);
        state.set_action(Signal::BrokenPipe, SignalAction::IGNORE);
        state.forget_handlers();
        assert_eq!(state.action(Signal::Interrupt), SignalAction::DEFAULT);
        assert_eq!(state.action(Signal::BrokenPipe), SignalAction::IGNORE);
    }

    #[test]
    fn a_child_starts_without_waiting_signals() {
        let mut state = state_with_handler(Signal::Interrupt);
        state.post(Signal::Interrupt);
        let child = state.for_child();
        assert!(!child.has_deliverable());
        assert_eq!(
            child.action(Signal::Interrupt),
            state.action(Signal::Interrupt)
        );
    }
}
