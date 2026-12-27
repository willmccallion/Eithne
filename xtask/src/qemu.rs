//! The machine that eithne boots on.

use std::env;
use std::path::PathBuf;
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

    /// The directory that QEMU presents as the boot disk.
    pub(crate) fn directory(self) -> PathBuf {
        build_directory().join(match self {
            Self::Shell => "esp",
            Self::SelfTest => "esp-selftest",
        })
    }
}

/// What happens to the changes that a machine makes to its disks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disk {
    /// They are there at the next boot.
    Kept,
    /// They are gone when the machine stops, so machines can run side by side.
    Discarded,
}

impl Disk {
    pub(crate) const ALL: [Self; 2] = [Self::Kept, Self::Discarded];

    /// The data disk. QEMU locks it, so the two kinds have one each.
    pub(crate) fn data_image(self) -> PathBuf {
        build_directory().join(match self {
            Self::Kept => "disk.img",
            Self::Discarded => "test-disk.img",
        })
    }

    /// Whether QEMU keeps changes in a temporary file of its own.
    const fn snapshot(self) -> &'static str {
        match self {
            Self::Kept => "off",
            Self::Discarded => "on",
        }
    }

    /// How QEMU opens the directory with the boot files.
    const fn directory_access(self) -> &'static str {
        match self {
            Self::Kept => "fat:rw",
            Self::Discarded => "fat",
        }
    }
}

/// A command that boots `image`. The caller chooses how to show the console.
///
/// # Errors
///
/// Fails if the environment does not say where the firmware is.
pub fn qemu(image: Image, disk: Disk) -> Result<Command, TaskError> {
    let snapshot = disk.snapshot();
    let boot_drive = format!(
        "format=raw,snapshot={snapshot},file={}:{}",
        disk.directory_access(),
        image.directory().display()
    );
    let data_drive = format!(
        "format=raw,snapshot={snapshot},if=none,id=disk0,file={}",
        disk.data_image().display()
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
