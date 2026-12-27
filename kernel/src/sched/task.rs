//! What the scheduler runs.

use super::stack::TaskStack;
use crate::process::Process;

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

/// A process and what it takes to stop and resume it.
pub struct Task {
    pub id: TaskId,
    pub state: TaskState,
    /// RSP pointing at the task's `TrapFrame` on its kernel stack.
    pub saved_rsp: u64,
    pub stack: TaskStack,
    pub process: Process,
}
