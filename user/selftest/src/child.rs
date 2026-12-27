//! Child processes.

use libsys::WaitStatus;
use libsys::syscall::{sys_exit, sys_fork, sys_waitpid};

use crate::check::{Failure, expect, succeeds};

/// Runs `body` in a child process, which exits with the code it returns.
pub fn run_in_child(body: impl FnOnce() -> u8) -> Result<WaitStatus, Failure> {
    let pid = spawn(body)?;
    wait_for(pid)
}

/// Starts a child process that exits with the code `body` returns.
pub fn spawn(body: impl FnOnce() -> u8) -> Result<usize, Failure> {
    match succeeds("fork", sys_fork())? {
        0 => sys_exit(body().into()),
        pid => Ok(pid),
    }
}

/// Waits for the child `pid` to end.
pub fn wait_for(pid: usize) -> Result<WaitStatus, Failure> {
    let mut raw_status = 0;
    expect(
        succeeds("waitpid", sys_waitpid(pid, &mut raw_status))? == pid,
        "waitpid returns the child it was asked for",
    )?;
    WaitStatus::from_raw(raw_status)
        .ok_or(Failure::Expectation("the wait status names a known signal"))
}
