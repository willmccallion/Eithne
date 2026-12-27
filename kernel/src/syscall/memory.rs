//! The system call that changes a program's memory.

use abi::SyscallResult;

use crate::mm::addr::VirtAddr;
use crate::process::with_current_process;

/// `sys_brk(new_brk) -> current_brk`
///
/// Moves the program break to `new_brk`, or only returns it if that is 0.
pub fn sys_brk(args: &[usize; 6]) -> SyscallResult {
    let requested = args[0] as u64;
    with_current_process(|process| {
        if requested != 0 {
            let memory = &mut process.memory;
            process.heap.move_end(VirtAddr::new(requested), memory)?;
        }
        Ok(process.heap.end().as_u64() as usize)
    })
}
