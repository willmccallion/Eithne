//! The machine that eithne boots on.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::TaskError;
use crate::{build_directory, workspace};

/// Names the UEFI firmware image. The dev shell sets it.
const FIRMWARE_VARIABLE: &str = "OVMF_X64";

/// Which program the kernel starts first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Image {
    /// The one that keeps a shell running.
    Shell,
    /// The self-test program.
    SelfTest,
}

impl Image {
    pub(crate) const ALL: [Self; 2] = [Self::Shell, Self::SelfTest];

    /// The package of the first program.
    pub(crate) const fn program(self) -> &'static str {
        match self {
            Self::Shell => "init",
            Self::SelfTest => "selftest",
        }
    }

    /// Where the disk for tests is, which each build creates anew.
    #[must_use]
    pub fn disk(self) -> PathBuf {
        build_directory().join(match self {
            Self::Shell => "test-shell.img",
            Self::SelfTest => "test-selftest.img",
        })
    }
}

/// The directory that QEMU presents as the disk with the kernel.
pub fn boot_directory() -> PathBuf {
    build_directory().join("esp")
}

/// What happens to the changes that a machine makes to its disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changes {
    /// They are there at the next boot.
    Kept,
    /// They are gone when the machine stops, so machines can share a disk.
    Discarded,
}

impl Changes {
    /// Whether QEMU keeps changes in a temporary file of its own.
    const fn snapshot(self) -> &'static str {
        match self {
            Self::Kept => "off",
            Self::Discarded => "on",
        }
    }
}

/// A command that boots with the files on `disk`. The caller chooses how to show
/// the console.
///
/// # Errors
///
/// Fails if the environment does not say where the firmware is.
pub fn qemu(disk: &Path, changes: Changes) -> Result<Command, TaskError> {
    let boot_drive = format!(
        "format=raw,snapshot=on,file=fat:{}",
        boot_directory().display()
    );
    let data_drive = format!(
        "format=raw,snapshot={},if=none,id=disk0,file={}",
        changes.snapshot(),
        disk.display()
    );

    let mut command = Command::new("qemu-system-x86_64");
    let _ = command
        .current_dir(workspace())
        .args(["-bios", &firmware()?])
        .args(["-drive", &boot_drive])
        .args(["-drive", &data_drive])
        .args(["-device", "virtio-blk-pci,drive=disk0"])
        .args(["-net", "none"]);
    Ok(command)
}

pub fn firmware() -> Result<String, TaskError> {
    env::var(FIRMWARE_VARIABLE).map_err(|_| TaskError::MissingFirmware {
        variable: FIRMWARE_VARIABLE,
    })
}
