extern crate alloc;
use alloc::string::String;

use kernel_core::signal::SignalState;

use super::context::{InterruptFrame, TaskStack};
use super::fd::FdTable;
use super::traits::TaskId;
use crate::arch::x86_64::AddressSpace;
use crate::mm::heap_range::HeapRange;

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
    /// RSP pointing at the task's `InterruptFrame` on its kernel stack.
    pub saved_rsp: u64,
    pub stack: TaskStack,
    pub name: &'static str,
    /// User-mode address space.  None for kernel threads.
    #[cfg(target_arch = "x86_64")]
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

impl Task {
    pub fn new(id: TaskId, name: &'static str, entry_fn: fn() -> !) -> Option<Self> {
        let stack = TaskStack::allocate()?;
        let first_frame = InterruptFrame::for_kernel_thread(entry_fn, stack.top());
        Some(Self {
            id,
            state: TaskState::Ready,
            saved_rsp: stack.place_frame(first_frame),
            stack,
            name,
            #[cfg(target_arch = "x86_64")]
            aspace: None,
            fd_table: None,
            parent: None,
            signals: None,
            cwd: None,
            heap: None,
        })
    }
}
