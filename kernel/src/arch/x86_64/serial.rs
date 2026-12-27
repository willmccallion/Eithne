//! The first serial port, which carries the console from the first line on.

use core::hint::spin_loop;

use super::port::Port;

const DATA: Port = register(0);
const INTERRUPT_ENABLE: Port = register(1);
const FIFO_CONTROL: Port = register(2);
const LINE_CONTROL: Port = register(3);
const MODEM_CONTROL: Port = register(4);
const LINE_STATUS: Port = register(5);

// While the divisor can be reached, these take the place of two others.
const DIVISOR_LOW: Port = DATA;
const DIVISOR_HIGH: Port = INTERRUPT_ENABLE;

/// The fastest that the port can do, 115200 bits per second.
const DIVISOR: u16 = 1;

const INTERRUPT_WHEN_RECEIVED: u8 = 1 << 0;

const FIFO_ENABLE: u8 = 1 << 0;
const FIFO_CLEAR_RECEIVED: u8 = 1 << 1;
const FIFO_CLEAR_SENT: u8 = 1 << 2;

const LINE_8_BITS: u8 = 0b11;
const LINE_REACH_DIVISOR: u8 = 1 << 7;

const MODEM_TERMINAL_READY: u8 = 1 << 0;
const MODEM_REQUEST_TO_SEND: u8 = 1 << 1;
/// Lets the port's interrupts through to the interrupt controller.
const MODEM_INTERRUPTS: u8 = 1 << 3;

const STATUS_RECEIVED: u8 = 1 << 0;
const STATUS_CAN_SEND: u8 = 1 << 5;

const fn register(index: u16) -> Port {
    const FIRST: u16 = 0x3F8;
    // SAFETY: a serial port only sends and receives bytes, and raises
    // interrupts that the kernel handles.
    unsafe { Port::new(FIRST + index) }
}

/// Set up the port, without interrupts for now.
pub fn init() {
    let [divisor_low, divisor_high] = DIVISOR.to_le_bytes();
    INTERRUPT_ENABLE.write(0);
    LINE_CONTROL.write(LINE_REACH_DIVISOR);
    DIVISOR_LOW.write(divisor_low);
    DIVISOR_HIGH.write(divisor_high);
    LINE_CONTROL.write(LINE_8_BITS);
    FIFO_CONTROL.write(FIFO_ENABLE | FIFO_CLEAR_RECEIVED | FIFO_CLEAR_SENT);
    MODEM_CONTROL.write(MODEM_TERMINAL_READY | MODEM_REQUEST_TO_SEND | MODEM_INTERRUPTS);
}

/// Raise an interrupt for received bytes from here on.
pub fn enable_interrupt() {
    INTERRUPT_ENABLE.write(INTERRUPT_WHEN_RECEIVED);
}

/// Send text, where each line starts at the left again.
pub fn write(text: &[u8]) {
    for &byte in text {
        if byte == b'\n' {
            write_byte(b'\r');
        }
        write_byte(byte);
    }
}

fn write_byte(byte: u8) {
    while LINE_STATUS.read() & STATUS_CAN_SEND == 0 {
        spin_loop();
    }
    DATA.write(byte);
}

/// The next byte that was received, if there is one.
pub fn read_byte() -> Option<u8> {
    let has_byte = LINE_STATUS.read() & STATUS_RECEIVED != 0;
    has_byte.then(|| DATA.read())
}
