//! System calls that start, replace, end and wait for processes.

use alloc::vec::Vec;

use abi::{Errno, SyscallResult, WaitStatus};
use kernel_core::arguments::space_for;

use super::copy_and_resolve_path;
use crate::arch::trap_frame::TrapFrame;
use crate::mm::user_memory::{UserPtr, read_c_string};
use crate::process::loader::STACK_SIZE;
use crate::process::{exec, exit, fork, with_current_process};
use crate::sched;

/// How much of a program's stack its arguments can take up.
const ARGUMENTS_MAX: usize = STACK_SIZE / 2;

/// `sys_fork() -> child_pid`, or 0 in the child
pub fn sys_fork(frame: &TrapFrame) -> SyscallResult {
    fork(frame).map(|child| child.0 as usize)
}

/// `sys_execve(path_ptr, argv_ptr)`
///
/// Replaces the running program. If this fails, that program goes on.
pub fn sys_execve(frame: &mut TrapFrame) -> SyscallResult {
    let [path, argv, ..] = frame.arguments();
    let path = copy_and_resolve_path(path)?;
    *frame = exec(&path, &copy_arguments(argv)?)?;
    Ok(0)
}

/// Copy the texts that an array of pointers in the program's memory leads to.
/// The array ends with a null pointer; without an array, there are no texts.
fn copy_arguments(array: usize) -> Result<Vec<Vec<u8>>, Errno> {
    let mut arguments = Vec::new();
    let Some(pointers) = UserPtr::<usize>::optional(array) else {
        return Ok(arguments);
    };
    let mut space = 0;
    loop {
        let text = pointers.nth(arguments.len()).read()?;
        if text == 0 {
            return Ok(arguments);
        }
        let argument = read_c_string(text).map_err(|errno| match errno {
            Errno::NameTooLong => Errno::ArgumentsTooLong,
            other => other,
        })?;
        space += space_for(&argument);
        if space > ARGUMENTS_MAX {
            return Err(Errno::ArgumentsTooLong);
        }
        arguments.push(argument);
    }
}

/// `sys_exit(code)`
pub fn sys_exit(args: &[usize; 6]) -> SyscallResult {
    exit(WaitStatus::Exited(args[0] as u8))
}

/// `sys_getpid() -> pid`
pub fn sys_getpid() -> SyscallResult {
    let tid = sched::current_task_id().ok_or(Errno::Io)?;
    Ok(tid.0 as usize)
}

/// `sys_getppid() -> parent pid`
pub fn sys_getppid() -> SyscallResult {
    with_current_process(|process| Ok(process.parent.map_or(0, |parent| parent.0 as usize)))
}

/// `pid` semantics:
///   - `usize::MAX` (i.e. -1 as unsigned): wait for any child
///   - otherwise: wait for the specific child PID
const WAIT_ANY: u64 = u64::MAX;

/// `sys_wait4(pid, status_ptr) -> child_pid`
pub fn sys_wait4(args: &[usize; 6]) -> SyscallResult {
    let raw_pid = args[0];
    let user_status = UserPtr::<i32>::optional(args[1]);

    // Convert to the u64 the scheduler expects.
    // -1 (0xFFFF...) means "any child".
    let child_pid = if raw_pid as isize == -1 {
        WAIT_ANY
    } else {
        raw_pid as u64
    };

    let (pid, status) = sched::wait_for_child(child_pid)?;
    if let Some(user_status) = user_status {
        user_status.write(&status.to_raw())?;
    }
    Ok(pid.0 as usize)
}
