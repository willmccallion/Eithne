//! Processes: programs that run, and everything the kernel keeps for them.

mod exec;
mod exit;
mod fork;
pub mod loader;
pub mod signal;

use abi::Errno;
use kernel_core::path::AbsolutePath;
use kernel_core::signal::SignalState;

use crate::arch::paging::AddressSpace;
use crate::arch::trap_frame::TrapFrame;
use crate::mm::heap_range::HeapRange;
use crate::println;
use crate::sched::fd::FdTable;
use crate::sched::stack::TaskStack;
use crate::sched::{self, TaskId};

pub use exec::exec;
pub use exit::exit;
pub use fork::fork;

/// What belongs to one process.
pub struct Process {
    pub memory: AddressSpace,
    /// The memory that brk manages.
    pub heap: HeapRange,
    pub files: FdTable,
    pub signals: SignalState,
    pub working_directory: AbsolutePath,
    /// `None` for the first process.
    pub parent: Option<TaskId>,
}

/// Start the first process, which runs the program in `file`.
pub fn start_first(file: &[u8]) -> Result<TaskId, Errno> {
    let program = loader::load(file)?;
    println!(
        "[init] first program: entry={} stack_top={}",
        program.entry_point, program.stack_top
    );
    let first_frame = TrapFrame::user(program.entry_point, program.stack_top);
    let process = Process {
        memory: program.memory,
        heap: program.heap,
        files: FdTable::new_with_stdio(),
        signals: SignalState::new(),
        working_directory: AbsolutePath::root(),
        parent: None,
    };
    let stack = TaskStack::allocate().ok_or(Errno::NoMemory)?;
    Ok(sched::spawn(process, stack, first_frame))
}

/// Run `action` on the current process.
///
/// The scheduler is locked meanwhile, so `action` must not use it.
pub fn with_current_process<T>(
    action: impl FnOnce(&mut Process) -> Result<T, Errno>,
) -> Result<T, Errno> {
    sched::with_current_task(|task| action(&mut task.process))
}
