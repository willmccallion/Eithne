//! Console input, from the serial port and the keyboard.

use core::sync::atomic::{AtomicU64, Ordering};

use kernel_core::input::{Input, InputBuffer};

use crate::sched;
use crate::sync::{IrqSpinlock, Once};

static SERIAL_INPUT: Once<IrqSpinlock<InputBuffer>> = Once::new();

/// Task ID of the task blocked waiting for serial input, or 0 if none.
/// The IRQ handler checks this to know which specific task to wake.
pub static SERIAL_READER_TID: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    let _ = SERIAL_INPUT.call_once(|| IrqSpinlock::new(InputBuffer::new()));
}

/// ASCII ETX, which a terminal sends for Ctrl+C.
pub const CTRL_C: u8 = 0x03;

/// Take in a typed byte and wake the task that waits for one. Called from the
/// interrupt handlers of the serial port and the keyboard.
pub fn push_byte(byte: u8) {
    let Some(input) = SERIAL_INPUT.get() else {
        return;
    };
    if byte == CTRL_C {
        input.lock().interrupt();
    } else {
        input.lock().push(byte);
    }

    let tid = SERIAL_READER_TID.swap(0, Ordering::AcqRel);
    if tid != 0 {
        sched::wake_serial_reader(tid);
    }
}

/// Move what was typed to `out`, as much as there is and fits.
pub fn read(out: &mut [u8]) -> Input {
    SERIAL_INPUT
        .get()
        .map_or(Input::Nothing, |input| input.lock().read(out))
}

/// Whether a read would find nothing.
pub fn is_empty() -> bool {
    SERIAL_INPUT
        .get()
        .is_none_or(|input| input.lock().is_empty())
}
