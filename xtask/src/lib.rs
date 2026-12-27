//! Builds eithne, boots it in QEMU and checks it.

mod build;
mod check;
mod error;
mod qemu;

use std::path::{Path, PathBuf};
use std::process::Command;

pub use build::build_images;
pub use check::{check, run_boot_tests};
pub use error::TaskError;
pub use qemu::{Disk, Image, qemu};

/// Where the workspace is on this computer.
fn workspace() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

/// Where cargo and the boot images put their output.
fn build_directory() -> PathBuf {
    workspace().join("target")
}

/// Runs `command` in this terminal and waits for it to succeed.
///
/// # Errors
///
/// Fails if the program cannot be started or reports a failure.
pub fn run(command: &mut Command) -> Result<(), TaskError> {
    let status = command.status().map_err(|source| {
        let attempt = format!("start {}", command.get_program().display());
        TaskError::host(attempt, source)
    })?;
    if status.success() {
        return Ok(());
    }
    Err(TaskError::Failed {
        command: format!("{command:?}"),
        status,
    })
}
