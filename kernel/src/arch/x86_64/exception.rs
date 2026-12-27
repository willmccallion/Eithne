//! CPU exceptions. One that a program causes gets it the page that it needs, or
//! becomes a signal to it. Any other means that the kernel cannot go on.

use core::arch::asm;

use abi::{Errno, Signal};

use super::cpu::halt;
use super::paging::{MapError, current_cr3};
use super::trap_frame::TrapFrame;
use crate::mm::addr::VirtAddr;
use crate::println;
use crate::process::signal::force_signal;
use crate::process::with_current_process;
use crate::sched::end_largest_process;

pub const NMI: u8 = 2;
pub const BREAKPOINT: u8 = 3;
pub const DOUBLE_FAULT: u8 = 8;
const PAGE_FAULT: u8 = 14;

/// Set in the error code of a page fault if the page's permissions caused it.
const FAULT_ON_PRESENT_PAGE: u64 = 1 << 0;
/// Set in the error code of a page fault if a write caused it.
const FAULT_ON_WRITE: u64 = 1 << 1;

struct Exception {
    name: &'static str,
    /// What a program gets that causes it, unless it is never a program's fault.
    signal: Option<Signal>,
}

impl Exception {
    const fn from_vector(vector: u8) -> Self {
        let (name, signal) = match vector {
            0 => ("Divide Error (#DE)", Some(Signal::ArithmeticError)),
            1 => ("Debug (#DB)", Some(Signal::Trap)),
            NMI => ("NMI", None),
            BREAKPOINT => ("Breakpoint (#BP)", Some(Signal::Trap)),
            4 => ("Overflow (#OF)", Some(Signal::SegmentationFault)),
            5 => ("Bound Range (#BR)", Some(Signal::SegmentationFault)),
            6 => ("Invalid Opcode (#UD)", Some(Signal::IllegalInstruction)),
            7 => (
                "Device Not Available (#NM)",
                Some(Signal::IllegalInstruction),
            ),
            DOUBLE_FAULT => ("Double Fault (#DF)", None),
            10 => ("Invalid TSS (#TS)", None),
            11 => ("Segment Not Present (#NP)", Some(Signal::SegmentationFault)),
            12 => ("Stack-Segment Fault (#SS)", Some(Signal::SegmentationFault)),
            13 => (
                "General Protection Fault (#GP)",
                Some(Signal::SegmentationFault),
            ),
            PAGE_FAULT => ("Page Fault (#PF)", Some(Signal::SegmentationFault)),
            16 => ("x87 FP Exception (#MF)", Some(Signal::ArithmeticError)),
            17 => ("Alignment Check (#AC)", Some(Signal::SegmentationFault)),
            18 => ("Machine Check (#MC)", None),
            19 => ("SIMD FP Exception (#XM)", Some(Signal::ArithmeticError)),
            _ => ("Unknown exception", None),
        };
        Self { name, signal }
    }
}

/// Send the program that caused an exception its signal, or halt the machine.
pub fn handle_exception(vector: u8, frame: &TrapFrame) {
    let exception = Exception::from_vector(vector);
    match exception.signal {
        Some(_) if frame.is_from_user_mode() && vector == PAGE_FAULT => {
            handle_page_fault(frame.error_code);
        }
        Some(signal) if frame.is_from_user_mode() => force_signal(signal),
        _ => halt_with(exception.name, frame),
    }
}

/// Provide the page that the program needs to go on, or send a signal if it may
/// not use that page. Without memory for the page, the program gets here again
/// once there is some.
fn handle_page_fault(error_code: u64) {
    let address = faulting_address();
    let page = with_current_process(|process| {
        let memory = &mut process.memory;
        let page = if error_code & FAULT_ON_WRITE != 0 {
            memory.page_to_write(address)
        } else if error_code & FAULT_ON_PRESENT_PAGE == 0 {
            memory.page_to_read(address)
        } else {
            Err(MapError::NotMapped)
        };
        Ok(page?)
    });
    match page {
        Ok(_) => {}
        Err(Errno::NoMemory) => end_largest_process(),
        Err(_) => force_signal(Signal::SegmentationFault),
    }
}

/// The address that the last page fault was about.
fn faulting_address() -> VirtAddr {
    let cr2: u64;
    // SAFETY: reading CR2 has no side effects.
    unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags)) };
    VirtAddr::new(cr2)
}

/// Print what is known about an exception in the kernel, and halt.
fn halt_with(name: &str, frame: &TrapFrame) -> ! {
    println!();
    println!("========================================");
    println!("  KERNEL PANIC: {}", name);
    println!("========================================");
    println!(
        "  vector={:#x}  error_code={:#x}",
        frame.vector, frame.error_code
    );
    if frame.vector == PAGE_FAULT.into() {
        print_page_fault_flags(frame.error_code);
    }
    println!();
    print_registers(frame);
    println!();
    println!("  --- system halted ---");
    println!();
    halt()
}

fn print_page_fault_flags(error_code: u64) {
    println!(
        "  #PF flags: P={} W={} U={} RSVD={} I/D={}",
        error_code & 1,
        (error_code >> 1) & 1,
        (error_code >> 2) & 1,
        (error_code >> 3) & 1,
        (error_code >> 4) & 1,
    );
}

fn print_registers(frame: &TrapFrame) {
    println!("  RIP={:#018x}  RSP={:#018x}", frame.rip, frame.rsp);
    println!(
        "  CS={:#06x}  SS={:#06x}  RFLAGS={:#018x}",
        frame.cs, frame.ss, frame.rflags
    );
    println!(
        "  CR2={:#018x}  CR3={:#018x}",
        faulting_address().as_u64(),
        current_cr3().as_u64()
    );
    println!();
    println!("  RAX={:#018x}  RBX={:#018x}", frame.rax, frame.rbx);
    println!("  RCX={:#018x}  RDX={:#018x}", frame.rcx, frame.rdx);
    println!("  RSI={:#018x}  RDI={:#018x}", frame.rsi, frame.rdi);
    println!("  RBP={:#018x}  R8 ={:#018x}", frame.rbp, frame.r8);
    println!("  R9 ={:#018x}  R10={:#018x}", frame.r9, frame.r10);
    println!("  R11={:#018x}  R12={:#018x}", frame.r11, frame.r12);
    println!("  R13={:#018x}  R14={:#018x}", frame.r13, frame.r14);
    println!("  R15={:#018x}", frame.r15);
}
