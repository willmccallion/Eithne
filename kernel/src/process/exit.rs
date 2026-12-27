//! Ending a process.

use abi::WaitStatus;

use super::with_current_process;
use crate::fs::vfs;
use crate::ipc::pipe::pipe_close;
use crate::sched;
use crate::sched::fd::FdKind;

/// End the current process and leave `status` for its parent.
pub fn exit(status: WaitStatus) -> ! {
    // The task has to be alive for this, because it can be preempted here.
    close_all_files();
    sched::end_current(status)
}

/// Close every file the current process has open.
fn close_all_files() {
    let open_files =
        with_current_process(|process| Ok(process.files.drain_all())).unwrap_or_default();
    // Closing a pipe wakes tasks, which needs the scheduler lock to be free.
    for file in open_files {
        match file {
            FdKind::Pipe(handle) => pipe_close(handle),
            FdKind::Vfs(handle) => {
                let _ = vfs::close(handle);
            }
        }
    }
}
