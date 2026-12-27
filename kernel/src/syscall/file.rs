//! System calls on files, directories and pipes.

use core::sync::atomic::Ordering;

use abi::{DirEntry, Errno, FileType, OpenFlags, Signal, SyscallResult};
use kernel_core::input::Input;

use super::copy_and_resolve_path;
use crate::drivers::serial;
use crate::fs::vfs;
use crate::ipc::pipe::{self, PipeHandle};
use crate::mm::user_memory::{UserPtr, UserSlice, write_bytes};
use crate::process::signal::signal_current;
use crate::process::with_current_process;
use crate::sched::TaskId;
use crate::sched::fd::FdKind;
use crate::{console, sched};

/// The standard streams, which are the console until something replaces them.
const STDIN: usize = 0;
const STDOUT: usize = 1;
const STDERR: usize = 2;

/// Read what was typed at the console, waiting until there is something.
///
/// Ctrl+C interrupts the program that reads it, which may be later than when
/// it was typed.
fn read_console(buffer: &mut [u8]) -> SyscallResult {
    loop {
        match serial::read(buffer) {
            Input::Typed(length) => return Ok(length),
            Input::Interrupt => signal_current(Signal::Interrupt)?,
            Input::Nothing => wait_for_input()?,
        }
    }
}

/// Block until something is typed at the console.
fn wait_for_input() -> Result<(), Errno> {
    let my_tid = sched::current_task_id().unwrap_or(TaskId(0));
    serial::SERIAL_READER_TID.store(my_tid.0, Ordering::Release);
    sched::block_current_if_interruptible(serial::is_empty)
}

/// `sys_read(fd, buf_ptr, len) -> bytes_read`
pub fn sys_read(args: &[usize; 6]) -> SyscallResult {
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
pub fn sys_write(args: &[usize; 6]) -> SyscallResult {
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
pub fn sys_open(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let flags = OpenFlags::from_bits(args[1] as u32);

    let handle = vfs::open(&path, flags)?;
    let fd = sched::with_current_fd_table(|fdt| fdt.alloc_fd(handle))?;
    Ok(fd)
}

/// `sys_close(fd) -> 0`
pub fn sys_close(args: &[usize; 6]) -> SyscallResult {
    let fd = args[0];

    // Check if this is a default stdio slot (None in the table).
    let kind = sched::with_current_fd_table(|fdt| fdt.get_kind(fd));
    match kind {
        Ok(None) | Err(_) => return Ok(0), // closing default stdio or already closed
        Ok(Some(_)) => {}                  // has a real entry — close it below
    }

    // Extract the entry from the table (under scheduler lock).
    let kind = sched::with_current_fd_table(|fdt| fdt.close(fd))?;
    close_kind(kind)?;
    Ok(0)
}

/// Close what a descriptor stood for. The scheduler must not be locked.
fn close_kind(kind: FdKind) -> Result<(), Errno> {
    match kind {
        FdKind::Vfs(file) => vfs::close(file),
        FdKind::Pipe(pipe_end) => {
            pipe::pipe_close(pipe_end);
            Ok(())
        }
    }
}

/// `sys_pipe(fds_ptr) -> 0`
pub fn sys_pipe(args: &[usize; 6]) -> SyscallResult {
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

/// `sys_dup2(old_fd, new_fd) -> new_fd`
pub fn sys_dup2(args: &[usize; 6]) -> SyscallResult {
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

    let source_kind = sched::with_current_fd_table(|fdt| {
        let kind = fdt.get_kind(old_fd)?;
        kind.ok_or(Errno::InvalidArgument)
    })?;

    let new_kind = match source_kind {
        FdKind::Vfs(file) => FdKind::Vfs(vfs::dup(file).map_err(|_| Errno::Io)?),
        FdKind::Pipe(pipe_end) => {
            pipe::pipe_clone(&pipe_end);
            FdKind::Pipe(pipe_end)
        }
    };

    let evicted = sched::with_current_fd_table(|fdt| Ok(fdt.set_fd(new_fd, new_kind)))?;
    if let Some(kind) = evicted {
        let _ = close_kind(kind);
    }
    Ok(new_fd)
}

/// `sys_stat(path_ptr, statbuf_ptr) -> 0`
pub fn sys_stat(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    UserPtr::new(args[1]).write(&vfs::stat(&path)?)?;
    Ok(0)
}

/// `sys_mkdir(path_ptr, mode) -> 0`
pub fn sys_mkdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    vfs::mkdir(&path)?;
    Ok(0)
}

/// `sys_unlink(path_ptr) -> 0`
pub fn sys_unlink(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    vfs::unlink(&path)?;
    Ok(0)
}

/// `sys_readdir(path_ptr, buf_ptr, buf_len) -> bytes_written`
pub fn sys_readdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;
    let buf_len = args[2];

    let entries = vfs::readdir(&path)?;
    let count = entries.len().min(buf_len / size_of::<DirEntry>());
    UserPtr::new(args[1]).write_all(&entries[..count])?;
    Ok(count * size_of::<DirEntry>())
}

/// `sys_getcwd(buf_ptr, buf_len) -> bytes_written (including NUL)`
pub fn sys_getcwd(args: &[usize; 6]) -> SyscallResult {
    let buf_len = args[1];

    let mut text =
        with_current_process(|process| Ok(process.working_directory.clone()))?.into_bytes();
    text.push(0);
    if buf_len < text.len() {
        return Err(Errno::InvalidArgument);
    }
    write_bytes(args[0], &text)?;
    Ok(text.len())
}

/// `sys_chdir(path_ptr) -> 0`
pub fn sys_chdir(args: &[usize; 6]) -> SyscallResult {
    let path = copy_and_resolve_path(args[0])?;

    let stat = vfs::stat(&path)?;
    if stat.file_type != FileType::Directory {
        return Err(Errno::NotADirectory);
    }

    with_current_process(|process| {
        process.working_directory = path;
        Ok(0)
    })
}
