//! Building the kernel, the programs and the disks they boot from.

use std::env;
use std::fs::{self, File};
use std::iter::once;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::disk::{KeptDisk, Program, create_disk};
use crate::error::TaskError;
use crate::qemu::{Image, boot_directory, firmware};
use crate::{build_directory, run, workspace};

const KERNEL_TARGET: &str = "x86_64-unknown-uefi";
const PROGRAM_TARGET: &str = "x86_64-unknown-none";

/// What the kernel calls the program that it starts.
const FIRST_PROGRAM: &str = "init";
/// The other programs in `/bin`.
const COMMANDS: [&str; 8] = [
    "cat", "ls", "mkdir", "poweroff", "rm", "shell", "stat", "write",
];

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
    // Another task may be at it too.
    let _until_done = lock_images()?;
    copy(
        &kernel_file(),
        &boot_directory().join("EFI/BOOT/BOOTX64.EFI"),
    )?;
    for image in Image::ALL {
        create_disk(&image.disk(), &programs(image))?;
    }
    Ok(())
}

/// Builds what [`build_images`] does, and gives the kept disk the new programs.
///
/// # Errors
///
/// Fails if the build does, or if the disk is in use or damaged.
pub fn build_kept_disk() -> Result<KeptDisk, TaskError> {
    build_images()?;
    KeptDisk::prepare(&programs(Image::Shell))
}

pub fn kernel_file() -> PathBuf {
    Part::Kernel.output("eithne.efi")
}

/// Waits until no other task puts images together. The next one waits until the
/// returned file is closed.
fn lock_images() -> Result<File, TaskError> {
    let path = build_directory().join("images.lock");
    let lock = File::create(&path).and_then(|file| {
        file.lock()?;
        Ok(file)
    });
    lock.map_err(|source| TaskError::host(format!("lock {}", path.display()), source))
}

/// The programs on the disk that `image` boots with.
fn programs(image: Image) -> Vec<Program> {
    let first = Program {
        name: FIRST_PROGRAM,
        file: Part::Programs.output(image.program()),
    };
    let commands = COMMANDS.map(|name| Program {
        name,
        file: Part::Programs.output(name),
    });
    once(first).chain(commands).collect()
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
