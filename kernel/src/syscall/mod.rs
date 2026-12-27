//! System calls. They check and copy what the program passed, and leave the
//! work to the rest of the kernel.

mod file;
mod memory;
mod process;
mod signal;

use alloc::string::String;
use alloc::vec::Vec;

use abi::{Errno, Syscall, SyscallResult, encode_result};

use crate::arch::trap_frame::TrapFrame;
use crate::mm::user_memory::read_c_string;
use crate::process::signal::{deliver_pending_signal, return_from_handler};
use crate::process::with_current_process;

/// Run the system call that a program asks for with its registers, and leave
/// the result in them.
pub extern "C" fn dispatch(frame: &mut TrapFrame) {
    let result = Syscall::from_number(frame.rax as usize)
        .ok_or(Errno::InvalidSyscall)
        .and_then(|call| run(call, frame));
    frame.rax = encode_result(result) as u64;
    deliver_pending_signal(frame);
}

fn run(call: Syscall, frame: &mut TrapFrame) -> SyscallResult {
    let args = &frame.arguments();
    match call {
        Syscall::Read => file::sys_read(args),
        Syscall::Write => file::sys_write(args),
        Syscall::Open => file::sys_open(args),
        Syscall::Close => file::sys_close(args),
        Syscall::Stat => file::sys_stat(args),
        Syscall::Pipe => file::sys_pipe(args),
        Syscall::Dup2 => file::sys_dup2(args),
        Syscall::MkDir => file::sys_mkdir(args),
        Syscall::Unlink => file::sys_unlink(args),
        Syscall::ReadDir => file::sys_readdir(args),
        Syscall::GetCwd => file::sys_getcwd(args),
        Syscall::ChDir => file::sys_chdir(args),
        Syscall::Brk => memory::sys_brk(args),
        Syscall::Fork => process::sys_fork(frame),
        Syscall::Execve => process::sys_execve(frame),
        Syscall::Exit => process::sys_exit(args),
        Syscall::Wait4 => process::sys_wait4(args),
        Syscall::GetPid => process::sys_getpid(),
        Syscall::GetPpid => process::sys_getppid(),
        Syscall::Kill => signal::sys_kill(args),
        Syscall::SigAction => signal::sys_sigaction(args),
        Syscall::SigProcMask => signal::sys_sigprocmask(args),
        Syscall::SigReturn => return_from_handler(frame),
    }
}

/// Copy a path from user space.
fn copy_path_from_user(address: usize) -> Result<String, Errno> {
    let path = String::from_utf8(read_c_string(address)?).map_err(|_| Errno::InvalidArgument)?;
    if path.is_empty() {
        return Err(Errno::InvalidArgument);
    }
    Ok(path)
}

/// Copy a path from user space and resolve it to an absolute path.
///
/// If the path is relative (doesn't start with '/'), it is resolved against
/// the current task's working directory. Handles "." and ".." components.
fn copy_and_resolve_path(address: usize) -> Result<String, Errno> {
    let raw = copy_path_from_user(address)?;
    if raw.starts_with('/') {
        return Ok(raw);
    }
    let cwd = with_current_process(|process| Ok(process.working_directory.clone()))?;
    let mut parts: Vec<&str> = cwd.split('/').filter(|s| !s.is_empty()).collect();
    for component in raw.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                let _ = parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut resolved = String::from("/");
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            resolved.push('/');
        }
        resolved.push_str(part);
    }
    Ok(resolved)
}
