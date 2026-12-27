//! How descriptors share open files.

use core::ffi::CStr;

use libsys::file::{Fd, STDIN, STDOUT, sys_close, sys_dup2, sys_open, sys_read, sys_write};
use libsys::{Errno, OpenFlags, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    copies_share_their_position,
    children_share_the_position,
    standard_streams_can_be_closed,
    the_lowest_free_descriptor_is_used,
    unopened_descriptors_cannot_be_copied,
];

fn create(path: &CStr) -> Result<Fd, Errno> {
    let flags = OpenFlags::READ_WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    sys_open(path, flags)
}

fn expect_contents(path: &CStr, contents: &[u8]) -> Result<(), Failure> {
    let mut buffer = [0; 16];
    let fd = sys_open(path, OpenFlags::READ_ONLY)?;
    let length = sys_read(fd, &mut buffer)?;
    expect(
        &buffer[..length] == contents,
        "each write follows the one before",
    )
}

fn copies_share_their_position() -> Result<(), Failure> {
    let fd = create(c"/tmp/copies")?;
    let copy = sys_dup2(fd, Fd(20))?;
    let _ = sys_write(fd, b"one")?;
    let _ = sys_write(copy, b"two")?;
    expect_contents(c"/tmp/copies", b"onetwo")
}

fn children_share_the_position() -> Result<(), Failure> {
    let fd = create(c"/tmp/children")?;
    let status = run_in_child(|| u8::from(sys_write(fd, b"child") != Ok(5)))?;
    expect(
        status == WaitStatus::Exited(0),
        "the child wrote every byte",
    )?;
    let _ = sys_write(fd, b"parent")?;
    expect_contents(c"/tmp/children", b"childparent")
}

fn standard_streams_can_be_closed() -> Result<(), Failure> {
    sys_close(STDOUT)?;
    expect(
        failed_with(sys_write(STDOUT, b"x"), Errno::InvalidArgument),
        "nothing is written any more",
    )
}

fn the_lowest_free_descriptor_is_used() -> Result<(), Failure> {
    sys_close(STDIN)?;
    expect(create(c"/tmp/lowest")? == STDIN, "it takes the free place")
}

fn unopened_descriptors_cannot_be_copied() -> Result<(), Failure> {
    const UNOPENED: Fd = Fd(100);
    for target in [UNOPENED, Fd(101)] {
        expect(
            failed_with(sys_dup2(UNOPENED, target), Errno::InvalidArgument),
            "there is nothing to copy",
        )?;
    }
    Ok(())
}
