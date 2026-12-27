//! Pipes and descriptor duplication.

use libsys::Errno;
use libsys::syscall::{sys_close, sys_dup2, sys_pipe, sys_read, sys_write};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};

pub const CASES: &[Case] = cases![
    reading_after_the_last_writer_closes_returns_zero,
    duplicated_descriptors_share_the_pipe,
    closed_descriptors_are_refused,
];

struct Pipe {
    read_fd: usize,
    write_fd: usize,
}

fn open_pipe() -> Result<Pipe, Failure> {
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
    )
}
