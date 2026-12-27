//! Ending a process.

use core::mem::take;

use abi::WaitStatus;

use super::with_current_process;
use crate::sched;

/// End the current process and leave `status` for its parent.
pub fn exit(status: WaitStatus) -> ! {
    // Closing files wakes tasks, so this happens with the scheduler unlocked.
    // The task has to be alive for it, because it can be preempted here.
    drop(with_current_process(|process| Ok(take(&mut process.files))));
    sched::end_current(status)
}
