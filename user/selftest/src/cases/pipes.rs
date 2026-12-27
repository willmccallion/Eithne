//! Pipes and descriptor duplication.

use libsys::file::{Fd, sys_close, sys_dup2, sys_pipe, sys_read, sys_write};
use libsys::process::{spawn, wait_for};
use libsys::{Errno, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    child_output_reaches_the_parent,
    more_than_one_buffer_passes_through,
    reading_after_the_last_writer_closes_returns_zero,
    duplicated_descriptors_share_the_pipe,
    closed_descriptors_are_refused,
    each_end_goes_one_way,
    several_readers_can_wait_at_once,
];

/// More than a pipe holds, so the writer has to wait for the reader.
const LARGE_TRANSFER: usize = 10_000;

fn child_output_reaches_the_parent() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let child = spawn(|| u8::from(sys_write(pipe.writer, b"hello") != Ok(5)))?;
    sys_close(pipe.writer)?;

    let mut buffer = [0; 16];
    let length = sys_read(pipe.reader, &mut buffer)?;
    expect(&buffer[..length] == b"hello", "the message arrives whole")?;
    expect(
        wait_for(child)? == WaitStatus::Exited(0),
        "the child wrote every byte",
    )
}

fn more_than_one_buffer_passes_through() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let child = spawn(|| {
        let sent = [7; LARGE_TRANSFER];
        u8::from(sys_write(pipe.writer, &sent) != Ok(LARGE_TRANSFER))
    })?;
    sys_close(pipe.writer)?;

    let mut buffer = [0; 512];
    let mut received = 0;
    loop {
        let length = sys_read(pipe.reader, &mut buffer)?;
        if length == 0 {
            break;
        }
        expect(
            buffer[..length].iter().all(|&byte| byte == 7),
            "no byte is damaged",
        )?;
        received += length;
    }
    expect(received == LARGE_TRANSFER, "no byte is lost")?;
    expect(
        wait_for(child)? == WaitStatus::Exited(0),
        "the child wrote every byte",
    )
}

fn reading_after_the_last_writer_closes_returns_zero() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    sys_close(pipe.writer)?;
    let length = sys_read(pipe.reader, &mut [0; 1])?;
    expect(length == 0, "read reports the end")
}

fn duplicated_descriptors_share_the_pipe() -> Result<(), Failure> {
    const COPY: Fd = Fd(20);
    let pipe = sys_pipe()?;
    expect(
        sys_dup2(pipe.writer, COPY)? == COPY,
        "dup2 returns the new descriptor",
    )?;
    sys_close(pipe.writer)?;

    let _ = sys_write(COPY, b"x")?;
    let mut buffer = [0; 1];
    let _ = sys_read(pipe.reader, &mut buffer)?;
    expect(&buffer == b"x", "the byte arrives through the copy")
}

fn closed_descriptors_are_refused() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    sys_close(pipe.writer)?;
    expect(
        failed_with(sys_write(pipe.writer, b"x"), Errno::InvalidArgument),
        "write rejects a closed descriptor",
    )?;
    expect(
        failed_with(sys_close(pipe.writer), Errno::InvalidArgument),
        "close rejects a closed descriptor",
    )
}

fn each_end_goes_one_way() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let _ = sys_write(pipe.writer, b"x")?;
    expect(
        failed_with(sys_read(pipe.writer, &mut [0; 1]), Errno::PermissionDenied),
        "the writing end cannot be read",
    )?;
    expect(
        failed_with(sys_write(pipe.reader, b"x"), Errno::PermissionDenied),
        "the reading end cannot be written to",
    )
}

fn several_readers_can_wait_at_once() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let read_one = || u8::from(sys_read(pipe.reader, &mut [0; 1]) != Ok(1));
    let readers = [spawn(read_one)?, spawn(read_one)?, spawn(read_one)?];
    // This child has its turn after the readers, so they are waiting by then.
    let _ = run_in_child(|| 0)?;
    for _ in readers {
        let _ = sys_write(pipe.writer, b"x")?;
    }
    for reader in readers {
        expect(
            wait_for(reader)? == WaitStatus::Exited(0),
            "every reader gets a byte",
        )?;
    }
    Ok(())
}
