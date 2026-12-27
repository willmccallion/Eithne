//! The segments of the kernel and of programs, and the stacks on which the CPU
//! handles interrupts.
//!
//! In 64-bit mode, every segment covers all memory. What is left of them is
//! what the CPU may do while it uses one.

use core::arch::asm;
use core::array::from_fn;
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::sync::Once;

// A selector is the offset of a descriptor in the table, and the lowest
// privilege that may use it in the last two bits.
pub const KERNEL_CS: u16 = 0x08;
const KERNEL_DS: u16 = 0x10;
/// User data sits below user code because SYSRET loads SS from
/// `SYSRET_SELECTOR_BASE + 8` and CS from `SYSRET_SELECTOR_BASE + 16`.
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;
pub const SYSRET_SELECTOR_BASE: u16 = USER_DS - 8;
const _: () = assert!(USER_CS == SYSRET_SELECTOR_BASE + 16);
const TSS_SELECTOR: u16 = 0x28;

/// Which stack of the [`TaskStateSegment`] the CPU handles a double fault on.
pub const DOUBLE_FAULT_STACK_INDEX: u8 = 1;
/// Which one it handles a non-maskable interrupt on.
pub const NMI_STACK_INDEX: u8 = 2;

/// Descriptors for code and data. The CPU sets the accessed bit of one that it
/// uses, so all have it from the start.
const DATA: u64 = 1 << 40 | 1 << 41 | 1 << 44 | 1 << 47;
const CODE: u64 = DATA | 1 << 43 | 1 << 53;
const FOR_USER: u64 = 3 << 45;

const TSS_PRESENT_AND_AVAILABLE: u64 = 0x89 << 40;

/// Two descriptors describe the task state segment, which has the last place.
type DescriptorTable = [u64; 7];

/// Tells the CPU which stacks to use.
///
/// The addresses are in halves because they start at an odd multiple of four.
/// The alignment keeps it on one page, as the CPU needs it.
#[repr(C, align(128))]
struct TaskStateSegment {
    reserved_0: u32,
    /// For an interrupt that arrives while a program runs.
    kernel_stack: [AtomicU32; 2],
    unused_stacks: [u32; 4],
    reserved_1: [u32; 2],
    /// For interrupts that always get a stack of their own, counted from 1.
    interrupt_stacks: [[u32; 2]; 7],
    reserved_2: [u32; 2],
    reserved_3: u16,
    io_permissions_offset: u16,
}

/// How long the CPU takes the segment to be, without the space at the end.
const TSS_SIZE: usize = 104;

/// The kernel has this ready before it can allocate memory.
#[repr(C, align(16))]
struct InterruptStack(UnsafeCell<[u8; Self::SIZE]>);

// SAFETY: only the CPU uses it, while it handles an interrupt.
unsafe impl Sync for InterruptStack {}

impl InterruptStack {
    const SIZE: usize = 8 * 1024;

    const fn new() -> Self {
        Self(UnsafeCell::new([0; Self::SIZE]))
    }

    /// The first address past the stack, which grows down from there.
    fn top(&self) -> u64 {
        (self.0.get().expose_provenance() + Self::SIZE) as u64
    }
}

static DOUBLE_FAULT_STACK: InterruptStack = InterruptStack::new();
static NMI_STACK: InterruptStack = InterruptStack::new();

static TASK_STATE: Once<TaskStateSegment> = Once::new();
static DESCRIPTORS: Once<DescriptorTable> = Once::new();

/// What the CPU needs to find a table.
#[repr(C, packed)]
pub struct TablePointer {
    last_byte: u16,
    start: u64,
}

impl TablePointer {
    pub fn to<T>(table: &'static T) -> Self {
        Self {
            last_byte: (size_of::<T>() - 1) as u16,
            start: ptr::from_ref(table) as u64,
        }
    }
}

const fn halves(address: u64) -> [u32; 2] {
    [address as u32, (address >> 32) as u32]
}

impl TaskStateSegment {
    fn new() -> Self {
        let mut interrupt_stacks = [[0; 2]; 7];
        for (index, stack) in [
            (DOUBLE_FAULT_STACK_INDEX, &DOUBLE_FAULT_STACK),
            (NMI_STACK_INDEX, &NMI_STACK),
        ] {
            interrupt_stacks[usize::from(index) - 1] = halves(stack.top());
        }
        Self {
            reserved_0: 0,
            kernel_stack: from_fn(|_| AtomicU32::new(0)),
            unused_stacks: [0; 4],
            reserved_1: [0; 2],
            interrupt_stacks,
            reserved_2: [0; 2],
            reserved_3: 0,
            // Past the end, so programs may not use any port.
            io_permissions_offset: TSS_SIZE as u16,
        }
    }

    fn descriptors(&'static self) -> [u64; 2] {
        let start = ptr::from_ref(self) as u64;
        let low = TSS_PRESENT_AND_AVAILABLE
            | (TSS_SIZE - 1) as u64
            | (start & 0xFF_FFFF) << 16
            | (start >> 24 & 0xFF) << 56;
        [low, start >> 32]
    }
}

/// Load the kernel's own segments. Interrupts must be off.
pub fn init() {
    let Some(task_state) = TASK_STATE.set(TaskStateSegment::new()) else {
        return;
    };
    let [tss_low, tss_high] = task_state.descriptors();
    let table = [
        0,
        CODE,
        DATA,
        DATA | FOR_USER,
        CODE | FOR_USER,
        tss_low,
        tss_high,
    ];
    if let Some(table) = DESCRIPTORS.set(table) {
        load(&TablePointer::to(table));
    }
}

fn load(table: &TablePointer) {
    // SAFETY: the table has the segments that the selectors stand for, and
    // stays in place. The stack is as before once the far return is done.
    unsafe {
        asm!(
            "lgdt [{table}]",
            "push {KERNEL_CS}",
            "lea {scratch}, [rip + 2f]",
            "push {scratch}",
            "retfq",
            "2:",
            "mov ds, {data:x}",
            "mov es, {data:x}",
            "mov ss, {data:x}",
            "mov fs, {none:x}",
            "mov gs, {none:x}",
            "ltr {task_state:x}",
            table = in(reg) table,
            KERNEL_CS = const KERNEL_CS,
            data = in(reg) KERNEL_DS,
            none = in(reg) 0_u16,
            task_state = in(reg) TSS_SELECTOR,
            scratch = out(reg) _,
            options(preserves_flags),
        );
    }
}

/// Set the stack for interrupts that arrive while a program runs, which has to
/// be the current task's kernel stack. Interrupts must be off.
pub fn set_kernel_stack(top: u64) {
    if let Some(task_state) = TASK_STATE.get() {
        for (place, half) in task_state.kernel_stack.iter().zip(halves(top)) {
            place.store(half, Ordering::Relaxed);
        }
    }
}
