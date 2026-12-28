//! What the CPU does for each interrupt: run a stub, which leads to a handler.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;

use super::exception::{BREAKPOINT, DOUBLE_FAULT, NMI, handle_exception};
use super::gdt::{DOUBLE_FAULT_STACK_INDEX, KERNEL_CS, NMI_STACK_INDEX, TablePointer};
use super::interrupts::{FIRST_VECTOR, LAST_VECTOR, handle_interrupt};
use super::trap_frame::{TrapFrame, push_registers};
use crate::println;
use crate::sched::check_resched;

/// Last vector that the CPU reserves for exceptions.
const LAST_EXCEPTION: u8 = FIRST_VECTOR - 1;
/// What the stub that all later vectors share reports.
const UNUSED_VECTOR: u8 = LAST_VECTOR + 1;
const STUB_COUNT: usize = UNUSED_VECTOR as usize + 1;

/// The exceptions for which the CPU pushes an error code, a bit for each.
const VECTORS_WITH_ERROR_CODE: u32 = 1 << 8 | 0b11111 << 10 | 1 << 17 | 1 << 21 | 1 << 29 | 1 << 30;

/// The distance between the stubs of two vectors.
const STUB_SIZE: usize = 16;

const PRESENT: u8 = 1 << 7;
/// Interrupts are off in the handler.
const INTERRUPT_GATE: u8 = 0xE;
/// Programs can raise the interrupt themselves.
const FOR_USER: u8 = 3 << 5;

/// Where the CPU goes for one interrupt, and on which stack.
#[derive(Clone, Copy)]
#[repr(C)]
struct Gate {
    handler_low: u16,
    selector: u16,
    /// 0 for the kernel stack in use.
    stack_index: u8,
    attributes: u8,
    handler_middle: u16,
    handler_high: u32,
    reserved: u32,
}

/// A gate for every vector.
#[repr(C, align(16))]
struct GateTable(UnsafeCell<[Gate; 256]>);

// SAFETY: only `init` changes the table, and nothing else uses it before that.
unsafe impl Sync for GateTable {}

static GATES: GateTable = GateTable(UnsafeCell::new([Gate::MISSING; 256]));

impl Gate {
    const MISSING: Self = Self {
        handler_low: 0,
        selector: 0,
        stack_index: 0,
        attributes: 0,
        handler_middle: 0,
        handler_high: 0,
        reserved: 0,
    };

    fn for_vector(vector: u8) -> Self {
        // SAFETY: the assembly below has this many stubs of this size.
        let stubs = unsafe { &interrupt_stubs };
        let handler = stubs[usize::from(vector.min(UNUSED_VECTOR))].as_ptr() as u64;
        let stack_index = match vector {
            DOUBLE_FAULT => DOUBLE_FAULT_STACK_INDEX,
            NMI => NMI_STACK_INDEX,
            _ => 0,
        };
        let privilege = if vector == BREAKPOINT { FOR_USER } else { 0 };
        Self {
            handler_low: handler as u16,
            selector: KERNEL_CS,
            stack_index,
            attributes: PRESENT | INTERRUPT_GATE | privilege,
            handler_middle: (handler >> 16) as u16,
            handler_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

/// Handle interrupts here.
///
/// # Safety
/// The kernel's segments must be loaded, and this must not have run before.
pub unsafe fn init() {
    // SAFETY: the table is not in use before this.
    let gates = unsafe { &mut *GATES.0.get() };
    for (vector, gate) in (0..=u8::MAX).zip(gates) {
        *gate = Gate::for_vector(vector);
    }
    let pointer = TablePointer::to(&GATES);
    // SAFETY: every gate leads to a stub, and the table stays in place.
    unsafe { asm!("lidt [{}]", in(reg) &raw const pointer, options(nostack)) };
}

unsafe extern "C" {
    static interrupt_stubs: [[u8; STUB_SIZE]; STUB_COUNT];
}

// A stub for each vector in use, which completes the TrapFrame with an error
// code, if the CPU does not push one, and the vector.
global_asm!(
    ".balign {STUB_SIZE}",
    "interrupt_stubs:",
    ".set vector, 0",
    ".rept {STUB_COUNT}",
    ".balign {STUB_SIZE}",
    ".if vector > {LAST_EXCEPTION} || (({VECTORS_WITH_ERROR_CODE} >> vector) & 1) == 0",
    "push 0",
    ".endif",
    ".byte 0x68", // push, with the 32-bit number that follows
    ".long vector",
    "jmp isr_common",
    ".set vector, vector + 1",
    ".endr",
    STUB_SIZE = const STUB_SIZE,
    STUB_COUNT = const STUB_COUNT,
    LAST_EXCEPTION = const LAST_EXCEPTION,
    VECTORS_WITH_ERROR_CODE = const VECTORS_WITH_ERROR_CODE,
);

// Saves the registers, calls the handler, and then resumes the interrupted task
// or the one that takes over from it. The first argument is in RCX, and
// `check_resched` returns the RSP of the task to resume.
global_asm!(
    ".balign 16",
    "isr_common:",
    push_registers!(),
    // Unlike the other flags, the CPU keeps the interrupted program's DF.
    "cld",
    "mov rcx, rsp",
    "sub rsp, 32", // shadow space
    "call {dispatch}",
    "add rsp, 32",
    "mov rcx, rsp",
    "sub rsp, 32",
    "call {check_resched}",
    "mov rsp, rax",
    "jmp resume_task",
    dispatch = sym dispatch,
    check_resched = sym check_resched,
);

extern "C" fn dispatch(frame: &TrapFrame) {
    match frame.vector as u8 {
        vector @ 0..=LAST_EXCEPTION => handle_exception(vector, frame),
        vector @ FIRST_VECTOR..=LAST_VECTOR => handle_interrupt(vector),
        _ => println!("[interrupts] one came that no device has"),
    }
}
