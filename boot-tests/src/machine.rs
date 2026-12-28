//! A virtual machine running eithne.

use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};

use xtask::{Disk, Image, qemu};

use crate::console::Console;
use crate::error::BootError;
use crate::monitor::Monitor;

/// The least memory eithne has to run in. The firmware takes most of it and
/// does not start with much less.
const MEMORY: &str = "48M";

/// Every shell prompt starts with this, followed by the working directory.
const PROMPT_START: &str = "eithne:";
const PROMPT_END: &str = "$ ";
const ENTER: u8 = b'\r';

/// A running virtual machine. Dropping it stops QEMU.
#[derive(Debug)]
pub struct Machine {
    qemu: Child,
    serial_port: UnixStream,
    console: Console,
    monitor: Monitor,
}

impl Machine {
    /// Starts QEMU with `image` as its boot disk.
    ///
    /// # Errors
    ///
    /// Fails if the firmware or QEMU cannot be found.
    pub fn boot(image: Image) -> Result<Self, BootError> {
        let (serial_port, serial_end) = connection()?;
        let (monitor, monitor_end) = connection()?;
        let output = serial_port.try_clone().map_err(no_connection)?;
        let qemu = qemu(image, Disk::Discarded)
            .map_err(BootError::Setup)?
            .args(["-accel", "tcg", "-m", MEMORY])
            .args(["-display", "none", "-no-reboot", "-monitor", "none"])
            .args(["-chardev", "socket,id=serial,fd=0"])
            .args(["-serial", "chardev:serial"])
            .args(["-chardev", "socket,id=monitor,fd=1"])
            .args(["-qmp", "chardev:monitor"])
            .stdin(serial_end)
            .stdout(monitor_end)
            .spawn()
            .map_err(|source| BootError::host("start qemu-system-x86_64", source))?;
        Ok(Self {
            qemu,
            serial_port,
            console: Console::new(output),
            monitor: Monitor::new(monitor)?,
        })
    }

    /// Boots the shell and waits for its first prompt.
    ///
    /// # Errors
    ///
    /// Fails if the machine does not reach the prompt.
    pub fn boot_to_prompt() -> Result<Self, BootError> {
        let mut machine = Self::boot(Image::Shell)?;
        let _boot_messages = machine.read_to_prompt()?;
        Ok(machine)
    }

    /// Runs one shell command and returns what it printed.
    ///
    /// # Errors
    ///
    /// Fails if the next prompt does not appear.
    pub fn run(&mut self, command: &str) -> Result<String, BootError> {
        self.type_text(command)?;
        self.press(ENTER)?;
        let _end_of_line = self.read_until("\n")?;
        self.read_to_prompt()
    }

    /// Types `text`, waiting for the shell to echo each character.
    ///
    /// # Errors
    ///
    /// Fails if a character is not echoed.
    pub fn type_text(&mut self, text: &str) -> Result<(), BootError> {
        for character in text.chars() {
            let mut buffer = [0; 4];
            let encoded = character.encode_utf8(&mut buffer);
            self.send(encoded.as_bytes())?;
            let _before_echo = self.read_until(encoded)?;
        }
        Ok(())
    }

    /// Sends one key without waiting for an echo.
    ///
    /// # Errors
    ///
    /// Fails if QEMU has stopped.
    pub fn press(&mut self, key: u8) -> Result<(), BootError> {
        self.send(&[key])
    }

    /// Presses a key of the keyboard, or several at once as in `ctrl-c`. All
    /// other functions type into the serial port.
    ///
    /// # Errors
    ///
    /// Fails if QEMU does not know the key or has stopped.
    pub fn press_on_keyboard(&mut self, keys: &str) -> Result<(), BootError> {
        self.monitor.run(&format!("sendkey {keys}"))
    }

    /// Returns what the machine prints before the next `expected`.
    ///
    /// # Errors
    ///
    /// Fails if the kernel panics, QEMU stops, or `expected` takes too long.
    pub fn read_until(&mut self, expected: &str) -> Result<String, BootError> {
        self.console.wait_for(expected)
    }

    fn read_to_prompt(&mut self) -> Result<String, BootError> {
        let output = self.read_until(PROMPT_START)?;
        let _working_directory = self.read_until(PROMPT_END)?;
        Ok(output)
    }

    fn send(&mut self, keys: &[u8]) -> Result<(), BootError> {
        self.serial_port
            .write_all(keys)
            .map_err(|source| BootError::host("type into QEMU", source))
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // Both fail only if QEMU has already stopped.
        let _ = self.qemu.kill();
        let _ = self.qemu.wait();
    }
}

/// Returns the test's end and QEMU's end of a new connection.
fn connection() -> Result<(UnixStream, Stdio), BootError> {
    let (own_end, qemu_end) = UnixStream::pair().map_err(no_connection)?;
    Ok((own_end, OwnedFd::from(qemu_end).into()))
}

fn no_connection(source: io::Error) -> BootError {
    BootError::host("connect to QEMU", source)
}
