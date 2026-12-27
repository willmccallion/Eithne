//! Building the kernel, the programs and the disks they boot from.

use std::env;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::TaskError;
use crate::qemu::{Disk, Image, firmware};
use crate::{build_directory, run, workspace};

const KERNEL_TARGET: &str = "x86_64-unknown-uefi";
const PROGRAM_TARGET: &str = "x86_64-unknown-none";

/// The programs in `/bin`.
const COMMANDS: [&str; 8] = [
    "cat", "ls", "mkdir", "poweroff", "rm", "shell", "stat", "write",
];

const DATA_DISK_BYTES: u64 = 64 * 1024 * 1024;

/// Which part of eithne a cargo command is for.
#[derive(Clone, Copy)]
pub enum Part {
    Kernel,
    Programs,
}

impl Part {
    /// Cargo's `subcommand` for this part, optimized as it is when it boots.
    pub fn cargo(self, subcommand: &str) -> Command {
        let mut command = cargo(subcommand);
        let _ = command.args(["--release", "--target", self.target()]);
        for package in self.packages() {
            let _ = command.args(["--package", package]);
        }
        command
    }

    const fn target(self) -> &'static str {
        match self {
            Self::Kernel => KERNEL_TARGET,
            Self::Programs => PROGRAM_TARGET,
        }
    }

    fn packages(self) -> Vec<&'static str> {
        match self {
            Self::Kernel => vec!["eithne"],
            Self::Programs => Image::ALL
                .map(Image::program)
                .into_iter()
                .chain(COMMANDS)
                .collect(),
        }
    }

    fn output(self, file: &str) -> PathBuf {
        build_directory()
            .join(self.target())
            .join("release")
            .join(file)
    }
}

/// Cargo's `subcommand` for this workspace.
pub fn cargo(subcommand: &str) -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    let _ = command.current_dir(workspace()).arg(subcommand);
    command
}

/// Builds eithne and everything that QEMU needs to boot it.
///
/// # Errors
///
/// Fails if the code does not compile or a file cannot be written.
pub fn build_images() -> Result<(), TaskError> {
    // Without the dev shell the build fails too, but does not say why.
    let _ = firmware()?;
    run(&mut Part::Kernel.cargo("build"))?;
    run(&mut Part::Programs.cargo("build"))?;
    for image in Image::ALL {
        fill_boot_directory(image)?;
    }
    for disk in Disk::ALL {
        create_data_disk(&disk.data_image())?;
    }
    Ok(())
}

pub fn kernel_file() -> PathBuf {
    Part::Kernel.output("eithne.efi")
}

/// Puts the files where the firmware and the kernel look for them.
fn fill_boot_directory(image: Image) -> Result<(), TaskError> {
    let firmware_files = image.directory().join("EFI/BOOT");
    let programs = image.directory().join("EFI/eithne");
    copy(&kernel_file(), &firmware_files.join("BOOTX64.EFI"))?;
    copy(
        &Part::Programs.output(image.program()),
        &programs.join("init"),
    )?;
    for command in COMMANDS {
        copy(
            &Part::Programs.output(command),
            &programs.join("bin").join(command),
        )?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<(), TaskError> {
    to.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::copy(from, to))
        .map(|_size| ())
        .map_err(|source| {
            let attempt = format!("copy {} to {}", from.display(), to.display());
            TaskError::host(attempt, source)
        })
}

/// Creates an empty disk, unless there is one already.
fn create_data_disk(path: &Path) -> Result<(), TaskError> {
    match File::create_new(path).and_then(|disk| disk.set_len(DATA_DISK_BYTES)) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => {
            Err(TaskError::host(format!("create {}", path.display()), error))
        }
        Ok(()) | Err(_) => Ok(()),
    }
}
