//! The system call that changes a program's memory.

use abi::{Errno, SyscallResult};

use crate::mm::addr::VirtAddr;
use crate::sched;

/// `sys_brk(new_brk) -> current_brk`
///
/// Moves the program break to `new_brk`, or only returns it if that is 0.
pub fn sys_brk(args: &[usize; 6]) -> SyscallResult {
    let requested = args[0] as u64;
    sched::with_current_task(|task| {
        let memory = task.aspace.as_mut().ok_or(Errno::InvalidArgument)?;
        let heap = task.heap.as_mut().ok_or(Errno::InvalidArgument)?;
        if requested != 0 {
            heap.move_end(VirtAddr::new(requested), memory)?;
        }
        Ok(heap.end().as_u64() as usize)
    })
}
