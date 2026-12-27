//! Allocations that report when memory runs out.
//!
//! The usual methods of `Vec`, `String`, `Box` and `Arc` end the whole kernel
//! then, so it uses these instead.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::MaybeUninit;

use abi::Errno;

/// Moves a value to the heap. It is dropped if there is no memory.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_box<T>(value: T) -> Result<Box<T>, Errno> {
    Box::try_new(value).map_err(|_| Errno::NoMemory)
}

/// Moves a value to the heap to share it. It is dropped if there is no memory.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_share<T>(value: T) -> Result<Arc<T>, Errno> {
    Arc::try_new(value).map_err(|_| Errno::NoMemory)
}

/// Adds a value at the end. It is dropped if there is no memory.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_push<T>(list: &mut Vec<T>, value: T) -> Result<(), Errno> {
    list.try_reserve(1).map_err(|_| Errno::NoMemory)?;
    match list.push_within_capacity(value) {
        Ok(_) => Ok(()),
        Err(_) => Err(Errno::NoMemory),
    }
}

/// Adds a value before the one at `index`. It is dropped if there is no memory.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_insert<T>(list: &mut Vec<T>, index: usize, value: T) -> Result<(), Errno> {
    try_push(list, value)?;
    list[index..].rotate_right(1);
    Ok(())
}

/// Makes a list of all values, or returns the first error among them.
///
/// # Errors
/// [`Errno::NoMemory`], and the errors of `values`.
pub fn try_collect<T>(values: impl IntoIterator<Item = Result<T, Errno>>) -> Result<Vec<T>, Errno> {
    let mut list = Vec::new();
    for value in values {
        try_push(&mut list, value?)?;
    }
    Ok(list)
}

/// Makes a list of `count` zeros.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_zeros(count: usize) -> Result<Vec<u8>, Errno> {
    let mut bytes = Vec::new();
    try_add_zeros(&mut bytes, count)?;
    Ok(bytes)
}

/// Adds `count` zeros at the end.
///
/// # Errors
/// [`Errno::NoMemory`], which leaves `bytes` as they were.
pub fn try_add_zeros(bytes: &mut Vec<u8>, count: usize) -> Result<(), Errno> {
    bytes.try_reserve(count).map_err(|_| Errno::NoMemory)?;
    bytes.spare_capacity_mut()[..count].fill(MaybeUninit::new(0));
    // SAFETY: there is room for this many, and they are zeros now.
    unsafe { bytes.set_len(bytes.len() + count) };
    Ok(())
}

/// Adds a copy of `more` at the end.
///
/// # Errors
/// [`Errno::NoMemory`], which leaves `bytes` as they were.
pub fn try_append(bytes: &mut Vec<u8>, more: &[u8]) -> Result<(), Errno> {
    let old_length = bytes.len();
    try_add_zeros(bytes, more.len())?;
    bytes[old_length..].copy_from_slice(more);
    Ok(())
}

/// Adds a copy of `more` at the end.
///
/// # Errors
/// [`Errno::NoMemory`], which leaves `text` as it was.
pub fn try_append_text(text: &mut String, more: &str) -> Result<(), Errno> {
    // SAFETY: a whole text after another one is valid UTF-8.
    try_append(unsafe { text.as_mut_vec() }, more.as_bytes())
}

/// Copies a text to the heap.
///
/// # Errors
/// [`Errno::NoMemory`].
pub fn try_copy_text(text: &str) -> Result<String, Errno> {
    let mut copy = String::new();
    try_append_text(&mut copy, text)?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    /// No machine has this much memory.
    const TOO_MANY: usize = isize::MAX as usize;

    #[test]
    fn values_are_inserted_in_front_of_others() {
        let mut list = vec!['b', 'd'];
        for (index, value) in [(0, 'a'), (2, 'c'), (4, 'e')] {
            assert_eq!(try_insert(&mut list, index, value), Ok(()));
        }
        assert_eq!(list, ['a', 'b', 'c', 'd', 'e']);
    }

    #[test]
    fn values_are_collected_in_order() {
        assert_eq!(try_collect([Ok(1), Ok(2), Ok(3)]), Ok(vec![1, 2, 3]));
    }

    #[test]
    fn collecting_stops_at_the_first_error() {
        let values = [Ok(1), Err(Errno::NotFound), Err(Errno::Io)];
        assert_eq!(try_collect(values), Err(Errno::NotFound));
    }

    #[test]
    fn bytes_and_zeros_are_added_at_the_end() {
        let mut bytes = vec![1];
        assert_eq!(try_append(&mut bytes, &[2, 3]), Ok(()));
        assert_eq!(try_add_zeros(&mut bytes, 2), Ok(()));
        assert_eq!(bytes, [1, 2, 3, 0, 0]);
    }

    #[test]
    fn a_refused_growth_changes_nothing() {
        let mut bytes = vec![1, 2];
        assert_eq!(try_add_zeros(&mut bytes, TOO_MANY), Err(Errno::NoMemory));
        assert_eq!(bytes, [1, 2]);
    }

    #[test]
    fn texts_are_joined() {
        let mut text = try_copy_text("/tmp").unwrap();
        assert_eq!(try_append_text(&mut text, "/ä"), Ok(()));
        assert_eq!(text, "/tmp/ä");
    }
}
