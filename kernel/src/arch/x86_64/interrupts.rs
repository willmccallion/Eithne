//! Interrupts from devices, and the two controllers that pass them on.

use super::port::Port;
use super::serial;
use crate::drivers::input;
use crate::{println, sched};

/// The vector of the first interrupt, right after the CPU's exceptions.
pub const FIRST_VECTOR: u8 = 32;
/// The vector of the last interrupt.
pub const LAST_VECTOR: u8 = FIRST_VECTOR + 2 * INPUT_COUNT - 1;

/// How many devices can be connected to one controller.
const INPUT_COUNT: u8 = 8;
/// The input of the first controller that the second one is connected to.
const SECOND_CONTROLLER_INPUT: u8 = 2;

const TIMER: u8 = 0;
const KEYBOARD: u8 = 1;
const SERIAL: u8 = 4;

const START_SETUP: u8 = 0x11;
const MODE_8086: u8 = 0x01;
const END_OF_INTERRUPT: u8 = 0x20;

// SAFETY: the keyboard only has scan codes for whoever reads this port.
const KEYBOARD_DATA: Port = unsafe { Port::new(0x60) };

// SAFETY: nothing is behind this port. Writing to it takes as long as the
// controllers need between two commands.
const DELAY: Port = unsafe { Port::new(0x80) };

/// An 8259 interrupt controller.
struct Controller {
    command: Port,
    data: Port,
}

const FIRST: Controller = Controller::at(0x20);
const SECOND: Controller = Controller::at(0xA0);

impl Controller {
    const fn at(port: u16) -> Self {
        Self {
            // SAFETY: this module only lets those interrupts through that have a
            // handler.
            command: unsafe { Port::new(port) },
            // SAFETY: as above.
            data: unsafe { Port::new(port + 1) },
        }
    }

    /// Set the controller up. `connection` says how it is connected to the
    /// other one, and `enabled` has a bit for each input that it passes on.
    fn init(&self, first_vector: u8, connection: u8, enabled: u8) {
        self.command.write(START_SETUP);
        DELAY.write(0);
        for value in [first_vector, connection, MODE_8086, !enabled] {
            self.data.write(value);
            DELAY.write(0);
        }
    }
}

/// Set up both controllers, and let the interrupts through that have a handler.
pub fn init() {
    let enabled = 1 << TIMER | 1 << KEYBOARD | 1 << SERIAL;
    FIRST.init(FIRST_VECTOR, 1 << SECOND_CONTROLLER_INPUT, enabled);
    SECOND.init(FIRST_VECTOR + INPUT_COUNT, SECOND_CONTROLLER_INPUT, 0);
}

/// Respond to the interrupt with this vector.
pub fn handle_interrupt(vector: u8) {
    let input = vector - FIRST_VECTOR;
    match input {
        // The switch itself happens in `check_resched`, after this returns.
        TIMER => sched::timer_tick(),
        KEYBOARD => input::push_scancode(KEYBOARD_DATA.read()),
        SERIAL => {
            while let Some(byte) = serial::read_byte() {
                input::push_byte(byte);
            }
        }
        _ => println!("[interrupts] nothing handles number {input}"),
    }
    if input >= INPUT_COUNT {
        SECOND.command.write(END_OF_INTERRUPT);
    }
    FIRST.command.write(END_OF_INTERRUPT);
}
