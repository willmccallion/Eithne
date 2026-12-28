//! A virtual machine running eithne.

use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use xtask::{Changes, Image, qemu};

use crate::console::{Console, TIME_LIMIT};
use crate::disk::PrivateDisk;
use crate::error::BootError;
use crate::monitor::Monitor;

/// The least memory eithne has to run in. The firmware takes most of it and
/// does not start with much less.
const MEMORY: &str = "48M";

/// Every shell prompt starts with this, followed by the working directory.
const PROMPT_START: &str = "eithne:";
const PROMPT_END: &str = "$ ";
const ENTER: u8 = b'\r';

/// How QEMU lists the registers of a CPU that waits for an interrupt.
const HALTED: &str = "HLT=1";
/// What comes before the flags in that list, which are hexadecimal.
const FLAGS_START: &str = "RFL=";
const FLAGS_LENGTH: usize = 8;
/// Set in the flags while interrupts are on.
const INTERRUPT_FLAG: u32 = 1 << 9;

/// What comes before the number of writes in QEMU's statistics of a disk.
const DISK_WRITES: &str = "\"wr_operations\": ";

/// How often to ask QEMU for a state while waiting for it to change.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// A running virtual machine. Dropping it stops QEMU.
#[derive(Debug)]
pub struct Machine {
    qemu: Child,
    serial_port: UnixStream,
    console: Console,
    monitor: Monitor,
}

impl Machine {
    /// Starts QEMU with the files of `image`. What it changes is gone when the
    /// machine stops.
    ///
    /// # Errors
    ///
    /// Fails if the firmware or QEMU cannot be found.
    pub fn boot(image: Image) -> Result<Self, BootError> {
        Self::start(&image.disk(), Changes::Discarded)
    }

    /// Starts QEMU with a disk that keeps what the machine changes.
    ///
    /// # Errors
    ///
    /// Fails if the firmware or QEMU cannot be found.
    pub fn boot_from(disk: &PrivateDisk) -> Result<Self, BootError> {
        Self::start(disk.path(), Changes::Kept)
    }

    fn start(disk: &Path, changes: Changes) -> Result<Self, BootError> {
        let (serial_port, serial_end) = connection()?;
        let (monitor, monitor_end) = connection()?;
        let output = serial_port.try_clone().map_err(no_connection)?;
        let qemu = qemu(disk, changes)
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

    /// Runs `poweroff` and waits for the machine to stop.
    ///
    /// # Errors
    ///
    /// Fails if it does not stop, or panics.
    pub fn turn_off(mut self) -> Result<(), BootError> {
        match self.run("poweroff") {
            Err(BootError::Stopped { .. }) => Ok(()),
            Err(error) => Err(error),
            Ok(output) => Err(BootError::StillOn { output }),
        }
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

    /// Sends the CPU the interrupt that tells of broken hardware.
    ///
    /// # Errors
    ///
    /// Fails if QEMU has stopped.
    pub fn report_hardware_failure(&mut self) -> Result<(), BootError> {
        self.monitor.run("nmi")
    }

    /// Lets the disk transfer one more request, and then only a byte a second.
    ///
    /// # Errors
    ///
    /// Fails if QEMU has stopped.
    pub fn stall_disk(&mut self) -> Result<(), BootError> {
        self.monitor.run("block_set_io_throttle disk0 1 0 0 0 0 0")
    }

    /// Waits until the CPU is halted with interrupts off, which only a broken
    /// machine could wake it from.
    ///
    /// # Errors
    ///
    /// Fails if that takes too long or QEMU has stopped.
    pub fn wait_until_halted(&mut self) -> Result<(), BootError> {
        self.wait_for_state(
            HALTED,
            |monitor| monitor.query("info registers"),
            |registers| registers.contains(HALTED) && !has_interrupts_on(registers),
        )
    }

    /// Waits until the disk has completed `count` writes since the machine started.
    ///
    /// # Errors
    ///
    /// Fails if that takes too long or QEMU has stopped.
    pub fn wait_for_disk_writes(&mut self, count: u64) -> Result<(), BootError> {
        self.wait_for_state(DISK_WRITES, Monitor::disk_statistics, |statistics| {
            most_disk_writes(statistics).is_some_and(|written| written >= count)
        })
    }

    /// Asks QEMU with `query` until the answer satisfies `is_reached`.
    fn wait_for_state(
        &mut self,
        expected: &str,
        query: impl Fn(&mut Monitor) -> Result<String, BootError>,
        is_reached: impl Fn(&str) -> bool,
    ) -> Result<(), BootError> {
        let deadline = Instant::now() + TIME_LIMIT;
        loop {
            let answer = query(&mut self.monitor)?;
            if is_reached(&answer) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(BootError::TimedOut {
                    expected: expected.to_owned(),
                    transcript: answer,
                });
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    /// Returns what the machine prints before the next `expected`.
    ///
    /// # Errors
    ///
    /// Fails if the kernel panics, QEMU stops, or `expected` takes too long.
    pub fn read_until(&mut self, expected: &str) -> Result<String, BootError> {
        self.console.wait_for(expected)
    }

    /// Returns what the machine prints before the next prompt.
    ///
    /// # Errors
    ///
    /// Fails if the prompt does not appear.
    pub fn read_to_prompt(&mut self) -> Result<String, BootError> {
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

/// Whether interrupts are on, which is also the answer if `registers` does not
/// have the flags.
fn has_interrupts_on(registers: &str) -> bool {
    registers
        .split_once(FLAGS_START)
        .and_then(|(_, flags)| u32::from_str_radix(flags.get(..FLAGS_LENGTH)?, 16).ok())
        .is_none_or(|flags| flags & INTERRUPT_FLAG != 0)
}

/// How many writes the busiest disk has completed. That is the one with the
/// files, as the firmware writes only a few settings to the other.
fn most_disk_writes(statistics: &str) -> Option<u64> {
    let counts = statistics.split(DISK_WRITES).skip(1);
    counts
        .filter_map(|rest| {
            let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
            digits.parse().ok()
        })
        .max()
}

/// Returns the test's end and QEMU's end of a new connection.
fn connection() -> Result<(UnixStream, Stdio), BootError> {
    let (own_end, qemu_end) = UnixStream::pair().map_err(no_connection)?;
    Ok((own_end, OwnedFd::from(qemu_end).into()))
}

fn no_connection(source: io::Error) -> BootError {
    BootError::host("connect to QEMU", source)
}
