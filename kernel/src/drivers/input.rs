//! What is typed at the console, on the keyboard or through the serial port.

use abi::{Errno, Signal};
use kernel_core::input::{Input, InputBuffer};
use kernel_core::keyboard::Keyboard;

use crate::process::ProcessGroup;
use crate::sched::{WaitQueue, has_members, send_signal_to_group};
use crate::sync::IrqSpinlock;

static KEYBOARD: IrqSpinlock<Keyboard> = IrqSpinlock::new(Keyboard::new());

struct ConsoleInput {
    typed: InputBuffer,
    /// The processes that Ctrl+C interrupts at once. Without any, it waits for
    /// the next program that reads.
    foreground: Option<ProcessGroup>,
}

static INPUT: IrqSpinlock<ConsoleInput> = IrqSpinlock::new(ConsoleInput {
    typed: InputBuffer::new(),
    foreground: None,
});

/// Where tasks wait until something is typed.
static TYPED_MORE: WaitQueue = WaitQueue::new();

impl ConsoleInput {
    fn interrupt_foreground(&mut self) {
        if let Some(group) = self.foreground {
            self.typed
                .offer_interrupt(|| send_signal_to_group(group, Signal::Interrupt));
        }
    }
}

/// Take in a scan code that the keyboard sent.
pub fn push_scancode(scancode: u8) {
    let character = KEYBOARD.lock().push(scancode);
    if let Some(character) = character {
        push_byte(character);
    }
}

/// Take in a typed byte and wake the task that waits for one.
pub fn push_byte(byte: u8) {
    let mut input = INPUT.lock();
    input.typed.push(byte);
    input.interrupt_foreground();
    drop(input);
    TYPED_MORE.wake_all();
}

/// Choose the processes that Ctrl+C interrupts, also if it was typed before and
/// is still waiting. Fails if the group has no processes.
pub fn set_foreground(group: Option<ProcessGroup>) -> Result<(), Errno> {
    if group.is_some_and(|group| !has_members(group)) {
        return Err(Errno::NotFound);
    }
    let mut input = INPUT.lock();
    input.foreground = group;
    input.interrupt_foreground();
    Ok(())
}

/// Move what was typed to `target`, as much as fits, waiting until there is
/// something.
pub fn read(target: &mut [u8]) -> Result<Input, Errno> {
    TYPED_MORE.wait_until(|| INPUT.lock().typed.read(target))
}
