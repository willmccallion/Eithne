//! The disk, as a file and through the files on it. Everything outside `/dev` and
//! `/tmp` is on the disk.

use core::ffi::CStr;

use libsys::file::{
    Fd, read_directory, sys_close, sys_mkdir, sys_open, sys_read, sys_stat, sys_unlink, sys_write,
};
use libsys::process::{spawn, sys_waitpid};
use libsys::{Errno, FileType, OpenFlags, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};

pub const CASES: &[Case] = cases![
    the_disk_is_a_block_device,
    the_disk_holds_an_ext2_file_system,
    reads_of_the_disk_go_on_where_the_last_one_ended,
    programs_cannot_write_to_the_disk_itself,
    files_on_the_disk_keep_what_is_written,
    directories_can_be_made_on_the_disk,
    an_unlinked_file_on_the_disk_lasts_until_it_is_closed,
    processes_can_append_to_one_file_at_once,
    a_full_disk_has_space_again_after_an_unlink,
];

const DISK_PATH: &CStr = c"/dev/disk";
const BLOCK_SIZE: usize = 512;

/// Where the file system has the bytes that tell its type.
const MAGIC_OFFSET: usize = 1024 + 56;
const EXT2_MAGIC: [u8; 2] = 0xEF53_u16.to_le_bytes();
/// Enough to have them.
const START_BYTES: usize = 4 * BLOCK_SIZE;

const CREATE: OpenFlags =
    OpenFlags::from_bits(OpenFlags::READ_WRITE.bits() | OpenFlags::CREATE.bits());

/// Reads the start of the disk with a call for every `chunk_bytes`.
fn read_start(chunk_bytes: usize) -> Result<[u8; START_BYTES], Failure> {
    let mut start = [0; START_BYTES];
    let fd = sys_open(DISK_PATH, OpenFlags::READ_ONLY)?;
    for chunk in start.chunks_mut(chunk_bytes) {
        let length = sys_read(fd, chunk)?;
        expect(length == chunk.len(), "the disk fills the buffer")?;
    }
    sys_close(fd)?;
    Ok(start)
}

fn write_all(fd: Fd, contents: &[u8]) -> Result<(), Failure> {
    let length = sys_write(fd, contents)?;
    expect(length == contents.len(), "write takes every byte")
}

fn the_disk_is_a_block_device() -> Result<(), Failure> {
    let stat = sys_stat(DISK_PATH)?;
    expect(stat.file_type == FileType::BlockDevice, "it has that type")?;
    expect(
        stat.size > 0 && stat.size.is_multiple_of(BLOCK_SIZE as u64),
        "it consists of whole blocks",
    )
}

fn the_disk_holds_an_ext2_file_system() -> Result<(), Failure> {
    let start = read_start(START_BYTES)?;
    expect(
        start[MAGIC_OFFSET..].starts_with(&EXT2_MAGIC),
        "the disk tells its type",
    )
}

fn reads_of_the_disk_go_on_where_the_last_one_ended() -> Result<(), Failure> {
    let whole = read_start(START_BYTES)?;
    expect(read_start(BLOCK_SIZE)? == whole, "each block comes in turn")?;
    expect(
        read_start(100)? == whole,
        "a read can start and end within a block",
    )
}

fn programs_cannot_write_to_the_disk_itself() -> Result<(), Failure> {
    let fd = sys_open(DISK_PATH, OpenFlags::WRITE_ONLY)?;
    expect(
        failed_with(sys_write(fd, b"damage"), Errno::PermissionDenied),
        "the write is refused",
    )
}

fn files_on_the_disk_keep_what_is_written() -> Result<(), Failure> {
    let path = c"/home/written";
    let fd = sys_open(path, CREATE)?;
    write_all(fd, b"some bytes")?;
    sys_close(fd)?;
    expect(sys_stat(path)?.size == 10, "the size counts every byte")?;

    let mut contents = [0; 16];
    let fd = sys_open(path, OpenFlags::READ_ONLY)?;
    let length = sys_read(fd, &mut contents)?;
    expect(
        &contents[..length] == b"some bytes",
        "the file holds what was written",
    )
}

fn directories_can_be_made_on_the_disk() -> Result<(), Failure> {
    sys_mkdir(c"/home/directory")?;
    sys_mkdir(c"/home/directory/inner")?;
    let _ = sys_open(c"/home/directory/file", CREATE)?;
    let entries = read_directory(c"/home/directory")?;
    expect(
        entries
            .iter()
            .map(|entry| (entry.name(), entry.file_type))
            .eq([
                (&b"file"[..], FileType::Regular),
                (&b"inner"[..], FileType::Directory),
            ]),
        "both entries are listed",
    )
}

fn an_unlinked_file_on_the_disk_lasts_until_it_is_closed() -> Result<(), Failure> {
    let path = c"/home/unlinked";
    write_all(sys_open(path, CREATE)?, b"still here")?;
    let fd = sys_open(path, OpenFlags::READ_ONLY)?;
    sys_unlink(path)?;
    write_all(sys_open(path, CREATE)?, b"another file")?;

    let mut contents = [0; 16];
    let length = sys_read(fd, &mut contents)?;
    expect(
        &contents[..length] == b"still here",
        "the open file keeps its contents",
    )
}

/// Takes long enough for the timer to interrupt one process while it writes, so
/// that the next one has to wait for the disk.
fn processes_can_append_to_one_file_at_once() -> Result<(), Failure> {
    const RECORD_BYTES: usize = 100;
    const RECORDS: usize = 100;
    const WRITERS: [u8; 3] = *b"abc";
    let path = c"/home/log";
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE | OpenFlags::APPEND;
    for letter in WRITERS {
        let _ = spawn(|| {
            let Ok(fd) = sys_open(path, flags) else {
                return 1;
            };
            let is_written = |_| sys_write(fd, &[letter; RECORD_BYTES]) == Ok(RECORD_BYTES);
            u8::from(!(0..RECORDS).all(is_written))
        })?;
    }
    for _ in WRITERS {
        let (_, status) = sys_waitpid(None)?;
        expect(status == WaitStatus::Exited(0), "every record is written")?;
    }

    let fd = sys_open(path, OpenFlags::READ_ONLY)?;
    let mut counts = WRITERS.map(|_| 0);
    let mut record = [0; RECORD_BYTES];
    while sys_read(fd, &mut record)? > 0 {
        let writer = WRITERS
            .iter()
            .position(|&letter| record == [letter; RECORD_BYTES])
            .ok_or(Failure::Expectation("no record is mixed with another"))?;
        counts[writer] += 1;
    }
    expect(counts == [RECORDS; 3], "no record is lost")
}

fn a_full_disk_has_space_again_after_an_unlink() -> Result<(), Failure> {
    let path = c"/home/large";
    let contents = [7; 16 << 10];
    let fd = sys_open(path, CREATE)?;
    while sys_write(fd, &contents) == Ok(contents.len()) {}
    expect(
        failed_with(sys_write(fd, &contents), Errno::NoSpace),
        "the disk is full",
    )?;
    sys_close(fd)?;
    sys_unlink(path)?;
    write_all(sys_open(path, CREATE)?, &contents)
}
