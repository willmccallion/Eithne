//! Builds eithne, boots it in QEMU and checks it.

mod build;
mod check;
mod disk;
mod error;
mod qemu;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

pub use build::{build_images, build_kept_disk};
pub use check::{check, run_boot_tests};
pub use disk::{DiskState, KeptDisk, check_disk};
pub use error::TaskError;
pub use qemu::{Changes, Image, qemu};

/// Where the workspace is on this computer.
fn workspace() -> &'static Path {
    let own_package = Path::new(env!("CARGO_MANIFEST_DIR"));
    own_package.parent().unwrap_or(own_package)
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
    let status = status_of(command)?;
    if status.success() {
        return Ok(());
    }
    Err(TaskError::Failed {
        command: format!("{command:?}"),
        status,
    })
}

/// Runs `command` in this terminal and waits for it to end in any way.
fn status_of(command: &mut Command) -> Result<ExitStatus, TaskError> {
    command.status().map_err(|source| {
        let attempt = format!("start {}", command.get_program().display());
        TaskError::host(attempt, source)
    })
}
