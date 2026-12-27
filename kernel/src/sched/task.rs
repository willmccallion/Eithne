//! What the scheduler runs, with a type for each state that it can be in.

use alloc::boxed::Box;
use core::sync::atomic::{AtomicU64, Ordering};

use abi::Errno;
use kernel_core::fallible::try_box;

use super::stack::TaskStack;
use super::wait_queue::WaitQueueId;
use crate::arch::paging::load_page_tables;
use crate::arch::syscall::set_task_stack;
use crate::arch::trap_frame::TrapFrame;
use crate::process::Process;

/// How many timer ticks a task can run while others are ready.
const TIME_SLICE_TICKS: u32 = 2;

/// Tells tasks apart. No two tasks ever have the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskId(pub u64);

impl TaskId {
    /// The first process.
    pub const FIRST: Self = Self(1);

    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(TaskId::FIRST.0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What a task keeps in every state.
pub struct TaskBody {
    pub id: TaskId,
    pub process: Process,
    stack: TaskStack,
}

/// A task in the state `S`.
pub struct Task<S> {
    /// Boxed, so that moving a task from one state to the next is cheap.
    body: Box<TaskBody>,
    state: S,
}

/// Waits for its turn. `rsp` points at its `TrapFrame`, on its kernel stack.
pub struct Ready {
    rsp: u64,
}

/// Has the CPU.
pub struct Running {
    ticks_left: u32,
}

/// Waits for something to happen.
pub struct Blocked {
    rsp: u64,
    queue: WaitQueueId,
}

/// Never runs again, but the CPU may still be using its stack and memory.
pub struct Ended;

impl<S> Task<S> {
    pub const fn body(&self) -> &TaskBody {
        &self.body
    }

    pub const fn body_mut(&mut self) -> &mut TaskBody {
        &mut self.body
    }
}

impl Task<Ready> {
    /// A task that starts with the registers in `first_frame`.
    pub fn new(process: Process, first_frame: TrapFrame) -> Result<Self, Errno> {
        let stack = TaskStack::allocate().ok_or(Errno::NoMemory)?;
        let rsp = stack.place_frame(first_frame);
        let body = try_box(TaskBody {
            id: TaskId::next(),
            process,
            stack,
        })?;
        Ok(Self {
            body,
            state: Ready { rsp },
        })
    }

    /// Give the task the CPU, except for the registers. Returns the RSP to
    /// restore those from.
    pub fn run(self) -> (Task<Running>, u64) {
        set_task_stack(self.body.stack.top().as_u64());
        // SAFETY: the task owns these tables, which map the kernel, and it
        // stays alive until the CPU uses others.
        unsafe { load_page_tables(self.body.process.memory.cr3()) };
        let task = Task {
            body: self.body,
            state: Running {
                ticks_left: TIME_SLICE_TICKS,
            },
        };
        (task, self.state.rsp)
    }
}

impl Task<Running> {
    /// Count a timer tick. Returns whether the task has used up its time.
    pub const fn tick(&mut self) -> bool {
        self.state.ticks_left = self.state.ticks_left.saturating_sub(1);
        self.state.ticks_left == 0
    }

    /// Stop here, at the `TrapFrame` that `rsp` points at, to go on later.
    pub fn preempt(self, rsp: u64) -> Task<Ready> {
        Task {
            body: self.body,
            state: Ready { rsp },
        }
    }

    /// Stop here, at the `TrapFrame` that `rsp` points at, until `queue` is
    /// woken.
    pub fn block(self, rsp: u64, queue: WaitQueueId) -> Task<Blocked> {
        Task {
            body: self.body,
            state: Blocked { rsp, queue },
        }
    }

    pub fn end(self) -> Task<Ended> {
        Task {
            body: self.body,
            state: Ended,
        }
    }
}

impl Task<Blocked> {
    pub fn waits_in(&self, queue: WaitQueueId) -> bool {
        self.state.queue == queue
    }

    pub fn wake(self) -> Task<Ready> {
        Task {
            body: self.body,
            state: Ready {
                rsp: self.state.rsp,
            },
        }
    }
}
