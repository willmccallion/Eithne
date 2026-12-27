//! Child processes.

use libsys::process::{spawn, wait_for};
use libsys::{Errno, WaitStatus};

/// Runs `body` in a child process, which exits with the code it returns.
pub fn run_in_child(body: impl FnOnce() -> u8) -> Result<WaitStatus, Errno> {
    wait_for(spawn(body)?)
}
