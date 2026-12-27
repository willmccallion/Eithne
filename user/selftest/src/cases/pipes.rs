//! Pipes and descriptor duplication.

use libsys::syscall::{sys_close, sys_dup2, sys_pipe, sys_read, sys_write};
use libsys::{Errno, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};
use crate::child::{run_in_child, spawn, wait_for};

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

pub struct Pipe {
    pub read_fd: usize,
    pub write_fd: usize,
}

pub fn open_pipe() -> Result<Pipe, Failure> {
    let mut fds = [0; 2];
    let _ = succeeds("pipe", sys_pipe(&mut fds))?;
    Ok(Pipe {
        read_fd: fds[0] as usize,
        write_fd: fds[1] as usize,
    })
}

fn close(fd: usize) -> Result<(), Failure> {
    succeeds("close", sys_close(fd)).map(|_| ())
}

fn child_output_reaches_the_parent() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    let pid = spawn(|| u8::from(sys_write(pipe.write_fd, b"hello") != 5))?;
    close(pipe.write_fd)?;

    let mut buffer = [0; 16];
    let length = succeeds("read", sys_read(pipe.read_fd, &mut buffer))?;
    expect(&buffer[..length] == b"hello", "the message arrives whole")?;
    expect(
        wait_for(pid)? == WaitStatus::Exited(0),
        "the child wrote every byte",
    )
}

fn more_than_one_buffer_passes_through() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    let pid = spawn(|| {
        let sent = [7; LARGE_TRANSFER];
        u8::from(sys_write(pipe.write_fd, &sent) != LARGE_TRANSFER as isize)
    })?;
    close(pipe.write_fd)?;

    let mut buffer = [0; 512];
    let mut received = 0;
    loop {
        let length = succeeds("read", sys_read(pipe.read_fd, &mut buffer))?;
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
        wait_for(pid)? == WaitStatus::Exited(0),
        "the child wrote every byte",
    )
}

fn reading_after_the_last_writer_closes_returns_zero() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    close(pipe.write_fd)?;
    let length = succeeds("read", sys_read(pipe.read_fd, &mut [0; 1]))?;
    expect(length == 0, "read reports the end")
}

fn duplicated_descriptors_share_the_pipe() -> Result<(), Failure> {
    const COPY: usize = 20;
    let pipe = open_pipe()?;
    let returned = succeeds("dup2", sys_dup2(pipe.write_fd, COPY))?;
    expect(returned == COPY, "dup2 returns the new descriptor")?;
    close(pipe.write_fd)?;

    let _ = succeeds("write", sys_write(COPY, b"x"))?;
    let mut buffer = [0; 1];
    let _ = succeeds("read", sys_read(pipe.read_fd, &mut buffer))?;
    expect(&buffer == b"x", "the byte arrives through the copy")
}

fn closed_descriptors_are_refused() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    close(pipe.write_fd)?;
    expect(
        failed_with(sys_write(pipe.write_fd, b"x"), Errno::InvalidArgument),
        "write rejects a closed descriptor",
    )?;
    expect(
        failed_with(sys_close(pipe.write_fd), Errno::InvalidArgument),
        "close rejects a closed descriptor",
    )
}

fn each_end_goes_one_way() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    let _ = succeeds("write", sys_write(pipe.write_fd, b"x"))?;
    expect(
        failed_with(
            sys_read(pipe.write_fd, &mut [0; 1]),
            Errno::PermissionDenied,
        ),
        "the writing end cannot be read",
    )?;
    expect(
        failed_with(sys_write(pipe.read_fd, b"x"), Errno::PermissionDenied),
        "the reading end cannot be written to",
    )
}

fn several_readers_can_wait_at_once() -> Result<(), Failure> {
    let pipe = open_pipe()?;
    let read_one = || u8::from(sys_read(pipe.read_fd, &mut [0; 1]) != 1);
    let readers = [spawn(read_one)?, spawn(read_one)?, spawn(read_one)?];
    // This child has its turn after the readers, so they are waiting by then.
    let _ = run_in_child(|| 0)?;
    for _ in readers {
        let _ = succeeds("write", sys_write(pipe.write_fd, b"x"))?;
    }
    for reader in readers {
        expect(
            wait_for(reader)? == WaitStatus::Exited(0),
            "every reader gets a byte",
        )?;
    }
    Ok(())
}
