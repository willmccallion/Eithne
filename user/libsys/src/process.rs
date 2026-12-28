//! Starting, replacing and ending processes.

use alloc::ffi::CString;
use alloc::vec::Vec;
use core::ffi::{CStr, c_char};
use core::iter::once;
use core::ptr;

use abi::{Errno, Syscall, WaitStatus};

use crate::syscall::syscall;

/// The exit code of a program that did what it was asked to.
pub const EXIT_SUCCESS: u8 = 0;
/// The exit code of a program that failed.
pub const EXIT_FAILURE: u8 = 1;

/// What the kernel takes for any child of the process, -1.
const ANY_CHILD: usize = usize::MAX;

/// What the kernel takes for no group.
const NO_GROUP: usize = 0;

/// Identifies a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pid(pub usize);

/// Identifies a group of processes, by the one that it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessGroup(pub Pid);

/// Ends the process.
pub fn sys_exit(code: u8) -> ! {
    loop {
        // SAFETY: this does not write to the program's memory.
        let _ = unsafe { syscall(Syscall::Exit, [code.into(), 0, 0]) };
    }
}

/// Copies the process. The copy gets `None`, and the original gets the copy's
/// number.
///
/// # Errors
///
/// Returns [`Errno::NoMemory`] if there is no space for the copy.
pub fn sys_fork() -> Result<Option<Pid>, Errno> {
    // SAFETY: this does not write to the program's memory.
    let child = unsafe { syscall(Syscall::Fork, [0; 3]) }?;
    Ok((child != 0).then_some(Pid(child)))
}

/// Replaces the program by the one at `path`, or returns why that failed.
///
/// `arguments` is null or leads to pointers to C strings that end with a null
/// pointer. The kernel refuses bad pointers.
#[must_use]
pub fn sys_exec(path: &CStr, arguments: *const *const c_char) -> Errno {
    let arguments = [
        path.as_ptr().expose_provenance(),
        arguments.expose_provenance(),
        0,
    ];
    // SAFETY: this does not write to the memory of the running program.
    unsafe { syscall(Syscall::Execve, arguments) }.map_or_else(|errno| errno, |_| Errno::Io)
}

/// Waits for `child` to end, or for any child.
///
/// # Errors
///
/// Returns [`Errno::NoChildren`] if there is no such child, and
/// [`Errno::Interrupted`].
pub fn sys_waitpid(child: Option<Pid>) -> Result<(Pid, WaitStatus), Errno> {
    let child = child.map_or(ANY_CHILD, |Pid(number)| number);
    let mut status = 0_i32;
    let arguments = [child, ptr::from_mut(&mut status).expose_provenance(), 0];
    // SAFETY: the kernel only writes to `status`.
    let ended = unsafe { syscall(Syscall::Wait4, arguments) }?;
    let status = WaitStatus::from_raw(status).ok_or(Errno::Io)?;
    Ok((Pid(ended), status))
}

/// The number of this process.
///
/// # Errors
///
/// Returns the kernel's error.
pub fn sys_getpid() -> Result<Pid, Errno> {
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::GetPid, [0; 3]) }.map(Pid)
}

/// Moves this process or a child of it to a group.
///
/// # Errors
///
/// Returns [`Errno::NotFound`] if `process` is another one or has ended.
pub fn sys_setpgid(process: Pid, group: ProcessGroup) -> Result<(), Errno> {
    let ProcessGroup(Pid(group)) = group;
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::SetPgid, [process.0, group, 0]) }.map(drop)
}

/// Makes Ctrl+C interrupt each process of `group`. With `None`, it interrupts
/// the next program that reads the console.
///
/// # Errors
///
/// Returns [`Errno::NotFound`] if every process of `group` has ended.
pub fn sys_setforeground(group: Option<ProcessGroup>) -> Result<(), Errno> {
    let group = group.map_or(NO_GROUP, |ProcessGroup(Pid(number))| number);
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::SetForeground, [group, 0, 0]) }.map(drop)
}

/// Starts a child process that exits with the code that `body` returns.
///
/// This process drops `body` without calling it.
///
/// # Errors
///
/// Returns [`Errno::NoMemory`] if there is no space for the child.
pub fn spawn(body: impl FnOnce() -> u8) -> Result<Pid, Errno> {
    match sys_fork()? {
        None => sys_exit(body()),
        Some(child) => Ok(child),
    }
}

/// Waits for `child` to end, even if signals arrive meanwhile.
///
/// # Errors
///
/// Returns [`Errno::NoChildren`] if this process has no such child.
pub fn wait_for(child: Pid) -> Result<WaitStatus, Errno> {
    loop {
        match sys_waitpid(Some(child)) {
            Ok((_, status)) => return Ok(status),
            Err(Errno::Interrupted) => {}
            Err(errno) => return Err(errno),
        }
    }
}

/// Replaces the program by the one at `path`, or returns why that failed.
/// `name` is what the user called it.
#[must_use]
pub fn exec(path: &CStr, name: &CStr, arguments: &[CString]) -> Errno {
    let pointers: Vec<*const c_char> = once(name.as_ptr())
        .chain(arguments.iter().map(|argument| argument.as_ptr()))
        .chain(once(ptr::null()))
        .collect();
    sys_exec(path, pointers.as_ptr())
}
