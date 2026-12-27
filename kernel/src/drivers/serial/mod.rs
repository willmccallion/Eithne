//! Console input, from the serial port and the keyboard.

use abi::Errno;
use kernel_core::input::{Input, InputBuffer};

use crate::sched::WaitQueue;
use crate::sync::IrqSpinlock;

/// ASCII ETX, which a terminal sends for Ctrl+C.
pub const CTRL_C: u8 = 0x03;

static TYPED: IrqSpinlock<InputBuffer> = IrqSpinlock::new(InputBuffer::new());

/// Where tasks wait until something is typed.
static TYPED_MORE: WaitQueue = WaitQueue::new();

/// Take in a typed byte and wake the task that waits for one. Called from the
/// interrupt handlers of the serial port and the keyboard.
pub fn push_byte(byte: u8) {
    if byte == CTRL_C {
        TYPED.lock().interrupt();
    } else {
        TYPED.lock().push(byte);
    }
    TYPED_MORE.wake_all();
}

/// Move what was typed to `out`, as much as fits, waiting until there is
/// something.
pub fn read(out: &mut [u8]) -> Result<Input, Errno> {
    TYPED_MORE.wait_until(|| TYPED.lock().read(out))
}
