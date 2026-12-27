//! Devices as files.

use core::mem::MaybeUninit;
use core::ptr;

use libsys::syscall::{
    sys_exec, sys_mkdir, sys_open, sys_readdir, sys_stat, sys_unlink, sys_write,
};
use libsys::{Errno, FileType, OpenFlags};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};

pub const CASES: &[Case] = cases![
    the_console_is_a_device,
    the_console_can_be_opened_again,
    the_device_directory_lists_the_console,
    devices_cannot_be_changed,
    devices_are_not_programs,
];

fn the_console_is_a_device() -> Result<(), Failure> {
    let stat = sys_stat("/dev/console").map_err(|errno| Failure::Call {
        name: "stat",
        errno,
    })?;
    expect(stat.file_type == FileType::CharDevice, "it has that type")
}

fn the_console_can_be_opened_again() -> Result<(), Failure> {
    let fd = succeeds("open", sys_open("/dev/console", OpenFlags::WRITE_ONLY))?;
    let written = succeeds("write", sys_write(fd, b"\n"))?;
    expect(written == 1, "it takes what is written")
}

fn the_device_directory_lists_the_console() -> Result<(), Failure> {
    let mut buffer = [const { MaybeUninit::uninit() }; 8];
    let entries = sys_readdir("/dev", &mut buffer).map_err(|errno| Failure::Call {
        name: "readdir",
        errno,
    })?;
    expect(
        entries.iter().any(|entry| entry.name() == b"console"),
        "the console is in there",
    )
}

fn devices_cannot_be_changed() -> Result<(), Failure> {
    let create = OpenFlags::WRITE_ONLY | OpenFlags::CREATE;
    for returned in [
        sys_unlink("/dev/console"),
        sys_mkdir("/dev/directory"),
        sys_open("/dev/file", create),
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
        failed_with(sys_exec("/dev/console", ptr::null()), Errno::NotExecutable),
        "exec refuses the console",
    )
}
