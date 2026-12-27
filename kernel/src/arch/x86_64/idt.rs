//! Interrupt Descriptor Table for x86_64.
//!
//! Maps interrupt vectors (0-255) to handler functions.
//! Vectors 0-31 are CPU exceptions, 32-47 are PIC IRQs.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;

use super::exception::{BREAKPOINT, DOUBLE_FAULT, NMI, handle_exception};
use super::gdt;
use super::interrupts::irq_handler;
use super::trap_frame::{TrapFrame, push_registers};
use crate::println;
use crate::sched::check_resched;

const IDT_ENTRIES: usize = 256;

/// Last vector that the CPU reserves for exceptions.
const EXCEPTION_END: u8 = 31;
/// First vector used by PIC IRQs (IRQ0 = timer).
const IRQ_BASE: u8 = 32;
/// Last PIC IRQ vector (IRQ15).
const IRQ_END: u8 = 47;
/// What the stub that all later vectors share reports.
const UNUSED_VECTOR: u8 = IRQ_END + 1;
const STUB_COUNT: usize = UNUSED_VECTOR as usize + 1;

/// The exceptions for which the CPU pushes an error code, a bit for each.
const VECTORS_WITH_ERROR_CODE: u32 = 1 << 8 | 0b11111 << 10 | 1 << 17 | 1 << 21 | 1 << 29 | 1 << 30;

/// The distance between the stubs of two vectors.
const STUB_SIZE: usize = 16;

/// A single IDT gate descriptor (16 bytes in 64-bit mode).
#[derive(Clone, Copy)]
#[repr(C, packed)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    _reserved: u32,
}

impl IdtEntry {
    const fn empty() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            _reserved: 0,
        }
    }

    /// Interrupt gate (type 0xE) — clears IF on entry.
    const fn interrupt_gate(handler: u64, selector: u16, ist_index: u8, dpl: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector,
            ist: ist_index & 0x7,
            type_attr: 0x80 | ((dpl & 0x3) << 5) | 0x0E,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            _reserved: 0,
        }
    }
}

// A stub for each vector in use, which completes the TrapFrame with an error code, if
// the CPU does not push one, and the vector.
global_asm!(
    ".balign {STUB_SIZE}",
    "interrupt_stubs:",
    ".set vector, 0",
    ".rept {STUB_COUNT}",
    ".balign {STUB_SIZE}",
    ".if vector > {EXCEPTION_END} || (({VECTORS_WITH_ERROR_CODE} >> vector) & 1) == 0",
    "push 0",
    ".endif",
    ".byte 0x68", // push, with the 32-bit number that follows
    ".long vector",
    "jmp isr_common",
    ".set vector, vector + 1",
    ".endr",
    STUB_SIZE = const STUB_SIZE,
    STUB_COUNT = const STUB_COUNT,
    EXCEPTION_END = const EXCEPTION_END,
    VECTORS_WITH_ERROR_CODE = const VECTORS_WITH_ERROR_CODE,
);

unsafe extern "C" {
    static interrupt_stubs: [[u8; STUB_SIZE]; STUB_COUNT];
}

// Common handler: save registers, call the Rust dispatcher, then resume the
// interrupted task or the one that takes over from it.
// Uses MS x64 ABI: first arg in RCX, 32-byte shadow space required.
global_asm!(
    ".align 16",
    "isr_common:",
    push_registers!(),
    // Unlike the other flags, the CPU keeps the interrupted program's DF.
    "cld",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {dispatch}",
    "add rsp, 32",
    // check_resched(interrupted RSP) returns the RSP of the task to resume.
    "mov rcx, rsp",
    "sub rsp, 32",
    "call {check_resched}",
    "mov rsp, rax",
    "jmp resume_task",
    dispatch       = sym interrupt_dispatch,
    check_resched  = sym check_resched,
);

#[repr(C, align(16))]
struct IdtStorage {
    entries: UnsafeCell<[IdtEntry; IDT_ENTRIES]>,
}
unsafe impl Sync for IdtStorage {}

static IDT_STORAGE: IdtStorage = IdtStorage {
    entries: UnsafeCell::new([IdtEntry::empty(); IDT_ENTRIES]),
};

#[repr(C, packed)]
struct IdtPointer {
    limit: u16,
    base: u64,
}

pub fn init() {
    println!("[idt] initializing ({} entries)", IDT_ENTRIES);

    let entries = unsafe { &mut *IDT_STORAGE.entries.get() };
    // SAFETY: the assembly above has this many stubs of this size.
    let stubs = unsafe { &interrupt_stubs };

    for (vector, entry) in (0..=u8::MAX).zip(entries.iter_mut()) {
        let stub = &stubs[usize::from(vector.min(UNUSED_VECTOR))];
        let ist = match vector {
            DOUBLE_FAULT => 1,
            NMI => 2,
            _ => 0,
        };
        // Programs may run `int3`, but not raise any other interrupt.
        let dpl = if vector == BREAKPOINT { 3 } else { 0 };
        *entry = IdtEntry::interrupt_gate(stub.as_ptr() as u64, gdt::KERNEL_CS, ist, dpl);
    }

    let idtr = IdtPointer {
        limit: (IDT_ENTRIES * size_of::<IdtEntry>() - 1) as u16,
        base: entries.as_ptr() as u64,
    };

    unsafe {
        asm!("lidt [{}]", in(reg) &idtr, options(nostack));
    }

    println!("[idt] loaded at {:#x}", entries.as_ptr() as u64);
}

#[unsafe(no_mangle)]
extern "C" fn interrupt_dispatch(frame: &TrapFrame) {
    let vector = frame.vector as u8;
    match vector {
        0..=EXCEPTION_END => handle_exception(vector, frame),
        IRQ_BASE..=IRQ_END => irq_handler(vector - IRQ_BASE),
        _ => println!("[int] unexpected interrupt"),
    }
}
