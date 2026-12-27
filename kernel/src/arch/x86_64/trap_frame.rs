//! The registers of code that stopped, on the kernel stack of its task.

use super::gdt::{KERNEL_CS, USER_CS, USER_DS};
use crate::mm::addr::VirtAddr;
use crate::mm::layout::USER_SPACE_END;

/// Interrupts on. The other bit is always set.
const RFLAGS_START: u64 = 0x202;
/// The RFLAGS bits that hold results of arithmetic, and the direction flag.
const RFLAGS_ARITHMETIC: u64 = 0xCD5;

/// What a function finds above its return address, and may overwrite.
const SHADOW_SPACE: u64 = 32;
const RETURN_ADDRESS_SIZE: u64 = 8;

/// All registers of the code that an interrupt, an exception or a system call
/// stopped. A task that is to run starts or goes on from one of these.
///
/// The CPU saves the last five fields itself, except for a system call.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
pub struct TrapFrame {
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
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// Assembly that saves the general registers, from `rax` to `r15`.
macro_rules! push_registers {
    () => {
        "push rax
         push rbx
         push rcx
         push rdx
         push rsi
         push rdi
         push rbp
         push r8
         push r9
         push r10
         push r11
         push r12
         push r13
         push r14
         push r15"
    };
}

/// Assembly that restores what `push_registers` saved.
macro_rules! pop_registers {
    () => {
        "pop r15
         pop r14
         pop r13
         pop r12
         pop r11
         pop r10
         pop r9
         pop r8
         pop rbp
         pop rdi
         pop rsi
         pop rdx
         pop rcx
         pop rbx
         pop rax"
    };
}

pub(super) use {pop_registers, push_registers};

impl TrapFrame {
    /// The start of a kernel thread.
    pub fn kernel(entry_point: fn() -> !, stack_top: VirtAddr) -> Self {
        Self {
            rip: entry_point as usize as u64,
            rsp: stack_top.as_u64() - SHADOW_SPACE - RETURN_ADDRESS_SIZE,
            cs: KERNEL_CS.into(),
            rflags: RFLAGS_START,
            ..Self::default()
        }
    }

    /// The start of a program, or of a function that the kernel calls in it.
    pub fn user(entry_point: VirtAddr, stack_pointer: VirtAddr) -> Self {
        Self {
            rip: entry_point.as_u64(),
            rsp: stack_pointer.as_u64(),
            cs: USER_CS.into(),
            ss: USER_DS.into(),
            rflags: RFLAGS_START,
            ..Self::default()
        }
    }

    /// These registers, but sure to resume a program in user mode. `None` if
    /// it would resume at an address that programs cannot use.
    pub const fn for_user_mode(self) -> Option<Self> {
        if self.rip >= USER_SPACE_END.as_u64() {
            return None;
        }
        Some(Self {
            cs: USER_CS as u64,
            ss: USER_DS as u64,
            rflags: RFLAGS_START | self.rflags & RFLAGS_ARITHMETIC,
            ..self
        })
    }

    /// Whether a program was running, and not the kernel.
    pub const fn is_from_user_mode(&self) -> bool {
        self.cs == USER_CS as u64
    }

    /// The arguments of a system call.
    pub const fn arguments(&self) -> [usize; 6] {
        [
            self.rdi as usize,
            self.rsi as usize,
            self.rdx as usize,
            self.r10 as usize,
            self.r8 as usize,
            self.r9 as usize,
        ]
    }
}
