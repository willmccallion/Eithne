extern crate alloc;
use alloc::string::String;

use kernel_core::signal::SignalState;

use super::fd::FdTable;
use super::stack::TaskStack;
use crate::arch::paging::AddressSpace;
use crate::mm::heap_range::HeapRange;

/// Tells tasks apart. No two tasks ever have the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Blocked,
    Dead,
}

pub struct Task {
    pub id: TaskId,
    pub state: TaskState,
    /// RSP pointing at the task's `TrapFrame` on its kernel stack.
    pub saved_rsp: u64,
    pub stack: TaskStack,
    pub name: &'static str,
    /// User-mode address space.  None for kernel threads.
    pub aspace: Option<AddressSpace>,
    /// Per-process file descriptor table. None for kernel threads.
    pub fd_table: Option<FdTable>,
    /// Parent task ID (None for the init process and kernel threads).
    pub parent: Option<TaskId>,
    /// Per-task signal state. None for kernel threads.
    pub signals: Option<SignalState>,
    /// Current working directory. None for kernel threads.
    pub cwd: Option<String>,
    /// The memory that brk manages. None for kernel threads.
    pub heap: Option<HeapRange>,
}
