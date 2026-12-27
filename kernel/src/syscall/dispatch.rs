use alloc;
use alloc::string::String;
use alloc::vec::Vec;

use core::sync::atomic::Ordering;

use abi::{DirEntry, Errno, FileType, OpenFlags, Stat, Syscall, SyscallResult, WaitStatus};

use crate::mm::traits::PageMapper;
use crate::sched::fd::FdKind;

/// Kernel virtual address boundary — pointers at or above this are kernel space.
const KERNEL_SPACE_START: usize = 0xFFFF_8000_0000_0000;

/// Maximum path length we'll copy from user space.
const PATH_MAX: usize = 4096;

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

/// Validate that a user pointer is in user address space.
const fn validate_user_ptr(ptr: usize) -> Result<(), Errno> {
    if ptr == 0 || ptr >= KERNEL_SPACE_START {
        return Err(Errno::InvalidArgument);
    }
    Ok(())
}

/// Copy a NUL-terminated path string from user space.
pub fn copy_path_from_user(ptr: usize) -> Result<String, Errno> {
    validate_user_ptr(ptr)?;

    let mut path = String::new();
    let base = ptr as *const u8;
    for i in 0..PATH_MAX {
        let addr = ptr + i;
        if addr >= KERNEL_SPACE_START {
            return Err(Errno::InvalidArgument);
        }
        let byte = unsafe { *base.add(i) };
        if byte == 0 {
            break;
        }
        path.push(byte as char);
    }

    if path.is_empty() {
        return Err(Errno::InvalidArgument);
    }

    Ok(path)
}

/// Copy a path from user space and resolve it to an absolute path.
///
/// If the path is relative (doesn't start with '/'), it is resolved against
/// the current task's working directory. Handles "." and ".." components.
fn copy_and_resolve_path(ptr: usize) -> Result<String, Errno> {
    let raw = copy_path_from_user(ptr)?;
    if raw.starts_with('/') {
        return Ok(raw);
    }
    // Resolve relative path against CWD.
    let cwd =
        crate::sched::with_current_task(|task| task.cwd.clone().ok_or(Errno::InvalidArgument))?;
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

/// Default stdin: blocking read from the serial console.
fn default_stdin_read(ptr: *mut u8, len: usize) -> SyscallResult {
    let buf = unsafe { core::slice::from_raw_parts_mut(ptr, len) };

    loop {
        let n = crate::drivers::serial::read(buf, len);
        if n > 0 {
            return Ok(n);
        }
        let my_tid = crate::sched::current_task_id().unwrap_or(crate::sched::TaskId(0));
        crate::drivers::serial::SERIAL_READER_TID.store(my_tid.0, Ordering::Release);
        crate::sched::block_current_if_interruptible(|| {
            if crate::drivers::serial::is_empty() {
                true
            } else {
                crate::drivers::serial::SERIAL_READER_TID.store(0, Ordering::Release);
                false
            }
        })?;
    }
}

/// Default stdout/stderr: write to serial + framebuffer console.
#[allow(clippy::unnecessary_wraps)]
fn default_console_write(ptr: *const u8, len: usize) -> SyscallResult {
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    if let Ok(s) = core::str::from_utf8(bytes) {
        crate::arch::write_serial(s);
        crate::drivers::fb::console::fb_write_str(s);
    } else {
        for &b in bytes {
            if b.is_ascii() && !b.is_ascii_control() {
                let buf = [b];
                let s = core::str::from_utf8(&buf).unwrap_or("?");
                crate::arch::write_serial(s);
                crate::drivers::fb::console::fb_write_str(s);
            }
        }
    }
    Ok(len)
}

/// `sys_read(fd, buf_ptr, len) -> bytes_read`
fn sys_read(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];
    let ptr = args[1] as *mut u8;
    let len = args[2];

    if len == 0 {
        return Ok(0);
    }

    validate_user_ptr(ptr as usize)?;

    // Check the fd table — pipes and VFS fds override default stdio.
    let kind = crate::sched::with_current_fd_table(|fdt| fdt.get_kind(fd))?;

    match kind {
        Some(FdKind::Pipe(h)) => {
            let buf = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
            crate::ipc::pipe::pipe_read(h.pipe_id, buf)
        }
        Some(FdKind::Vfs(h)) => {
            let buf = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
            let n = crate::fs::vfs::read(h, buf)?;
            Ok(n)
        }
        None => {
            // Default stdio: fd 0 = serial read, fd 1/2 = not readable.
            match fd {
                0 => default_stdin_read(ptr, len),
                // fd 1/2 are not readable; any other fd is unreachable
                // (get_kind returns Err for unknown fds).
                _ => Err(Errno::InvalidArgument),
            }
        }
    }
}

/// `sys_write(fd, buf_ptr, len) -> bytes_written`
fn sys_write(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];
    let ptr = args[1] as *const u8;
    let len = args[2];

    if len == 0 {
        return Ok(0);
    }

    validate_user_ptr(ptr as usize)?;

    let kind = crate::sched::with_current_fd_table(|fdt| fdt.get_kind(fd))?;

    match kind {
        Some(FdKind::Pipe(h)) => {
            let buf = unsafe { core::slice::from_raw_parts(ptr, len) };
            crate::ipc::pipe::pipe_write(h.pipe_id, buf)
        }
        Some(FdKind::Vfs(h)) => {
            let buf = unsafe { core::slice::from_raw_parts(ptr, len) };
            let n = crate::fs::vfs::write(h, buf)?;
            Ok(n)
        }
        None => {
            // Default stdio: fd 1/2 = console write, fd 0 = not writable.
            match fd {
                1 | 2 => default_console_write(ptr, len),
                // fd 0 is not writable; any other fd is unreachable
                // (get_kind returns Err for unknown fds).
                _ => Err(Errno::InvalidArgument),
            }
        }
    }
}

/// `sys_open(path_ptr, flags, mode) -> fd`
fn sys_open(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let flags = OpenFlags::from_bits(args[1] as u32);

    let handle = crate::fs::vfs::open(&path, flags)?;
    let fd = crate::sched::with_current_fd_table(|fdt| fdt.alloc_fd(handle))?;
    Ok(fd)
}

/// `sys_close(fd) -> 0`
fn sys_close(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];

    // Check if this is a default stdio slot (None in the table).
    let kind = crate::sched::with_current_fd_table(|fdt| fdt.get_kind(fd));
    match kind {
        Ok(None) | Err(_) => return Ok(0), // closing default stdio or already closed
        Ok(Some(_)) => {}                  // has a real entry — close it below
    }

    // Extract the entry from the table (under scheduler lock).
    let kind = crate::sched::with_current_fd_table(|fdt| fdt.close(fd))?;

    // Close the underlying resource outside the scheduler lock.
    match kind {
        FdKind::Vfs(h) => {
            crate::fs::vfs::close(h)?;
        }
        FdKind::Pipe(h) => {
            crate::ipc::pipe::pipe_close(h);
        }
    }
    Ok(0)
}

/// `sys_pipe(fds_ptr) -> 0`
fn sys_pipe(args: &[usize; 6]) -> SyscallResult {
    let fds_ptr = args[0];
    validate_user_ptr(fds_ptr)?;

    let (read_handle, write_handle) = crate::ipc::pipe::pipe_create().ok_or(Errno::NoMemory)?;

    let read_fd = crate::sched::with_current_fd_table(|fdt| fdt.alloc_fd_pipe(read_handle))?;

    let write_fd = match crate::sched::with_current_fd_table(|fdt| fdt.alloc_fd_pipe(write_handle))
    {
        Ok(fd) => fd,
        Err(e) => {
            // Rollback: close the read fd and both pipe ends.
            let _ = crate::sched::with_current_fd_table(|fdt| fdt.close(read_fd));
            crate::ipc::pipe::pipe_close(read_handle);
            crate::ipc::pipe::pipe_close(write_handle);
            return Err(e);
        }
    };

    // Write [read_fd, write_fd] to user space.
    let dst = fds_ptr as *mut [i32; 2];
    unsafe {
        (*dst)[0] = read_fd as i32;
        (*dst)[1] = write_fd as i32;
    }

    Ok(0)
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
        let _ = crate::sched::with_current_fd_table(|fdt| fdt.get_kind(old_fd))?;
        return Ok(new_fd);
    }

    // Duplicate the underlying resource: VFS handles need a real dup
    // (new open file entry), pipes just need a refcount bump.
    // This must happen outside the scheduler lock for VFS (acquires VFS lock).
    let source_kind = crate::sched::with_current_fd_table(|fdt| {
        let kind = fdt.get_kind(old_fd)?;
        kind.ok_or(Errno::InvalidArgument)
    })?;

    let new_kind = match source_kind {
        FdKind::Vfs(h) => {
            let new_h = crate::fs::vfs::dup(h).map_err(|_| Errno::Io)?;
            FdKind::Vfs(new_h)
        }
        FdKind::Pipe(h) => {
            crate::ipc::pipe::pipe_clone(&h);
            FdKind::Pipe(h)
        }
    };

    // Under the scheduler lock: place the new entry at new_fd.
    let evicted = crate::sched::with_current_fd_table(|fdt| {
        let old = fdt.set_fd(new_fd, new_kind);
        Ok(old)
    })?;

    // Close evicted resource outside the scheduler lock.
    if let Some(kind) = evicted {
        match kind {
            FdKind::Vfs(h) => {
                let _ = crate::fs::vfs::close(h);
            }
            FdKind::Pipe(h) => {
                crate::ipc::pipe::pipe_close(h);
            }
        }
    }

    Ok(new_fd)
}

/// `sys_stat(path_ptr, statbuf_ptr) -> 0`
fn sys_stat(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let statbuf = args[1];

    validate_user_ptr(statbuf)?;

    let stat = crate::fs::vfs::stat(&path)?;

    let dst = statbuf as *mut Stat;
    unsafe {
        dst.write(stat);
    }

    Ok(0)
}

/// `sys_mkdir(path_ptr, mode) -> 0`
fn sys_mkdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    crate::fs::vfs::mkdir(&path)?;
    Ok(0)
}

/// `sys_unlink(path_ptr) -> 0`
fn sys_unlink(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    crate::fs::vfs::unlink(&path)?;
    Ok(0)
}

/// `sys_readdir(path_ptr, buf_ptr, buf_len) -> bytes_written`
fn sys_readdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let buf_ptr = args[1];
    let buf_len = args[2];

    validate_user_ptr(buf_ptr)?;

    let entries = crate::fs::vfs::readdir(&path)?;
    let count = entries.len().min(buf_len / size_of::<DirEntry>());

    let dst = buf_ptr as *mut DirEntry;
    for (i, entry) in entries[..count].iter().enumerate() {
        unsafe {
            dst.add(i).write_unaligned(*entry);
        }
    }

    Ok(count * size_of::<DirEntry>())
}

/// `sys_exit(code)`
fn sys_exit(args: &[usize; 6]) -> SyscallResult {
    let status = WaitStatus::Exited(args[0] as u8);
    crate::sched::exit_current(status.to_raw());
}

/// `sys_getpid() -> pid`
fn sys_getpid() -> SyscallResult {
    let tid = crate::sched::current_task_id().ok_or(Errno::Io)?;
    Ok(tid.0 as usize)
}

/// `sys_getppid() -> parent pid`
fn sys_getppid() -> SyscallResult {
    crate::sched::with_current_task(|task| Ok(task.parent.map_or(0, |p| p.0 as usize)))
}

/// `sys_getcwd(buf_ptr, buf_len) -> bytes_written (including NUL)`
fn sys_getcwd(args: &[usize; 6]) -> SyscallResult {
    let buf_ptr = args[0];
    let buf_len = args[1];

    validate_user_ptr(buf_ptr)?;

    let cwd =
        crate::sched::with_current_task(|task| task.cwd.clone().ok_or(Errno::InvalidArgument))?;

    let cwd_bytes = cwd.as_bytes();
    let needed = cwd_bytes.len() + 1; // +1 for NUL

    if buf_len < needed {
        return Err(Errno::InvalidArgument);
    }

    let dst = buf_ptr as *mut u8;
    unsafe {
        core::ptr::copy_nonoverlapping(cwd_bytes.as_ptr(), dst, cwd_bytes.len());
        *dst.add(cwd_bytes.len()) = 0; // NUL terminator
    }

    Ok(needed)
}

/// `sys_chdir(path_ptr) -> 0`
fn sys_chdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;

    // Verify the path is a directory.
    let stat = crate::fs::vfs::stat(&path)?;
    if stat.file_type != FileType::Directory {
        return Err(Errno::NotADirectory);
    }

    crate::sched::with_current_task(|task| {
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
    let status_ptr = args[1];

    // Convert to the u64 the scheduler expects.
    // -1 (0xFFFF...) means "any child".
    let child_pid = if raw_pid as isize == -1 {
        WAIT_ANY
    } else {
        raw_pid as u64
    };

    let (pid, status) = crate::sched::wait_for_child(child_pid)?;

    // Write wait status to user space if pointer is non-null.
    if status_ptr != 0 {
        validate_user_ptr(status_ptr)?;
        let dst = status_ptr as *mut i32;
        unsafe {
            dst.write(status);
        }
    }

    Ok(pid as usize)
}

/// `sys_kill(pid, sig) -> 0`
fn sys_kill(args: &[usize; 6]) -> SyscallResult {
    let pid = args[0] as u64;
    let sig = args[1] as u8;

    if sig == 0 || (sig as usize) >= crate::ipc::signal::NSIG {
        return Err(Errno::InvalidArgument);
    }

    let tid = crate::sched::traits::TaskId(pid);
    if crate::sched::send_signal_to(tid, sig) {
        Ok(0)
    } else {
        Err(Errno::NotFound)
    }
}

/// `sys_sigaction(sig, new_act_ptr, old_act_ptr) -> 0`
fn sys_sigaction(args: &[usize; 6]) -> SyscallResult {
    use crate::ipc::signal::{NSIG, SIG_DFL, SIG_IGN, SIGKILL, SigAction, SigActionUser};

    let sig = args[0] as u8;
    let new_ptr = args[1];
    let old_ptr = args[2];

    // Validate signal number.
    if sig == 0 || (sig as usize) >= NSIG {
        return Err(Errno::InvalidArgument);
    }
    // Cannot change disposition of SIGKILL.
    if sig == SIGKILL {
        return Err(Errno::InvalidArgument);
    }

    // Read the new action from user space (if provided).
    let new_action = if new_ptr != 0 {
        validate_user_ptr(new_ptr)?;
        let user_act = unsafe { &*(new_ptr as *const SigActionUser) };
        Some(match user_act.handler {
            SIG_DFL => SigAction::Default,
            SIG_IGN => SigAction::Ignore,
            addr => SigAction::Handler(addr),
        })
    } else {
        None
    };

    // Under scheduler lock: swap action.
    let old_action = crate::sched::with_current_task(|task| {
        let sig_state = task.signals.as_mut().ok_or(Errno::InvalidArgument)?;

        let old = sig_state.actions[sig as usize];

        if let Some(new) = new_action {
            sig_state.actions[sig as usize] = new;
        }

        Ok(old)
    })?;

    // Write old action to user space (if requested).
    if old_ptr != 0 {
        validate_user_ptr(old_ptr)?;
        let (handler, mask) = match old_action {
            SigAction::Default => (SIG_DFL, 0u32),
            SigAction::Ignore => (SIG_IGN, 0u32),
            SigAction::Handler(addr) => (addr, 0u32),
        };
        let dst = old_ptr as *mut SigActionUser;
        unsafe {
            (*dst).handler = handler;
            (*dst).flags = 0;
            (*dst).mask = mask;
            (*dst).pad = 0;
        }
    }

    Ok(0)
}

// `sys_sigprocmask(how, set_ptr, oldset_ptr) -> 0`
// sigprocmask `how` values (Linux-compatible).
const SIG_BLOCK: usize = 0;
const SIG_UNBLOCK: usize = 1;
const SIG_SETMASK: usize = 2;

fn sys_sigprocmask(args: &[usize; 6]) -> SyscallResult {
    use crate::ipc::signal::{SIGKILL, SignalState};

    let how = args[0];
    let set_ptr = args[1];
    let oldset_ptr = args[2];

    if how > SIG_SETMASK {
        return Err(Errno::InvalidArgument);
    }

    // Read the new mask from user space (if provided).
    let new_mask_val = if set_ptr != 0 {
        validate_user_ptr(set_ptr)?;
        Some(unsafe { *(set_ptr as *const u32) })
    } else {
        None
    };

    // Under scheduler lock: read old mask, apply new mask.
    let old_mask = crate::sched::with_current_task(|task| {
        let sig_state = task.signals.as_mut().ok_or(Errno::InvalidArgument)?;

        let old = sig_state.blocked;

        if let Some(set) = new_mask_val {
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

    // Write old mask to user space (if requested).
    if oldset_ptr != 0 {
        validate_user_ptr(oldset_ptr)?;
        unsafe {
            *(oldset_ptr as *mut u32) = old_mask;
        }
    }

    Ok(0)
}

/// `sys_brk(new_brk) -> current_brk`
///
/// If new_brk == 0, returns the current program break.
/// Otherwise, grows or shrinks the heap by mapping/unmapping pages.
fn sys_brk(args: &[usize; 6]) -> SyscallResult {
    use crate::mm::addr::{PAGE_SIZE, VirtAddr};
    use crate::mm::traits::PageFlags;

    let requested = args[0] as u64;

    // brk(0): query current break.
    if requested == 0 {
        return crate::sched::with_current_task(|t| Ok(t.brk as usize));
    }

    // Page-align the request upward.
    let page_mask = (PAGE_SIZE as u64) - 1;
    let new_brk = (requested + page_mask) & !page_mask;

    let cur_brk = crate::sched::with_current_task(|t| Ok(t.brk as usize))? as u64;

    if new_brk == cur_brk {
        return Ok(new_brk as usize);
    }

    if new_brk > cur_brk {
        // Growing: allocate and map new pages.
        let mut addr = cur_brk;
        while addr < new_brk {
            let frame = crate::mm::frame::alloc_frame().ok_or(Errno::NoMemory)?;

            // Zero the frame.
            unsafe {
                let dst = crate::mm::addr::phys_to_virt(frame).as_mut_ptr::<u8>();
                core::ptr::write_bytes(dst, 0, PAGE_SIZE);
            }

            // Map into the current task's address space.
            let result = crate::sched::with_current_task(|task| {
                let aspace = task.aspace.as_mut().ok_or(Errno::InvalidArgument)?;
                aspace
                    .map(VirtAddr::new(addr), frame, PageFlags::USER_RW)
                    .map_err(|_| Errno::NoMemory)?;
                Ok(())
            });

            if let Err(e) = result {
                // SAFETY: the frame was allocated above and never mapped.
                unsafe { crate::mm::frame::dealloc_frame(frame) };
                return Err(e);
            }

            addr += PAGE_SIZE as u64;
        }

        // Update the task's brk.
        crate::sched::with_current_task(|t| {
            t.brk = new_brk;
            Ok(new_brk as usize)
        })
    } else {
        // Shrinking: unmap pages from new_brk to cur_brk.
        let mut addr = new_brk;
        while addr < cur_brk {
            let _ = crate::sched::with_current_task(|task| {
                let aspace = task.aspace.as_mut().ok_or(Errno::InvalidArgument)?;
                match aspace.unmap(VirtAddr::new(addr)) {
                    Ok(phys) => {
                        // SAFETY: a user page is mapped only here, and was
                        // just unmapped.
                        unsafe { crate::mm::frame::dealloc_frame(phys) };
                        Ok(())
                    }
                    Err(_) => Ok(()), // page wasn't mapped, skip
                }
            });
            addr += PAGE_SIZE as u64;
        }

        // Update the task's brk.
        crate::sched::with_current_task(|t| {
            t.brk = new_brk;
            Ok(new_brk as usize)
        })
    }
}
