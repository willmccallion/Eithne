//! System calls that send signals and say what to do about them.

use abi::{Errno, MaskChange, Signal, SignalAction, SignalResponse, SignalSet, SyscallResult};

use crate::mm::layout::USER_SPACE_END;
use crate::mm::user_memory::UserPtr;
use crate::process::with_current_process;
use crate::sched::{self, TaskId};

/// `sys_kill(pid, sig) -> 0`
pub fn sys_kill(args: &[usize; 6]) -> SyscallResult {
    let pid = TaskId(args[0] as u64);
    let signal = parse_signal(args[1])?;
    if pid == TaskId::FIRST {
        // It looks after all the others, so none of them may end it.
        return Err(Errno::PermissionDenied);
    }
    if sched::send_signal_to(pid, signal) {
        Ok(0)
    } else {
        Err(Errno::NotFound)
    }
}

/// `sys_sigaction(sig, new_act_ptr, old_act_ptr) -> 0`
pub fn sys_sigaction(args: &[usize; 6]) -> SyscallResult {
    let signal = parse_signal(args[0])?;
    let user_new = UserPtr::<SignalAction>::optional(args[1]);
    let user_old = UserPtr::<SignalAction>::optional(args[2]);

    if signal == Signal::Kill {
        return Err(Errno::InvalidArgument);
    }
    let new_action = user_new.map(UserPtr::read).transpose()?;
    if new_action.is_some_and(calls_outside_user_space) {
        return Err(Errno::BadAddress);
    }

    let old_action = with_current_process(|process| {
        let old_action = process.signals.action(signal);
        if let Some(new_action) = new_action {
            process.signals.set_action(signal, new_action);
        }
        Ok(old_action)
    })?;
    if let Some(user_old) = user_old {
        user_old.write(&old_action)?;
    }
    Ok(0)
}

const fn calls_outside_user_space(action: SignalAction) -> bool {
    match action.response() {
        SignalResponse::Call(handler) => handler as u64 >= USER_SPACE_END.as_u64(),
        SignalResponse::Default | SignalResponse::Ignore => false,
    }
}

fn parse_signal(argument: usize) -> Result<Signal, Errno> {
    u8::try_from(argument)
        .ok()
        .and_then(Signal::from_number)
        .ok_or(Errno::InvalidArgument)
}

/// `sys_sigprocmask(how, set_ptr, oldset_ptr) -> 0`
pub fn sys_sigprocmask(args: &[usize; 6]) -> SyscallResult {
    let change = MaskChange::from_number(args[0]).ok_or(Errno::InvalidArgument)?;
    let user_new = UserPtr::<SignalSet>::optional(args[1]);
    let user_old = UserPtr::<SignalSet>::optional(args[2]);

    let new_mask = user_new.map(UserPtr::read).transpose()?;
    let old_mask = with_current_process(|process| {
        let old_mask = process.signals.blocked();
        if let Some(new_mask) = new_mask {
            process.signals.change_blocked(change, new_mask);
        }
        Ok(old_mask)
    })?;
    if let Some(user_old) = user_old {
        user_old.write(&old_mask)?;
    }
    Ok(0)
}
