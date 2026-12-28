//! Builds eithne, boots it in QEMU and checks it.

use std::env;
use std::process::ExitCode;

use xtask::{Changes, TaskError, build_images, build_kept_disk, check, qemu, run, run_boot_tests};

const USAGE: &str = "\
usage: cargo run --release [-- <task>]

  (none)      boot with the console in this terminal
  window      boot with a window for the screen
  build       build everything that a boot needs
  check       check formatting, lints, host tests and the kernel's size
  boot-test   boot, run the self-test and type into the shell";

/// The key before QEMU's own commands: Ctrl-B, so that Ctrl-A reaches eithne.
const QEMU_ESCAPE: &str = "0x02";

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let outcome = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => boot_in_terminal(),
        ["window"] => boot_in_window(),
        ["build"] => build_images(),
        ["check"] => check(),
        ["boot-test"] => run_boot_tests(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = outcome {
        eprintln!("error: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn boot_in_terminal() -> Result<(), TaskError> {
    let disk = build_kept_disk()?;
    println!("To quit QEMU, press Ctrl-B and then X.");
    run(qemu(disk.path(), Changes::Kept)?.args(["-nographic", "-echr", QEMU_ESCAPE]))
}

fn boot_in_window() -> Result<(), TaskError> {
    let disk = build_kept_disk()?;
    run(qemu(disk.path(), Changes::Kept)?.args(["-serial", "stdio", "-vga", "std"]))
}
