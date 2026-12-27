//! What is typed at the console, on the keyboard or through the serial port.

use abi::Errno;
use kernel_core::input::{Input, InputBuffer};
use kernel_core::keyboard::Keyboard;

use crate::sched::WaitQueue;
use crate::sync::IrqSpinlock;

static KEYBOARD: IrqSpinlock<Keyboard> = IrqSpinlock::new(Keyboard::new());

static TYPED: IrqSpinlock<InputBuffer> = IrqSpinlock::new(InputBuffer::new());

/// Where tasks wait until something is typed.
static TYPED_MORE: WaitQueue = WaitQueue::new();

/// Take in a scan code that the keyboard sent.
pub fn push_scancode(scancode: u8) {
    let character = KEYBOARD.lock().push(scancode);
    if let Some(character) = character {
        push_byte(character);
    }
}

/// Take in a typed byte and wake the task that waits for one.
pub fn push_byte(byte: u8) {
    TYPED.lock().push(byte);
    TYPED_MORE.wake_all();
}

/// Move what was typed to `target`, as much as fits, waiting until there is
/// something.
pub fn read(target: &mut [u8]) -> Result<Input, Errno> {
    TYPED_MORE.wait_until(|| TYPED.lock().read(target))
}
