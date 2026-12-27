//! x86_64 kernel-thread context switching.
//!
//! Every task's `saved_rsp` points at an `InterruptFrame` on its kernel stack.
//! All tasks resume via a single path: load RSP, pop GPRs, `iretq`.
//!
//! - **Preempted tasks**: `isr_common` built the frame, and resumes the one
//!   that `check_resched` returns.
//! - **New tasks**: `TaskStack::place_frame` writes a synthetic frame pointing
//!   at the entry point with interrupts enabled.
//! - **Cooperative yield**: `yield_now` builds a synthetic frame (resume label
//!   = the instruction after `yield_now` returns), saves RSP, loads the next
//!   task's RSP, and falls into `sched_iretq_exit`.

use core::arch::global_asm;
use core::mem::offset_of;

use kernel_core::buddy::Order;

use crate::arch::x86_64::gdt::KERNEL_CS;
use crate::arch::x86_64::syscall::SyscallFrame;
use crate::ipc::signal::deliver_pending_signal;
use crate::mm::addr::{PAGE_SIZE, PhysAddr, VirtAddr, phys_to_virt};
use crate::mm::frame;

#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    // CPU-pushed:
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// RFLAGS for a new kernel thread: IF=1 + reserved bit 1.
const RFLAGS_KERNEL_IF: u64 = 0x202;

impl InterruptFrame {
    /// The frame a kernel thread starts from, with interrupts enabled.
    pub fn for_kernel_thread(entry_fn: fn() -> !, stack_top: VirtAddr) -> Self {
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            vector: 0xFF,
            error_code: 0,
            rip: entry_fn as usize as u64,
            cs: KERNEL_CS.into(),
            rflags: RFLAGS_KERNEL_IF,
            rsp: stack_top.as_u64(),
            ss: 0,
        }
    }
}

/// A task's kernel stack, freed when dropped.
pub struct TaskStack {
    bottom: PhysAddr,
}

impl TaskStack {
    const PAGES: usize = 16;

    pub fn allocate() -> Option<Self> {
        let bottom = frame::alloc_pages(Order::containing(Self::PAGES)?)?;
        Some(Self { bottom })
    }

    /// The first address past the stack, which grows down from there.
    pub fn top(&self) -> VirtAddr {
        phys_to_virt(self.bottom).offset((Self::PAGES * PAGE_SIZE) as u64)
    }

    /// Place the frame a new task starts from at the top of its stack.
    /// Returns the RSP to resume it with.
    pub fn place_frame(&self, frame: InterruptFrame) -> u64 {
        let rsp = self.top().as_u64() - size_of::<InterruptFrame>() as u64;
        // SAFETY: the stack is mapped, larger than a frame and not in use yet.
        unsafe { (rsp as *mut InterruptFrame).write(frame) };
        rsp
    }
}

impl Drop for TaskStack {
    fn drop(&mut self) {
        if let Some(order) = Order::containing(Self::PAGES) {
            // SAFETY: `allocate` took the block with this order, and only a
            // task that no longer runs is dropped.
            unsafe { frame::dealloc_pages(self.bottom, order) };
        }
    }
}

// Resumes the task whose InterruptFrame RSP points at. Signals are delivered
// here, on the stack of the task they are for, because one that ends the task
// switches away from this stack.
global_asm!(
    ".align 16",
    ".globl sched_iretq_exit",
    "sched_iretq_exit:",
    "test byte ptr [rsp + {CS}], 3",
    "jz .Lrestore_registers",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {deliver_pending_signal}",
    "add rsp, 32",
    ".Lrestore_registers:",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16", // skip vector + error_code
    "iretq",
    CS = const offset_of!(InterruptFrame, cs),
    deliver_pending_signal = sym deliver_pending_signal,
);

// resume_frame(frame: *const SyscallFrame), MS ABI: rcx.
global_asm!(
    ".globl resume_frame",
    "resume_frame:",
    "cli",
    "mov rsp, rcx",
    "jmp sched_iretq_exit",
);

// yield_now(old_rsp_ptr: *mut u64, new_rsp: u64), MS ABI: rcx, rdx.
// Builds a synthetic InterruptFrame on the current kernel stack so this task
// can be resumed via sched_iretq_exit.  The saved RIP points at .Lresume,
// which executes `ret` back to yield_cpu's caller.
//
// Uses R10/R11 as scratch (volatile in MS ABI, not used for arg passing here).

global_asm!(
    ".align 16",
    ".globl yield_now",
    "yield_now:",
    // Stash args in volatile regs not used for passing (r10, r11)
    "mov r10, rcx", // r10 = old_rsp_ptr
    "mov r11, rdx", // r11 = new_rsp
    // Build iretq frame (high address → low address on stack):
    "xor eax, eax",
    "push rax",           // ss = 0
    "lea rax, [rsp + 8]", // rsp value before this frame (8 = size of ss slot)
    "push rax",           // rsp
    "pushfq",             // rflags (captures current IF state)
    "push 0x8",           // cs = KERNEL_CS
    "lea rax, [rip + .Lyield_resume]",
    "push rax",  // rip = resume label
    "push 0",    // error_code
    "push 0xFF", // vector
    // Push all GPRs (rax clobbered above — saved value is 0xFF from last push; fine)
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    // RSP now points at the InterruptFrame. Save into *old_rsp_ptr.
    "mov [r10], rsp",
    // Switch to new task and resume via iretq.
    "mov rsp, r11",
    "jmp sched_iretq_exit",
    // Resume label: this task is scheduled back in. iretq lands here.
    ".Lyield_resume:",
    "ret", // return to yield_cpu's caller
);

unsafe extern "C" {
    pub fn yield_now(old_rsp_ptr: *mut u64, new_rsp: u64);

    /// Drop everything below `frame` on the current kernel stack and resume
    /// the program whose registers it holds, all of them included.
    ///
    /// # Safety
    /// The frame must lie on the current task's kernel stack and lead back to
    /// user mode. The calling functions never get to clean up.
    pub fn resume_frame(frame: *const SyscallFrame) -> !;
}
