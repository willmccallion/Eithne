//! How descriptors share open files.

use libsys::io::{STDIN, STDOUT};
use libsys::syscall::{sys_close, sys_dup2, sys_open, sys_read, sys_write};
use libsys::{Errno, OpenFlags, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    copies_share_their_position,
    children_share_the_position,
    standard_streams_can_be_closed,
    the_lowest_free_descriptor_is_used,
    unopened_descriptors_cannot_be_copied,
];

fn create(path: &str) -> Result<usize, Failure> {
    let flags = OpenFlags::READ_WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    succeeds("open", sys_open(path, flags))
}

fn expect_contents(path: &str, contents: &[u8]) -> Result<(), Failure> {
    let mut buffer = [0; 16];
    let fd = succeeds("open", sys_open(path, OpenFlags::READ_ONLY))?;
    let length = succeeds("read", sys_read(fd, &mut buffer))?;
    expect(
        &buffer[..length] == contents,
        "each write follows the one before",
    )
}

fn copies_share_their_position() -> Result<(), Failure> {
    const COPY: usize = 20;
    let fd = create("/tmp/copies")?;
    let _ = succeeds("dup2", sys_dup2(fd, COPY))?;
    let _ = succeeds("write", sys_write(fd, b"one"))?;
    let _ = succeeds("write", sys_write(COPY, b"two"))?;
    expect_contents("/tmp/copies", b"onetwo")
}

fn children_share_the_position() -> Result<(), Failure> {
    let fd = create("/tmp/children")?;
    let status = run_in_child(|| u8::from(sys_write(fd, b"child") != 5))?;
    expect(
        status == WaitStatus::Exited(0),
        "the child wrote every byte",
    )?;
    let _ = succeeds("write", sys_write(fd, b"parent"))?;
    expect_contents("/tmp/children", b"childparent")
}

fn standard_streams_can_be_closed() -> Result<(), Failure> {
    let _ = succeeds("close", sys_close(STDOUT))?;
    expect(
        failed_with(sys_write(STDOUT, b"x"), Errno::InvalidArgument),
        "nothing is written any more",
    )
}

fn the_lowest_free_descriptor_is_used() -> Result<(), Failure> {
    let _ = succeeds("close", sys_close(STDIN))?;
    expect(create("/tmp/lowest")? == STDIN, "it takes the free place")
}

fn unopened_descriptors_cannot_be_copied() -> Result<(), Failure> {
    const UNOPENED: usize = 100;
    for target in [UNOPENED, UNOPENED + 1] {
        expect(
            failed_with(sys_dup2(UNOPENED, target), Errno::InvalidArgument),
            "there is nothing to copy",
        )?;
    }
    Ok(())
}
