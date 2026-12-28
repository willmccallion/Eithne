//! Processes: programs that run, and everything the kernel keeps for them.

mod exec;
mod exit;
mod fork;
pub mod loader;
pub mod signal;

use alloc::sync::Arc;

use abi::{Errno, OpenFlags};
use kernel_core::fallible::try_share;
use kernel_core::fd_table::FdTable;
use kernel_core::path::AbsolutePath;
use kernel_core::signal::SignalState;

use crate::arch::paging::AddressSpace;
use crate::arch::trap_frame::TrapFrame;
use crate::fs::{NodeFile, OpenFile};
use crate::mm::heap_range::HeapRange;
use crate::println;
use crate::sched::{self, TaskId};

pub use exec::exec;
pub use exit::exit;
pub use fork::fork;

/// Processes that Ctrl+C interrupts together. The group has the ID of the
/// process that it was made for, which may have ended since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessGroup(pub TaskId);

/// What belongs to one process.
pub struct Process {
    pub memory: AddressSpace,
    /// The memory that brk manages.
    pub heap: HeapRange,
    pub files: FdTable<OpenFile>,
    pub signals: SignalState,
    pub working_directory: AbsolutePath,
    /// `None` for the first process.
    pub parent: Option<TaskId>,
    pub group: ProcessGroup,
    /// Whether it was told to end so that others can have its memory.
    pub is_ending_for_memory: bool,
}

/// Start the first process, which runs the program at `path`.
pub fn start_first(path: &AbsolutePath) -> Result<TaskId, Errno> {
    let program = loader::load(path)?;
    println!(
        "[init] first program: entry={} stack_top={}",
        program.entry_point, program.stack_top
    );
    let first_frame = TrapFrame::user(program.entry_point, program.stack_top);
    let process = Process {
        memory: program.memory,
        heap: program.heap,
        files: standard_streams()?,
        signals: SignalState::new(),
        working_directory: AbsolutePath::root(),
        parent: None,
        group: ProcessGroup(TaskId::FIRST),
        is_ending_for_memory: false,
    };
    sched::spawn(process, first_frame)
}

/// The console as standard input, output and error.
fn standard_streams() -> Result<FdTable<OpenFile>, Errno> {
    const STREAM_COUNT: usize = 3;
    let path = AbsolutePath::root().join("/dev/console")?;
    let console = NodeFile::open(&path, OpenFlags::READ_WRITE)?;
    let console = try_share(OpenFile::Node(console))?;
    let mut files = FdTable::new();
    for _ in 0..STREAM_COUNT {
        let _ = files.insert(Arc::clone(&console))?;
    }
    Ok(files)
}

/// Run `action` on the current process.
///
/// The scheduler is locked meanwhile, so `action` must not use it.
pub fn with_current_process<T>(
    action: impl FnOnce(&mut Process) -> Result<T, Errno>,
) -> Result<T, Errno> {
    sched::with_current_task(|task| action(&mut task.process))
}
