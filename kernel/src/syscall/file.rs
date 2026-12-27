//! System calls on files, directories and pipes.

use alloc::sync::Arc;

use abi::{DirEntry, Errno, FileType, OpenFlags, SyscallResult};
use kernel_core::fallible::{try_append_text, try_copy_text, try_share};
use kernel_core::file_system::NodeKind;

use super::read_path;
use crate::fs::pipe::open_pipe;
use crate::fs::{self, NodeFile, OpenFile};
use crate::mm::user_memory::{UserPtr, UserSlice, write_bytes};
use crate::process::with_current_process;

/// The file that a descriptor of the current process stands for.
fn open_file(fd: usize) -> Result<Arc<OpenFile>, Errno> {
    with_current_process(|process| process.files.get(fd))
}

/// Give the current process a descriptor for `file`, or else close it.
fn add_open_file(file: OpenFile) -> Result<usize, Errno> {
    // This reference keeps a refused file open until the scheduler is unlocked.
    let file = try_share(file)?;
    with_current_process(|process| process.files.insert(Arc::clone(&file)))
}

fn close(fd: usize) -> Result<(), Errno> {
    with_current_process(|process| process.files.remove(fd)).map(drop)
}

/// `sys_read(fd, buf_ptr, len) -> bytes_read`
pub fn sys_read(args: &[usize; 6]) -> SyscallResult {
    let file = open_file(args[0])?;
    let mut target = UserSlice::new(args[1], args[2])?;
    if file.waits_for_input() {
        target = target.first_piece();
    }
    target.write_with(|piece| file.read(piece))
}

/// `sys_write(fd, buf_ptr, len) -> bytes_written`
pub fn sys_write(args: &[usize; 6]) -> SyscallResult {
    let file = open_file(args[0])?;
    let source = UserSlice::new(args[1], args[2])?;
    source.read_with(|piece| file.write(piece))
}

/// `sys_open(path_ptr, flags, mode) -> fd`
pub fn sys_open(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;
    let flags = OpenFlags::from_bits(args[1] as u32);
    add_open_file(OpenFile::Node(NodeFile::open(&path, flags)?))
}

/// `sys_close(fd) -> 0`
pub fn sys_close(args: &[usize; 6]) -> SyscallResult {
    close(args[0])?;
    Ok(0)
}

/// `sys_pipe(fds_ptr) -> 0`
///
/// Stores the descriptors of the reading and the writing end. If this fails,
/// the program has neither.
pub fn sys_pipe(args: &[usize; 6]) -> SyscallResult {
    let (reader, writer) = open_pipe()?;
    let read_fd = add_open_file(OpenFile::PipeReader(reader))?;
    let write_fd = match add_open_file(OpenFile::PipeWriter(writer)) {
        Ok(fd) => fd,
        Err(errno) => {
            close(read_fd)?;
            return Err(errno);
        }
    };
    let stored = UserPtr::new(args[0]).write_all(&[read_fd as u32, write_fd as u32]);
    if stored.is_err() {
        close(read_fd)?;
        close(write_fd)?;
    }
    stored.map(|()| 0)
}

/// `sys_dup2(old_fd, new_fd) -> new_fd`
pub fn sys_dup2(args: &[usize; 6]) -> SyscallResult {
    let [old_fd, new_fd, ..] = *args;
    let file = open_file(old_fd)?;
    // What this returns is dropped, and so closed, with the scheduler unlocked.
    let _replaced =
        with_current_process(|process| process.files.replace(new_fd, Arc::clone(&file)))?;
    Ok(new_fd)
}

/// `sys_stat(path_ptr, statbuf_ptr) -> 0`
pub fn sys_stat(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;
    UserPtr::new(args[1]).write(&fs::stat(&path)?)?;
    Ok(0)
}

/// `sys_mkdir(path_ptr, mode) -> 0`
pub fn sys_mkdir(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;
    fs::create(&path, NodeKind::Directory)?;
    Ok(0)
}

/// `sys_unlink(path_ptr) -> 0`
pub fn sys_unlink(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;
    fs::unlink(&path)?;
    Ok(0)
}

/// `sys_readdir(path_ptr, buf_ptr, buf_len) -> bytes_written`
pub fn sys_readdir(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;
    let buf_len = args[2];

    let entries = fs::read_directory(&path)?;
    let count = entries.len().min(buf_len / size_of::<DirEntry>());
    UserPtr::new(args[1]).write_all(&entries[..count])?;
    Ok(count * size_of::<DirEntry>())
}

/// `sys_getcwd(buf_ptr, buf_len) -> bytes_written (including NUL)`
pub fn sys_getcwd(args: &[usize; 6]) -> SyscallResult {
    let buf_len = args[1];

    let directory = with_current_process(|process| process.working_directory.try_clone())?;
    let mut text = try_copy_text(directory.as_str())?;
    try_append_text(&mut text, "\0")?;
    if buf_len < text.len() {
        return Err(Errno::InvalidArgument);
    }
    write_bytes(args[0], text.as_bytes())?;
    Ok(text.len())
}

/// `sys_chdir(path_ptr) -> 0`
pub fn sys_chdir(args: &[usize; 6]) -> SyscallResult {
    let path = read_path(args[0])?;

    if fs::stat(&path)?.file_type != FileType::Directory {
        return Err(Errno::NotADirectory);
    }

    with_current_process(|process| {
        process.working_directory = path;
        Ok(0)
    })
}
