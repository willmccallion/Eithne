//! Files, directories and pipes.

use alloc::ffi::CString;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::mem::MaybeUninit;

use abi::{DirEntry, Errno, OpenFlags, Stat, Syscall};

use crate::syscall::syscall;

/// Standard input.
pub const STDIN: Fd = Fd(0);
/// Standard output.
pub const STDOUT: Fd = Fd(1);
/// Where error messages go.
pub const STDERR: Fd = Fd(2);

/// Enough space for most directories.
const DIRECTORY_LENGTH_GUESS: usize = 16;
/// Enough space for most paths.
const PATH_LENGTH_GUESS: usize = 64;

/// A piece of a file that takes the kernel the least work to move, because it is
/// in one page of memory and in one block of the disk.
#[repr(align(4096))]
struct FilePage([u8; 4096]);

/// The number that a program knows an open file by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fd(pub usize);

/// Both ends of a pipe.
#[derive(Debug)]
pub struct Pipe {
    /// Gives what was written to the other end.
    pub reader: Fd,
    /// Takes what the other end gives.
    pub writer: Fd,
}

/// Opens the file at `path`.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::NotFound`].
pub fn sys_open(path: &CStr, flags: OpenFlags) -> Result<Fd, Errno> {
    let arguments = [path.as_ptr().expose_provenance(), flags.bits() as usize, 0];
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::Open, arguments) }.map(Fd)
}

/// Gives up a descriptor.
///
/// # Errors
///
/// Fails if it is not in use.
pub fn sys_close(fd: Fd) -> Result<(), Errno> {
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::Close, [fd.0, 0, 0]) }.map(drop)
}

/// Reads into `target` and returns how much, which is 0 at the end.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::Interrupted`].
pub fn sys_read(fd: Fd, target: &mut [u8]) -> Result<usize, Errno> {
    let arguments = [fd.0, target.as_mut_ptr().expose_provenance(), target.len()];
    // SAFETY: the kernel only writes to `target`.
    unsafe { syscall(Syscall::Read, arguments) }
}

/// Writes the start of `source` and returns how much.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::BrokenPipe`].
pub fn sys_write(fd: Fd, source: &[u8]) -> Result<usize, Errno> {
    let arguments = [fd.0, source.as_ptr().expose_provenance(), source.len()];
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::Write, arguments) }
}

/// Makes `new` stand for the same open file as `old`, and returns `new`.
///
/// # Errors
///
/// Fails if `old` is not in use.
pub fn sys_dup2(old: Fd, new: Fd) -> Result<Fd, Errno> {
    // SAFETY: this does not write to the program's memory.
    unsafe { syscall(Syscall::Dup2, [old.0, new.0, 0]) }.map(Fd)
}

/// Creates a pipe.
///
/// # Errors
///
/// Fails if there is no space for two more descriptors.
pub fn sys_pipe() -> Result<Pipe, Errno> {
    let mut ends = [0_u32; 2];
    let arguments = [ends.as_mut_ptr().expose_provenance(), 0, 0];
    // SAFETY: the kernel only writes to `ends`.
    let _ = unsafe { syscall(Syscall::Pipe, arguments) }?;
    let [reader, writer] = ends.map(|end| Fd(end as usize));
    Ok(Pipe { reader, writer })
}

/// Describes the file at `path`.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::NotFound`].
pub fn sys_stat(path: &CStr) -> Result<Stat, Errno> {
    let mut stat = MaybeUninit::<Stat>::uninit();
    let arguments = [
        path.as_ptr().expose_provenance(),
        stat.as_mut_ptr().expose_provenance(),
        0,
    ];
    // SAFETY: the kernel only writes to `stat`.
    let _ = unsafe { syscall(Syscall::Stat, arguments) }?;
    // SAFETY: the kernel fills in the whole structure when the call succeeds.
    Ok(unsafe { stat.assume_init() })
}

/// Creates a directory.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::AlreadyExists`].
pub fn sys_mkdir(path: &CStr) -> Result<(), Errno> {
    change_path(Syscall::MkDir, path)
}

/// Removes a file.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::IsADirectory`].
pub fn sys_unlink(path: &CStr) -> Result<(), Errno> {
    change_path(Syscall::Unlink, path)
}

/// Changes where relative paths start.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::NotADirectory`].
pub fn sys_chdir(path: &CStr) -> Result<(), Errno> {
    change_path(Syscall::ChDir, path)
}

/// Makes a system call that only takes a path.
fn change_path(call: Syscall, path: &CStr) -> Result<(), Errno> {
    // SAFETY: calls of this kind do not write to the program's memory.
    unsafe { syscall(call, [path.as_ptr().expose_provenance(), 0, 0]) }.map(drop)
}

/// Lists the directory at `path` in `buffer`, as far as the entries fit. Their
/// order depends on the file system.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::NotADirectory`].
pub fn sys_readdir<'a>(
    path: &CStr,
    buffer: &'a mut [MaybeUninit<DirEntry>],
) -> Result<&'a [DirEntry], Errno> {
    let arguments = [
        path.as_ptr().expose_provenance(),
        buffer.as_mut_ptr().expose_provenance(),
        size_of_val(buffer),
    ];
    // SAFETY: the kernel only writes to `buffer`.
    let length = unsafe { syscall(Syscall::ReadDir, arguments) }?;
    let count = length / size_of::<DirEntry>();
    // SAFETY: the kernel filled in the first `count` entries.
    Ok(unsafe { buffer[..count].assume_init_ref() })
}

/// Lists everything in the directory at `path`, sorted by name.
///
/// # Errors
///
/// Returns the kernel's error, such as [`Errno::NotADirectory`].
pub fn read_directory(path: &CStr) -> Result<Vec<DirEntry>, Errno> {
    let mut entries = Vec::with_capacity(DIRECTORY_LENGTH_GUESS);
    loop {
        let count = sys_readdir(path, entries.spare_capacity_mut())?.len();
        if count < entries.capacity() {
            // SAFETY: the kernel filled in the first `count` entries.
            unsafe { entries.set_len(count) };
            entries.sort_unstable_by(|one, other| one.name().cmp(other.name()));
            return Ok(entries);
        }
        entries.reserve(2 * count);
    }
}

/// Where relative paths start.
///
/// # Errors
///
/// Returns the kernel's error.
pub fn working_directory() -> Result<CString, Errno> {
    let mut path = vec![0; PATH_LENGTH_GUESS];
    loop {
        let arguments = [path.as_mut_ptr().expose_provenance(), path.len(), 0];
        // SAFETY: the kernel only writes to `path`.
        match unsafe { syscall(Syscall::GetCwd, arguments) } {
            Ok(length) => {
                path.truncate(length);
                return CString::from_vec_with_nul(path).map_err(|_| Errno::Io);
            }
            Err(Errno::InvalidArgument) => path.resize(2 * path.len(), 0),
            Err(errno) => return Err(errno),
        }
    }
}

/// Writes all of `source`.
///
/// # Errors
///
/// Returns the kernel's error, maybe after writing a part.
pub fn write_all(fd: Fd, mut source: &[u8]) -> Result<(), Errno> {
    while !source.is_empty() {
        match sys_write(fd, source) {
            Ok(length) => source = &source[length..],
            Err(Errno::Interrupted) => {}
            Err(errno) => return Err(errno),
        }
    }
    Ok(())
}

/// Copies everything that `source` still has to `target`.
///
/// # Errors
///
/// Returns the kernel's error, maybe after copying a part.
pub fn copy(source: Fd, target: Fd) -> Result<(), Errno> {
    let FilePage(buffer) = &mut FilePage([0; _]);
    loop {
        match sys_read(source, buffer)? {
            0 => return Ok(()),
            length => write_all(target, &buffer[..length])?,
        }
    }
}

/// A descriptor that is given up together with this.
#[derive(Debug)]
pub struct OpenFile(Fd);

impl OpenFile {
    /// Opens the file at `path`.
    ///
    /// # Errors
    ///
    /// Returns the kernel's error, such as [`Errno::NotFound`].
    pub fn open(path: &CStr, flags: OpenFlags) -> Result<Self, Errno> {
        sys_open(path, flags).map(Self)
    }

    /// Takes over a descriptor, which nothing else may give up.
    #[must_use]
    pub const fn from_fd(fd: Fd) -> Self {
        Self(fd)
    }

    /// The descriptor, which is valid as long as this exists.
    #[must_use]
    pub const fn fd(&self) -> Fd {
        self.0
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        // This only fails for a descriptor that is not in use.
        let _ = sys_close(self.0);
    }
}
