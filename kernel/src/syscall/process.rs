//! System calls that start, replace, end and wait for processes.

use alloc::vec::Vec;

use abi::{Errno, SyscallResult, WaitStatus};
use kernel_core::arguments::space_for;
use kernel_core::fallible::try_push;

use super::read_path;
use crate::arch::trap_frame::TrapFrame;
use crate::drivers::input::set_foreground;
use crate::mm::user_memory::{UserPtr, read_c_string};
use crate::process::loader::STACK_SIZE;
use crate::process::{ProcessGroup, exec, exit, fork, with_current_process};
use crate::sched::{self, Child, TaskId, wait_for_child};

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
    let path = read_path(path)?;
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
        try_push(&mut arguments, argument)?;
    }
}

/// `sys_exit(code)`
pub fn sys_exit(args: &[usize; 6]) -> SyscallResult {
    exit(WaitStatus::Exited(args[0] as u8))
}

/// `sys_getpid() -> pid`
pub fn sys_getpid() -> SyscallResult {
    Ok(sched::current_task_id()?.0 as usize)
}

/// `sys_getppid() -> parent pid`
pub fn sys_getppid() -> SyscallResult {
    with_current_process(|process| Ok(process.parent.map_or(0, |parent| parent.0 as usize)))
}

/// `sys_setpgid(pid, group) -> 0`
pub fn sys_setpgid(args: &[usize; 6]) -> SyscallResult {
    let pid = TaskId(args[0] as u64);
    let group = ProcessGroup(TaskId(args[1] as u64));
    sched::set_group(pid, group)?;
    Ok(0)
}

/// What programs pass to `sys_setforeground` for no group.
const NO_GROUP: usize = 0;

/// `sys_setforeground(group) -> 0`
pub fn sys_setforeground(args: &[usize; 6]) -> SyscallResult {
    set_foreground(match args[0] {
        NO_GROUP => None,
        group => Some(ProcessGroup(TaskId(group as u64))),
    })?;
    Ok(0)
}

/// What programs pass to `sys_wait4` to wait for any child, -1.
const ANY_CHILD: usize = usize::MAX;

/// `sys_wait4(pid, status_ptr) -> child_pid`
pub fn sys_wait4(args: &[usize; 6]) -> SyscallResult {
    let child = match args[0] {
        ANY_CHILD => Child::Any,
        pid => Child::Only(TaskId(pid as u64)),
    };
    let user_status = UserPtr::<i32>::optional(args[1]);

    let (pid, status) = wait_for_child(child)?;
    if let Some(user_status) = user_status {
        user_status.write(&status.to_raw())?;
    }
    Ok(pid.0 as usize)
}
