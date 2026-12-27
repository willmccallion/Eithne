//! A virtual machine running eithne.

use std::env::{self, VarError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

use crate::console::{Console, Interruption};
use crate::error::BootError;

/// Longest wait for any one piece of output, booting included. Software
/// emulation on a busy machine is slow.
const TIME_LIMIT: Duration = Duration::from_mins(2);

/// The least memory eithne has to run in. The firmware takes most of it and
/// does not start with much less.
const MEMORY: &str = "48M";

/// Names the UEFI firmware image; the dev shell and the Makefile set it.
const FIRMWARE_VARIABLE: &str = "OVMF_X64";

/// Every shell prompt starts with this, followed by the working directory.
const PROMPT_START: &str = "eithne:";
const PROMPT_END: &str = "$ ";
const ENTER: u8 = b'\r';

/// Which program the kernel starts first.
#[derive(Debug, Clone, Copy)]
pub enum Image {
    /// The interactive shell.
    Shell,
    /// The self-test program.
    SelfTest,
}

impl Image {
    const fn directory(self) -> &'static str {
        match self {
            Self::Shell => "esp",
            Self::SelfTest => "esp-selftest",
        }
    }
}

/// A running virtual machine. Dropping it stops QEMU.
#[derive(Debug)]
pub struct Machine {
    qemu: Child,
    keyboard: ChildStdin,
    console: Console,
}

impl Machine {
    /// Starts QEMU with `image` as its boot disk.
    ///
    /// # Errors
    ///
    /// Fails if the firmware or QEMU cannot be found.
    pub fn boot(image: Image) -> Result<Self, BootError> {
        let firmware = env::var(FIRMWARE_VARIABLE).map_err(missing_firmware)?;
        let mut qemu = qemu_command(&firmware, image)
            .spawn()
            .map_err(|source| host_error("start qemu-system-x86_64", source))?;
        let keyboard = qemu.stdin.take().ok_or_else(|| lost_pipe("input"))?;
        let output = qemu.stdout.take().ok_or_else(|| lost_pipe("output"))?;
        Ok(Self {
            qemu,
            keyboard,
            console: Console::new(output),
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

    /// Returns what the machine prints before the next `expected`.
    ///
    /// # Errors
    ///
    /// Fails if the kernel panics, QEMU stops, or `expected` takes too long.
    pub fn read_until(&mut self, expected: &str) -> Result<String, BootError> {
        self.console
            .read_until(expected, TIME_LIMIT)
            .map_err(|interruption| self.describe(&interruption, expected))
    }

    fn read_to_prompt(&mut self) -> Result<String, BootError> {
        let output = self.read_until(PROMPT_START)?;
        let _working_directory = self.read_until(PROMPT_END)?;
        Ok(output)
    }

    fn send(&mut self, keys: &[u8]) -> Result<(), BootError> {
        self.keyboard
            .write_all(keys)
            .and_then(|()| self.keyboard.flush())
            .map_err(|source| host_error("type into QEMU", source))
    }

    fn describe(&self, interruption: &Interruption, expected: &str) -> BootError {
        let transcript = self.console.transcript().to_owned();
        let expected = expected.to_owned();
        match interruption {
            Interruption::Panicked => BootError::Panicked { transcript },
            Interruption::TimedOut => BootError::TimedOut {
                expected,
                transcript,
            },
            Interruption::Stopped => BootError::Stopped {
                expected,
                transcript,
            },
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // Both fail only if QEMU has already stopped.
        let _ = self.qemu.kill();
        let _ = self.qemu.wait();
    }
}

fn qemu_command(firmware: &str, image: Image) -> Command {
    let build_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    let mut command = Command::new("qemu-system-x86_64");
    let _ = command
        .args(["-accel", "tcg", "-m", MEMORY, "-bios", firmware])
        .args(["-net", "none", "-display", "none", "-no-reboot"])
        .args(["-serial", "stdio", "-monitor", "none"])
        .args(["-drive", &boot_drive(&build_directory, image)])
        .args(["-drive", &data_drive(&build_directory)])
        .args(["-device", "virtio-blk-pci,drive=disk0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}

/// Tests share the build output, so writes go to a temporary overlay.
fn boot_drive(build_directory: &Path, image: Image) -> String {
    let directory: PathBuf = build_directory.join(image.directory());
    format!("format=raw,snapshot=on,file=fat:{}", directory.display())
}

fn data_drive(build_directory: &Path) -> String {
    let disk = build_directory.join("test-disk.img");
    format!(
        "format=raw,snapshot=on,if=none,id=disk0,file={}",
        disk.display()
    )
}

fn missing_firmware(error: VarError) -> BootError {
    host_error(
        &format!("read the firmware path from {FIRMWARE_VARIABLE} (run `make boot-test`)"),
        io::Error::other(error),
    )
}

fn lost_pipe(stream: &str) -> BootError {
    host_error(
        &format!("open QEMU's {stream}"),
        io::Error::from(io::ErrorKind::BrokenPipe),
    )
}

fn host_error(attempt: &str, source: io::Error) -> BootError {
    BootError::Host {
        attempt: attempt.to_owned(),
        source,
    }
}
