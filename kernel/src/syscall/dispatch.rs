use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use abi::{DirEntry, Errno, FileType, OpenFlags, Syscall, SyscallResult, WaitStatus};

use crate::drivers::serial;
use crate::fs::vfs;
use crate::ipc::pipe::{self, PipeHandle};
use crate::ipc::signal::{NSIG, SIG_DFL, SIG_IGN, SIGKILL, SigAction, SigActionUser, SignalState};
use crate::mm::addr::VirtAddr;
use crate::mm::user_memory::{UserPtr, UserSlice, read_c_string, write_bytes};
use crate::sched::TaskId;
use crate::sched::fd::FdKind;
use crate::{console, sched};

/// The standard streams, which are the console until something replaces them.
const STDIN: usize = 0;
const STDOUT: usize = 1;
const STDERR: usize = 2;

/// Run a system call that does not need the saved register frame.
///
/// Called from the arch-specific syscall entry point after saving registers.
pub fn dispatch(call: Syscall, args: &[usize; 6]) -> SyscallResult {
    match call {
        Syscall::Read => sys_read(args),
        Syscall::Write => sys_write(args),
        Syscall::Open => sys_open(args),
        Syscall::Close => sys_close(args),
        Syscall::Stat => sys_stat(args),
        Syscall::Brk => sys_brk(args),
        Syscall::Pipe => sys_pipe(args),
        Syscall::Dup2 => sys_dup2(args),
        Syscall::Fork | Syscall::Execve | Syscall::SigReturn => {
            unreachable!("handled in arch syscall layer")
        }
        Syscall::Exit => sys_exit(args),
        Syscall::Wait4 => sys_wait4(args),
        Syscall::MkDir => sys_mkdir(args),
        Syscall::Unlink => sys_unlink(args),
        Syscall::GetPid => sys_getpid(),
        Syscall::GetPpid => sys_getppid(),
        Syscall::GetCwd => sys_getcwd(args),
        Syscall::ChDir => sys_chdir(args),
        Syscall::ReadDir => sys_readdir(args),
        Syscall::Kill => sys_kill(args),
        Syscall::SigAction => sys_sigaction(args),
        Syscall::SigProcMask => sys_sigprocmask(args),
    }
}

/// Copy a path from user space.
pub fn copy_path_from_user(address: usize) -> Result<String, Errno> {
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
    // Resolve relative path against CWD.
    let cwd = sched::with_current_task(|task| task.cwd.clone().ok_or(Errno::InvalidArgument))?;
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

/// Read what was typed at the console, waiting until there is something.
fn read_console(buffer: &mut [u8]) -> SyscallResult {
    loop {
        let length = serial::read(buffer);
        if length > 0 {
            return Ok(length);
        }
        let my_tid = sched::current_task_id().unwrap_or(TaskId(0));
        serial::SERIAL_READER_TID.store(my_tid.0, Ordering::Release);
        sched::block_current_if_interruptible(|| {
            if serial::is_empty() {
                true
            } else {
                serial::SERIAL_READER_TID.store(0, Ordering::Release);
                false
            }
        })?;
    }
}

/// `sys_read(fd, buf_ptr, len) -> bytes_read`
fn sys_read(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];
    let buffer = UserSlice::new(args[1], args[2])?;

    match sched::with_current_fd_table(|table| table.get_kind(fd))? {
        Some(FdKind::Pipe(pipe_end)) => buffer
            .first_piece()
            .write_with(|piece| pipe::pipe_read(pipe_end.pipe_id, piece)),
        Some(FdKind::Vfs(file)) => buffer.write_with(|piece| vfs::read(file, piece)),
        None if fd == STDIN => buffer.first_piece().write_with(read_console),
        None => Err(Errno::InvalidArgument),
    }
}

/// `sys_write(fd, buf_ptr, len) -> bytes_written`
fn sys_write(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];
    let contents = UserSlice::new(args[1], args[2])?;

    match sched::with_current_fd_table(|table| table.get_kind(fd))? {
        Some(FdKind::Pipe(pipe_end)) => {
            contents.read_with(|piece| pipe::pipe_write(pipe_end.pipe_id, piece))
        }
        Some(FdKind::Vfs(file)) => contents.read_with(|piece| vfs::write(file, piece)),
        None if fd == STDOUT || fd == STDERR => contents.read_with(|piece| {
            console::write(piece);
            Ok(piece.len())
        }),
        None => Err(Errno::InvalidArgument),
    }
}

/// `sys_open(path_ptr, flags, mode) -> fd`
fn sys_open(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let flags = OpenFlags::from_bits(args[1] as u32);

    let handle = vfs::open(&path, flags)?;
    let fd = sched::with_current_fd_table(|fdt| fdt.alloc_fd(handle))?;
    Ok(fd)
}

/// `sys_close(fd) -> 0`
fn sys_close(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];

    // Check if this is a default stdio slot (None in the table).
    let kind = sched::with_current_fd_table(|fdt| fdt.get_kind(fd));
    match kind {
        Ok(None) | Err(_) => return Ok(0), // closing default stdio or already closed
        Ok(Some(_)) => {}                  // has a real entry — close it below
    }

    // Extract the entry from the table (under scheduler lock).
    let kind = sched::with_current_fd_table(|fdt| fdt.close(fd))?;

    // Close the underlying resource outside the scheduler lock.
    match kind {
        FdKind::Vfs(h) => {
            vfs::close(h)?;
        }
        FdKind::Pipe(h) => {
            pipe::pipe_close(h);
        }
    }
    Ok(0)
}

/// `sys_pipe(fds_ptr) -> 0`
fn sys_pipe(args: &[usize; 6]) -> SyscallResult {
    let (reader, writer) = pipe::pipe_create().ok_or(Errno::NoMemory)?;
    let opened = open_pipe_ends(reader, writer, UserPtr::new(args[0]));
    if opened.is_err() {
        pipe::pipe_close(reader);
        pipe::pipe_close(writer);
    }
    opened.map(|()| 0)
}

/// Give the current task descriptors for both ends of a pipe and tell it their
/// numbers. If this fails, the task has neither.
fn open_pipe_ends(
    reader: PipeHandle,
    writer: PipeHandle,
    user_fds: UserPtr<i32>,
) -> Result<(), Errno> {
    let read_fd = sched::with_current_fd_table(|table| table.alloc_fd_pipe(reader))?;
    let write_fd = sched::with_current_fd_table(|table| table.alloc_fd_pipe(writer))
        .inspect_err(|_| forget_fd(read_fd))?;
    user_fds
        .write_all(&[read_fd as i32, write_fd as i32])
        .inspect_err(|_| {
            forget_fd(read_fd);
            forget_fd(write_fd);
        })
}

/// Take a descriptor away from the current task without closing what it is for.
fn forget_fd(fd: usize) {
    let _ = sched::with_current_fd_table(|table| table.close(fd));
}

fn sys_dup2(args: &[usize; 6]) -> SyscallResult {
    let old_fd = args[0];
    let new_fd = args[1];

    if new_fd >= 256 {
        return Err(Errno::InvalidArgument);
    }

    if old_fd == new_fd {
        // POSIX: if old_fd == new_fd and old_fd is valid, just return it.
        // Validate that old_fd is open.
        let _ = sched::with_current_fd_table(|fdt| fdt.get_kind(old_fd))?;
        return Ok(new_fd);
    }

    // Duplicate the underlying resource: VFS handles need a real dup
    // (new open file entry), pipes just need a refcount bump.
    // This must happen outside the scheduler lock for VFS (acquires VFS lock).
    let source_kind = sched::with_current_fd_table(|fdt| {
        let kind = fdt.get_kind(old_fd)?;
        kind.ok_or(Errno::InvalidArgument)
    })?;

    let new_kind = match source_kind {
        FdKind::Vfs(h) => {
            let new_h = vfs::dup(h).map_err(|_| Errno::Io)?;
            FdKind::Vfs(new_h)
        }
        FdKind::Pipe(h) => {
            pipe::pipe_clone(&h);
            FdKind::Pipe(h)
        }
    };

    // Under the scheduler lock: place the new entry at new_fd.
    let evicted = sched::with_current_fd_table(|fdt| {
        let old = fdt.set_fd(new_fd, new_kind);
        Ok(old)
    })?;

    // Close evicted resource outside the scheduler lock.
    if let Some(kind) = evicted {
        match kind {
            FdKind::Vfs(h) => {
                let _ = vfs::close(h);
            }
            FdKind::Pipe(h) => {
                pipe::pipe_close(h);
            }
        }
    }

    Ok(new_fd)
}

/// `sys_stat(path_ptr, statbuf_ptr) -> 0`
fn sys_stat(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    UserPtr::new(args[1]).write(&vfs::stat(&path)?)?;
    Ok(0)
}

/// `sys_mkdir(path_ptr, mode) -> 0`
fn sys_mkdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    vfs::mkdir(&path)?;
    Ok(0)
}

/// `sys_unlink(path_ptr) -> 0`
fn sys_unlink(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    vfs::unlink(&path)?;
    Ok(0)
}

/// `sys_readdir(path_ptr, buf_ptr, buf_len) -> bytes_written`
fn sys_readdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let buf_len = args[2];

    let entries = vfs::readdir(&path)?;
    let count = entries.len().min(buf_len / size_of::<DirEntry>());
    UserPtr::new(args[1]).write_all(&entries[..count])?;
    Ok(count * size_of::<DirEntry>())
}

/// `sys_exit(code)`
fn sys_exit(args: &[usize; 6]) -> SyscallResult {
    let status = WaitStatus::Exited(args[0] as u8);
    sched::exit_current(status.to_raw());
}

/// `sys_getpid() -> pid`
fn sys_getpid() -> SyscallResult {
    let tid = sched::current_task_id().ok_or(Errno::Io)?;
    Ok(tid.0 as usize)
}

/// `sys_getppid() -> parent pid`
fn sys_getppid() -> SyscallResult {
    sched::with_current_task(|task| Ok(task.parent.map_or(0, |p| p.0 as usize)))
}

/// `sys_getcwd(buf_ptr, buf_len) -> bytes_written (including NUL)`
fn sys_getcwd(args: &[usize; 6]) -> SyscallResult {
    let buf_len = args[1];

    let cwd = sched::with_current_task(|task| task.cwd.clone().ok_or(Errno::InvalidArgument))?;
    let mut text = cwd.into_bytes();
    text.push(0);
    if buf_len < text.len() {
        return Err(Errno::InvalidArgument);
    }
    write_bytes(args[0], &text)?;
    Ok(text.len())
}

/// `sys_chdir(path_ptr) -> 0`
fn sys_chdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;

    // Verify the path is a directory.
    let stat = vfs::stat(&path)?;
    if stat.file_type != FileType::Directory {
        return Err(Errno::NotADirectory);
    }

    sched::with_current_task(|task| {
        task.cwd = Some(path);
        Ok(0)
    })
}

/// `pid` semantics:
///   - `usize::MAX` (i.e. -1 as unsigned): wait for any child
///   - otherwise: wait for the specific child PID
const WAIT_ANY: u64 = u64::MAX;

fn sys_wait4(args: &[usize; 6]) -> SyscallResult {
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
        user_status.write(&status)?;
    }
    Ok(pid as usize)
}

/// `sys_kill(pid, sig) -> 0`
fn sys_kill(args: &[usize; 6]) -> SyscallResult {
    let pid = args[0] as u64;
    let sig = args[1] as u8;

    if sig == 0 || (sig as usize) >= NSIG {
        return Err(Errno::InvalidArgument);
    }

    let tid = TaskId(pid);
    if sched::send_signal_to(tid, sig) {
        Ok(0)
    } else {
        Err(Errno::NotFound)
    }
}

/// `sys_sigaction(sig, new_act_ptr, old_act_ptr) -> 0`
fn sys_sigaction(args: &[usize; 6]) -> SyscallResult {
    let sig = args[0] as u8;
    let user_new = UserPtr::<SigActionUser>::optional(args[1]);
    let user_old = UserPtr::<SigActionUser>::optional(args[2]);

    // Validate signal number.
    if sig == 0 || (sig as usize) >= NSIG {
        return Err(Errno::InvalidArgument);
    }
    // Cannot change disposition of SIGKILL.
    if sig == SIGKILL {
        return Err(Errno::InvalidArgument);
    }

    let new_action = user_new
        .map(UserPtr::read)
        .transpose()?
        .map(|action| match action.handler {
            SIG_DFL => SigAction::Default,
            SIG_IGN => SigAction::Ignore,
            address => SigAction::Handler(address),
        });

    // Under scheduler lock: swap action.
    let old_action = sched::with_current_task(|task| {
        let sig_state = task.signals.as_mut().ok_or(Errno::InvalidArgument)?;

        let old = sig_state.actions[sig as usize];

        if let Some(new) = new_action {
            sig_state.actions[sig as usize] = new;
        }

        Ok(old)
    })?;

    if let Some(user_old) = user_old {
        let handler = match old_action {
            SigAction::Default => SIG_DFL,
            SigAction::Ignore => SIG_IGN,
            SigAction::Handler(address) => address,
        };
        user_old.write(&SigActionUser {
            handler,
            flags: 0,
            mask: 0,
            pad: 0,
        })?;
    }

    Ok(0)
}

// `sys_sigprocmask(how, set_ptr, oldset_ptr) -> 0`
// sigprocmask `how` values (Linux-compatible).
const SIG_BLOCK: usize = 0;
const SIG_UNBLOCK: usize = 1;
const SIG_SETMASK: usize = 2;

fn sys_sigprocmask(args: &[usize; 6]) -> SyscallResult {
    let how = args[0];
    let user_new = UserPtr::<u32>::optional(args[1]);
    let user_old = UserPtr::<u32>::optional(args[2]);

    if how > SIG_SETMASK {
        return Err(Errno::InvalidArgument);
    }

    let new_mask = user_new.map(UserPtr::read).transpose()?;

    // Under scheduler lock: read old mask, apply new mask.
    let old_mask = sched::with_current_task(|task| {
        let sig_state = task.signals.as_mut().ok_or(Errno::InvalidArgument)?;

        let old = sig_state.blocked;

        if let Some(set) = new_mask {
            // SIGKILL can never be blocked.
            let kill_bit = SignalState::sig_bit(SIGKILL);

            match how {
                SIG_BLOCK => sig_state.blocked |= set & !kill_bit,
                SIG_UNBLOCK => sig_state.blocked &= !set,
                SIG_SETMASK => sig_state.blocked = set & !kill_bit,
                _ => {}
            }
        }

        Ok(old)
    })?;

    if let Some(user_old) = user_old {
        user_old.write(&old_mask)?;
    }

    Ok(0)
}

/// `sys_brk(new_brk) -> current_brk`
///
/// Moves the program break to `new_brk`, or only returns it if that is 0.
fn sys_brk(args: &[usize; 6]) -> SyscallResult {
    let requested = args[0] as u64;
    sched::with_current_task(|task| {
        let memory = task.aspace.as_mut().ok_or(Errno::InvalidArgument)?;
        let heap = task.heap.as_mut().ok_or(Errno::InvalidArgument)?;
        if requested != 0 {
            heap.move_end(VirtAddr::new(requested), memory)?;
        }
        Ok(heap.end().as_u64() as usize)
    })
}
