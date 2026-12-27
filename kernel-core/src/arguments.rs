//! How a new program finds its arguments.

use alloc::vec::Vec;

use abi::Errno;

use crate::addr::VirtAddr;
use crate::fallible::{try_add_zeros, try_append};

/// What the stack pointer has to be a multiple of when a program starts.
const STACK_ALIGNMENT: u64 = 16;
const POINTER_SIZE: usize = size_of::<u64>();

/// The top of a new program's stack: a pointer to each argument, a null
/// pointer, and then the arguments, each with a zero at its end.
#[derive(Debug)]
pub struct ArgumentBlock {
    /// Where the block goes. The program starts with this stack pointer.
    pub start: VirtAddr,
    /// The bytes to put there.
    pub bytes: Vec<u8>,
}

impl ArgumentBlock {
    /// Lays out `arguments` below `stack_top`.
    ///
    /// # Errors
    /// [`Errno::NoMemory`].
    pub fn new(arguments: &[Vec<u8>], stack_top: VirtAddr) -> Result<Self, Errno> {
        let pointers_size = (arguments.len() + 1) * POINTER_SIZE;
        let size = arguments.iter().map(|text| space_for(text)).sum::<usize>() + POINTER_SIZE;
        let start = VirtAddr::new(stack_top.as_u64() - size as u64).align_down(STACK_ALIGNMENT);

        let mut bytes = Vec::new();
        let mut text_start = start.offset(pointers_size as u64);
        for text in arguments {
            try_append(&mut bytes, &text_start.as_u64().to_le_bytes())?;
            text_start = text_start.offset(text.len() as u64 + 1);
        }
        try_add_zeros(&mut bytes, POINTER_SIZE)?;
        for text in arguments {
            try_append(&mut bytes, text)?;
            try_add_zeros(&mut bytes, 1)?;
        }
        Ok(Self { start, bytes })
    }
}

/// How much of the stack an argument takes up, with its pointer.
#[must_use]
pub const fn space_for(argument: &[u8]) -> usize {
    argument.len() + 1 + POINTER_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    const STACK_TOP: VirtAddr = VirtAddr::new(0x8000);

    fn read_pointer(block: &ArgumentBlock, index: usize) -> u64 {
        let bytes = &block.bytes[index * POINTER_SIZE..];
        u64::from_le_bytes(*bytes.first_chunk().unwrap())
    }

    /// The text that a pointer in the block leads to.
    fn argument(block: &ArgumentBlock, index: usize) -> &[u8] {
        let offset = read_pointer(block, index) - block.start.as_u64();
        let text = &block.bytes[usize::try_from(offset).unwrap()..];
        text.split(|&byte| byte == 0).next().unwrap()
    }

    #[test]
    fn pointers_lead_to_the_arguments() {
        let arguments = [b"ls".to_vec(), vec![], b"/tmp".to_vec()];
        let block = ArgumentBlock::new(&arguments, STACK_TOP).unwrap();
        assert_eq!(argument(&block, 0), b"ls");
        assert_eq!(argument(&block, 1), b"");
        assert_eq!(argument(&block, 2), b"/tmp");
        assert_eq!(read_pointer(&block, 3), 0);
    }

    #[test]
    fn no_arguments_leave_only_a_null_pointer() {
        let block = ArgumentBlock::new(&[], STACK_TOP).unwrap();
        assert_eq!(block.bytes, [0; POINTER_SIZE]);
    }

    #[test]
    fn the_block_is_aligned_and_ends_below_the_top() {
        for length in 0..40 {
            let arguments = [vec![b'x'; length]];
            let block = ArgumentBlock::new(&arguments, STACK_TOP).unwrap();
            assert!(block.start.is_aligned(STACK_ALIGNMENT));
            assert!(block.start.offset(block.bytes.len() as u64) <= STACK_TOP);
            assert_eq!(block.bytes.len(), space_for(&arguments[0]) + POINTER_SIZE);
        }
    }
}
