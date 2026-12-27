//! The memory that a program can grow by, which follows its own.

use core::ptr::{self, NonNull};

use abi::{Errno, Syscall};

use crate::syscall::syscall;

/// Where the program's memory ends.
///
/// # Errors
///
/// Returns the kernel's error.
pub fn end() -> Result<usize, Errno> {
    // SAFETY: the kernel only answers when the new end is 0.
    unsafe { syscall(Syscall::Brk, [0; 3]) }
}

/// Adds `size` bytes, which are zero, and returns where they start.
///
/// # Errors
///
/// Returns [`Errno::NoMemory`] if there are not so many.
pub fn grow(size: usize) -> Result<NonNull<u8>, Errno> {
    let start = end()?;
    let new_end = start.checked_add(size).ok_or(Errno::NoMemory)?;
    // SAFETY: this leaves the memory that the program has as it is.
    let _ = unsafe { syscall(Syscall::Brk, [new_end, 0, 0]) }?;
    NonNull::new(ptr::with_exposed_provenance_mut(start)).ok_or(Errno::NoMemory)
}

/// Gives up the last `size` bytes.
///
/// # Safety
///
/// Nothing may use them any more. The heap uses what it has grown by.
///
/// # Errors
///
/// Returns the kernel's error if the program has not grown by so much.
pub unsafe fn shrink(size: usize) -> Result<(), Errno> {
    let new_end = end()?.checked_sub(size).ok_or(Errno::InvalidArgument)?;
    // SAFETY: the caller guarantees that this memory is not in use.
    unsafe { syscall(Syscall::Brk, [new_end, 0, 0]) }.map(drop)
}
