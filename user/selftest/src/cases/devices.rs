//! Devices as files.

use core::ptr;

use libsys::file::{read_directory, sys_mkdir, sys_open, sys_stat, sys_unlink, sys_write};
use libsys::process::sys_exec;
use libsys::{Errno, FileType, OpenFlags};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};

pub const CASES: &[Case] = cases![
    the_console_is_a_device,
    the_console_can_be_opened_again,
    the_device_directory_lists_the_console,
    devices_cannot_be_changed,
    devices_are_not_programs,
];

fn the_console_is_a_device() -> Result<(), Failure> {
    let stat = sys_stat(c"/dev/console")?;
    expect(stat.file_type == FileType::CharDevice, "it has that type")
}

fn the_console_can_be_opened_again() -> Result<(), Failure> {
    let fd = sys_open(c"/dev/console", OpenFlags::WRITE_ONLY)?;
    let written = sys_write(fd, b"\n")?;
    expect(written == 1, "it takes what is written")
}

fn the_device_directory_lists_the_console() -> Result<(), Failure> {
    let entries = read_directory(c"/dev")?;
    expect(
        entries.iter().any(|entry| entry.name() == b"console"),
        "the console is in there",
    )
}

fn devices_cannot_be_changed() -> Result<(), Failure> {
    let create = OpenFlags::WRITE_ONLY | OpenFlags::CREATE;
    for returned in [
        sys_unlink(c"/dev/console"),
        sys_mkdir(c"/dev/directory"),
        sys_open(c"/dev/file", create).map(drop),
    ] {
        expect(
            failed_with(returned, Errno::PermissionDenied),
            "the device directory stays as it is",
        )?;
    }
    Ok(())
}

fn devices_are_not_programs() -> Result<(), Failure> {
    expect(
        sys_exec(c"/dev/console", ptr::null()) == Errno::NotExecutable,
        "exec refuses the console",
    )
}
