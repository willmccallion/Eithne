//! Raw system call wrappers for eithne.
//!
//! Uses the Linux x86_64 syscall ABI:
//!   RAX = syscall number
//!   RDI, RSI, RDX, R10, R8, R9 = arguments
//!   RAX = return value (negative errno on error)

use core::arch::{asm, naked_asm};
use core::mem::MaybeUninit;
use core::ptr;

use abi::{
    DirEntry, Errno, OpenFlags, Signal, SignalAction, Stat, Syscall, SyscallResult, decode_result,
};

/// Makes a system call, which nothing checks here. The kernel ignores the
/// arguments that a call does not have.
///
/// # Safety
///
/// Memory that the call writes to must not be in use for anything else.
///
/// # Errors
///
/// Returns the kernel's error.
pub unsafe fn syscall(call: Syscall, [first, second, third]: [usize; 3]) -> SyscallResult {
    let returned;
    // SAFETY: the kernel keeps the other registers and the stack, and the
    // caller guarantees the rest.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() => returned,
            in("rdi") first,
            in("rsi") second,
            in("rdx") third,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    decode_result(returned)
}

#[allow(clippy::inline_always)]
#[inline(always)]
unsafe fn syscall0(call: Syscall) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() as isize => ret,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    ret
}

#[allow(clippy::inline_always)]
#[inline(always)]
unsafe fn syscall1(call: Syscall, a1: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() as isize => ret,
            in("rdi") a1,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    ret
}

#[allow(clippy::inline_always)]
#[inline(always)]
unsafe fn syscall2(call: Syscall, a1: usize, a2: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() as isize => ret,
            in("rdi") a1,
            in("rsi") a2,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    ret
}

/// Makes a system call with up to three arguments, which nothing checks here.
///
/// # Safety
///
/// Memory that the call writes to must not be in use for anything else.
#[allow(clippy::inline_always)]
#[inline(always)]
#[must_use]
pub unsafe fn syscall3(call: Syscall, a1: usize, a2: usize, a3: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") call.number() as isize => ret,
            in("rdi") a1,
            in("rsi") a2,
            in("rdx") a3,
            out("rcx") _,
            out("r11") _,
            options(nostack),
        );
    }
    ret
}

/// Read from a file descriptor into `buf`. Returns bytes read or negative errno.
pub fn sys_read(fd: usize, buf: &mut [u8]) -> isize {
    unsafe { syscall3(Syscall::Read, fd, buf.as_mut_ptr() as usize, buf.len()) }
}

/// Write `buf` to a file descriptor. Returns bytes written or negative errno.
#[must_use]
pub fn sys_write(fd: usize, buf: &[u8]) -> isize {
    unsafe { syscall3(Syscall::Write, fd, buf.as_ptr() as usize, buf.len()) }
}

/// Open a file by path. Returns file descriptor or negative errno.
#[must_use]
pub fn sys_open(path: &str, flags: OpenFlags) -> isize {
    with_cstr(path, |ptr| unsafe {
        syscall2(Syscall::Open, ptr as usize, flags.bits() as usize)
    })
}

/// Close a file descriptor.
#[must_use]
pub fn sys_close(fd: usize) -> isize {
    unsafe { syscall1(Syscall::Close, fd) }
}

/// Get the metadata of the file at `path`.
///
/// # Errors
///
/// Returns the kernel's error if the path cannot be resolved.
pub fn sys_stat(path: &str) -> Result<Stat, Errno> {
    let mut stat = MaybeUninit::<Stat>::uninit();
    let returned = with_cstr(path, |ptr| unsafe {
        syscall2(Syscall::Stat, ptr as usize, stat.as_mut_ptr() as usize)
    });
    let _ = decode_result(returned as usize)?;
    // SAFETY: the kernel fills in the whole structure when the call succeeds.
    Ok(unsafe { stat.assume_init() })
}

/// Create a directory. Returns 0 on success or negative errno.
#[must_use]
pub fn sys_mkdir(path: &str) -> isize {
    with_cstr(path, |ptr| unsafe {
        syscall2(Syscall::MkDir, ptr as usize, 0o755)
    })
}

/// Remove a file. Returns 0 on success or negative errno.
#[must_use]
pub fn sys_unlink(path: &str) -> isize {
    with_cstr(path, |ptr| unsafe {
        syscall1(Syscall::Unlink, ptr as usize)
    })
}

/// Read the entries of the directory at `path` into `buffer`.
///
/// Entries that do not fit in `buffer` are left out.
///
/// # Errors
///
/// Returns the kernel's error if the path is not a readable directory.
pub fn sys_readdir<'a>(
    path: &str,
    buffer: &'a mut [MaybeUninit<DirEntry>],
) -> Result<&'a [DirEntry], Errno> {
    let returned = with_cstr(path, |ptr| unsafe {
        syscall3(
            Syscall::ReadDir,
            ptr as usize,
            buffer.as_mut_ptr() as usize,
            size_of_val(buffer),
        )
    });
    let count = decode_result(returned as usize)? / size_of::<DirEntry>();
    // SAFETY: the kernel filled in the first `count` entries.
    Ok(unsafe { buffer[..count].assume_init_ref() })
}

/// Terminate the current process with the given exit code.
pub fn sys_exit(code: usize) -> ! {
    unsafe {
        let _ = syscall1(Syscall::Exit, code);
    }
    #[allow(clippy::empty_loop)]
    loop {}
}

/// Fork the current process. Returns 0 in child, child PID in parent, or negative errno.
#[must_use]
pub fn sys_fork() -> isize {
    unsafe { syscall0(Syscall::Fork) }
}

/// Execute a program, replacing the current process image.
///
/// `argv` must be a NULL-terminated array of pointers to NUL-terminated strings.
/// Pass `core::ptr::null()` for no arguments.
#[must_use]
pub fn sys_exec(path: &str, argv: *const *const u8) -> isize {
    with_cstr(path, |ptr| unsafe {
        syscall2(Syscall::Execve, ptr as usize, argv as usize)
    })
}

/// Wait for a child process.
///
/// `pid == usize::MAX` (i.e. -1 as unsigned) means wait for any child.
pub fn sys_waitpid(pid: usize, status: &mut i32) -> isize {
    unsafe { syscall2(Syscall::Wait4, pid, status as *mut i32 as usize) }
}

/// Create a pipe. Writes `[read_fd, write_fd]` into `fds`.
pub fn sys_pipe(fds: &mut [i32; 2]) -> isize {
    unsafe { syscall1(Syscall::Pipe, fds.as_mut_ptr() as usize) }
}

/// Duplicate `old_fd` to `new_fd`, closing `new_fd` first if open.
#[must_use]
pub fn sys_dup2(old_fd: usize, new_fd: usize) -> isize {
    unsafe { syscall2(Syscall::Dup2, old_fd, new_fd) }
}

/// Send a signal to a process.
#[must_use]
pub fn sys_kill(pid: usize, signal: Signal) -> isize {
    unsafe { syscall2(Syscall::Kill, pid, signal.number().into()) }
}

/// Get the ID of the current process.
#[must_use]
pub fn sys_getpid() -> isize {
    unsafe { syscall0(Syscall::GetPid) }
}

/// Choose what happens when `signal` arrives. A handler must not allocate or
/// free memory, because it can interrupt the program while it does so.
#[must_use]
pub fn sys_sigaction(signal: Signal, action: &SignalAction) -> isize {
    let action = ptr::from_ref(action).expose_provenance();
    unsafe { syscall3(Syscall::SigAction, signal.number().into(), action, 0) }
}

/// The action that calls `handler` with the signal's number.
///
/// A handler can interrupt the program anywhere, so it should do little more
/// than set a flag.
#[must_use]
pub fn call_handler(handler: extern "C" fn(i32)) -> SignalAction {
    SignalAction::call(
        handler as *const () as usize,
        return_from_handler as *const () as usize,
    )
}

/// Where signal handlers return to. The kernel resumes what they interrupted.
#[unsafe(naked)]
extern "C" fn return_from_handler() -> ! {
    naked_asm!(
        "mov eax, {sigreturn}",
        "syscall",
        "ud2",
        sigreturn = const Syscall::SigReturn.number(),
    )
}

/// Change the current working directory.
#[must_use]
pub fn sys_chdir(path: &str) -> isize {
    with_cstr(path, |ptr| unsafe {
        syscall1(Syscall::ChDir, ptr as usize)
    })
}

/// Adjust the program break by `increment` bytes.
///
/// Returns a pointer to the start of the newly allocated region on success,
/// or a null pointer on failure.  If `increment` is 0, returns the current
/// break without changing it.
#[must_use]
pub fn sys_sbrk(increment: isize) -> *mut u8 {
    let current = unsafe { syscall1(Syscall::Brk, 0) };
    if current < 0 {
        return ptr::null_mut();
    }
    let current = current as usize;
    if increment == 0 {
        return current as *mut u8;
    }
    let new_brk = if increment > 0 {
        current + increment as usize
    } else {
        current.wrapping_sub((-increment) as usize)
    };
    let result = unsafe { syscall1(Syscall::Brk, new_brk) };
    if result < 0 {
        ptr::null_mut()
    } else {
        current as *mut u8 // return OLD break (start of newly allocated region)
    }
}

/// Negative `EINTR` — syscall interrupted by signal.
pub const NEG_EINTR: isize = -4;

/// Negative `EINVAL` — invalid argument (e.g. path too long).
const NEG_EINVAL: isize = -22;

/// Copy a Rust `&str` to a NUL-terminated buffer on the stack, then call `f`.
fn with_cstr(s: &str, f: impl FnOnce(*const u8) -> isize) -> isize {
    let bytes = s.as_bytes();
    if bytes.len() >= 255 {
        return NEG_EINVAL;
    }
    let mut buf = [0u8; 256];
    buf[..bytes.len()].copy_from_slice(bytes);
    buf[bytes.len()] = 0;
    f(buf.as_ptr())
}
