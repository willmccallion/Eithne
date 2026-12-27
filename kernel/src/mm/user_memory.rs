//! Checked access to the memory of the running program.
//!
//! The kernel never follows an address from a program. It looks up each page
//! and reaches it through the direct map, so that a bad address is an error
//! instead of a page fault. The pages stay in place meanwhile, because a
//! program has a single thread, which is in the kernel.

use alloc::vec::Vec;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::{ptr, slice};

use abi::{DirEntry, Errno, SignalAction, SignalSet, Stat};

use super::addr::{PAGE_SIZE, PhysAddr, VirtAddr, phys_to_virt};
use super::layout::USER_SPACE_END;
use crate::arch::x86_64::AddressSpace;
use crate::sched;

/// Longest text that a program can pass, with the zero that ends it.
const C_STRING_MAX: usize = 4096;

/// A range of a program's addresses, which may turn out not to be mapped.
#[derive(Debug, Clone, Copy)]
pub struct UserSlice {
    start: VirtAddr,
    length: usize,
}

impl UserSlice {
    pub fn new(start: usize, length: usize) -> Result<Self, Errno> {
        let end = start.checked_add(length).ok_or(Errno::BadAddress)?;
        if VirtAddr::new(end as u64) > USER_SPACE_END {
            return Err(Errno::BadAddress);
        }
        Ok(Self {
            start: VirtAddr::new(start as u64),
            length,
        })
    }

    /// The part on the first page, for transfers that must not wait for more
    /// once they have moved something.
    pub fn first_piece(self) -> Self {
        self.split_first_piece().0
    }

    /// Let `fill` write to the memory, a page at a time, until it writes less
    /// than it could. Returns how much it wrote in total.
    ///
    /// An error only counts if nothing was written before it.
    pub fn write_with(
        self,
        mut fill: impl FnMut(&mut [u8]) -> Result<usize, Errno>,
    ) -> Result<usize, Errno> {
        self.for_each_piece(&mut |piece| {
            let start = piece.locate(AddressSpace::writable_user_page)?;
            // SAFETY: the piece lies on a page that only the calling program
            // uses, and it is waiting for this call.
            fill(unsafe { slice::from_raw_parts_mut(start, piece.length) })
        })
    }

    /// Let `take` read the memory, a page at a time, until it takes less than
    /// it could. Returns how much it took in total.
    ///
    /// An error only counts if nothing was taken before it.
    pub fn read_with(
        self,
        mut take: impl FnMut(&[u8]) -> Result<usize, Errno>,
    ) -> Result<usize, Errno> {
        self.for_each_piece(&mut |piece| {
            let start = piece.locate(AddressSpace::user_page)?;
            // SAFETY: as in `write_with`.
            take(unsafe { slice::from_raw_parts(start, piece.length) })
        })
    }

    /// Takes a `dyn` closure so that the kernel has only one copy of this.
    fn for_each_piece(
        self,
        transfer: &mut dyn FnMut(Self) -> Result<usize, Errno>,
    ) -> Result<usize, Errno> {
        let mut rest = self;
        let mut total = 0;
        while rest.length > 0 {
            let (piece, later) = rest.split_first_piece();
            let moved = match transfer(piece) {
                Ok(moved) => moved,
                Err(_) if total > 0 => break,
                Err(errno) => return Err(errno),
            };
            total += moved;
            if moved < piece.length {
                break;
            }
            rest = later;
        }
        Ok(total)
    }

    /// The part on the first page and the part after it.
    fn split_first_piece(self) -> (Self, Self) {
        let length = self.length.min(PAGE_SIZE - self.offset_in_page());
        let piece = Self { length, ..self };
        let later = Self {
            start: self.start.offset(length as u64),
            length: self.length - length,
        };
        (piece, later)
    }

    /// Where the kernel can reach the start of this range, if `find_page`
    /// finds the page in the running program's memory.
    fn locate(
        self,
        find_page: fn(&AddressSpace, VirtAddr) -> Option<PhysAddr>,
    ) -> Result<*mut u8, Errno> {
        let page = sched::with_current_task(|task| {
            task.aspace
                .as_ref()
                .and_then(|memory| find_page(memory, self.start))
                .ok_or(Errno::BadAddress)
        })?;
        Ok(phys_to_virt(page)
            .offset(self.offset_in_page() as u64)
            .as_mut_ptr())
    }

    const fn offset_in_page(self) -> usize {
        self.start.as_u64() as usize % PAGE_SIZE
    }
}

/// Copy all of `source` to the program's memory at `start`.
pub fn write_bytes(start: usize, source: &[u8]) -> Result<(), Errno> {
    let mut rest = source;
    let written = UserSlice::new(start, source.len())?.write_with(|piece| {
        let (now, later) = rest.split_at(piece.len());
        piece.copy_from_slice(now);
        rest = later;
        Ok(piece.len())
    })?;
    require_all(written, source.len())
}

/// Fill all of `target` from the program's memory at `start`.
fn read_bytes(start: usize, target: &mut [u8]) -> Result<(), Errno> {
    let mut filled = 0;
    let _ = UserSlice::new(start, target.len())?.read_with(|piece| {
        target[filled..filled + piece.len()].copy_from_slice(piece);
        filled += piece.len();
        Ok(piece.len())
    })?;
    require_all(filled, target.len())
}

/// Turn a copy that stopped at an unmapped page into an error.
const fn require_all(copied: usize, length: usize) -> Result<(), Errno> {
    if copied == length {
        Ok(())
    } else {
        Err(Errno::BadAddress)
    }
}

/// Read the text at `start`, up to the zero that ends it.
pub fn read_c_string(start: usize) -> Result<Vec<u8>, Errno> {
    let mut text = Vec::new();
    let mut is_complete = false;
    let _ = UserSlice::new(start, C_STRING_MAX)?.read_with(|piece| {
        let end = piece.iter().position(|&byte| byte == 0);
        is_complete = end.is_some();
        let text_piece = &piece[..end.unwrap_or(piece.len())];
        text.extend_from_slice(text_piece);
        Ok(text_piece.len())
    })?;
    if is_complete {
        Ok(text)
    } else if text.len() == C_STRING_MAX {
        Err(Errno::NameTooLong)
    } else {
        Err(Errno::BadAddress)
    }
}

/// A value that can be read from a program's memory.
///
/// # Safety
/// Any bytes must make a valid value.
pub unsafe trait FromUser: Copy {}

/// A value that can be written to a program's memory.
///
/// # Safety
/// The type must have no padding, which could hold the kernel's own data.
pub unsafe trait ToUser: Copy {}

// SAFETY: every value of an integer is valid.
unsafe impl FromUser for usize {}
// SAFETY: it wraps an integer.
unsafe impl FromUser for SignalSet {}
// SAFETY: it consists of integers.
unsafe impl FromUser for SignalAction {}

// SAFETY: integers have no padding.
unsafe impl ToUser for i32 {}
// SAFETY: as above.
unsafe impl ToUser for SignalSet {}
// SAFETY: its fields fill it, including a reserved one at the end.
unsafe impl ToUser for SignalAction {}
// SAFETY: as above.
unsafe impl ToUser for Stat {}
// SAFETY: as above, which a size check next to the type makes sure of.
unsafe impl ToUser for DirEntry {}

/// The address of a `T`, or of several in a row, in a program's memory.
#[derive(Debug, Clone, Copy)]
pub struct UserPtr<T> {
    address: usize,
    target: PhantomData<T>,
}

impl<T> UserPtr<T> {
    pub const fn new(address: usize) -> Self {
        Self {
            address,
            target: PhantomData,
        }
    }

    /// For arguments that a program may leave out by passing zero.
    pub const fn optional(address: usize) -> Option<Self> {
        if address == 0 {
            None
        } else {
            Some(Self::new(address))
        }
    }

    /// The value `index` places further on.
    pub const fn nth(self, index: usize) -> Self {
        Self::new(self.address.wrapping_add(index * size_of::<T>()))
    }
}

impl<T: FromUser> UserPtr<T> {
    pub fn read(self) -> Result<T, Errno> {
        let mut value = MaybeUninit::<T>::zeroed();
        // SAFETY: these are the value's own bytes, which are initialised.
        let bytes = unsafe { slice::from_raw_parts_mut(value.as_mut_ptr().cast(), size_of::<T>()) };
        read_bytes(self.address, bytes)?;
        // SAFETY: any bytes make a valid `T`.
        Ok(unsafe { value.assume_init() })
    }
}

impl<T: ToUser> UserPtr<T> {
    pub fn write(self, value: &T) -> Result<(), Errno> {
        self.write_all(slice::from_ref(value))
    }

    pub fn write_all(self, values: &[T]) -> Result<(), Errno> {
        let first = ptr::from_ref(values).cast();
        // SAFETY: these are the values' own bytes, and none are padding.
        let bytes = unsafe { slice::from_raw_parts(first, size_of_val(values)) };
        write_bytes(self.address, bytes)
    }
}
