//! Child processes.

use libsys::syscall::{sys_exit, sys_fork, sys_waitpid};
use libsys::{Errno, WaitStatus};

use crate::check::{Failure, expect, failed_with, succeeds};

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
    let returned = loop {
        let returned = sys_waitpid(pid, &mut raw_status);
        if !failed_with(returned, Errno::Interrupted) {
            break returned;
        }
    };
    expect(
        succeeds("waitpid", returned)? == pid,
        "waitpid returns the child it was asked for",
    )?;
    WaitStatus::from_raw(raw_status)
        .ok_or(Failure::Expectation("the wait status names a known signal"))
}
