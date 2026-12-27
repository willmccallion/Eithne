//! What has to hold before a change is done.

use std::fs;

use crate::build::{Part, build_images, cargo, kernel_file};
use crate::error::TaskError;
use crate::run;

/// Lower this when the kernel shrinks. Raise it only for code worth the space.
const KERNEL_MAX_BYTES: u64 = 139_264;

/// Checks formatting, lints, host tests and the size of the kernel.
///
/// # Errors
///
/// Fails at the first check that does not pass.
pub fn check() -> Result<(), TaskError> {
    run(cargo("fmt").args(["--all", "--check"]))?;
    lint()?;
    run(&mut cargo("test"))?;
    check_kernel_size()
}

fn lint() -> Result<(), TaskError> {
    let host_crates = ["--all-targets"];
    let boot_tests = ["--all-targets", "--package", "boot-tests"];
    for mut clippy in [Part::Kernel.cargo("clippy"), Part::Programs.cargo("clippy")] {
        run(clippy.args(["--", "-D", "warnings"]))?;
    }
    for targets in [&host_crates[..], &boot_tests] {
        run(cargo("clippy").args(targets).args(["--", "-D", "warnings"]))?;
    }
    Ok(())
}

fn check_kernel_size() -> Result<(), TaskError> {
    run(&mut Part::Kernel.cargo("build"))?;
    let kernel = kernel_file();
    let size_bytes = fs::metadata(&kernel)
        .map_err(|source| TaskError::host(format!("measure {}", kernel.display()), source))?
        .len();
    println!("kernel: {size_bytes} of {KERNEL_MAX_BYTES} bytes");
    if size_bytes > KERNEL_MAX_BYTES {
        return Err(TaskError::KernelTooLarge {
            size_bytes,
            limit_bytes: KERNEL_MAX_BYTES,
        });
    }
    Ok(())
}

/// Boots eithne in QEMU, runs its self-test and types into its shell.
///
/// # Errors
///
/// Fails if eithne does not build or a test does not pass.
pub fn run_boot_tests() -> Result<(), TaskError> {
    build_images()?;
    run(cargo("test").args(["--package", "boot-tests"]))
}
