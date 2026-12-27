//! The disk as a file. The boot tests give every machine one.

use core::ffi::CStr;

use libsys::file::{sys_close, sys_open, sys_read, sys_stat, sys_write};
use libsys::{Errno, FileType, OpenFlags};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};

pub const CASES: &[Case] = cases![
    the_disk_is_a_block_device,
    the_disk_keeps_what_is_written,
    reads_of_the_disk_go_on_where_the_last_one_ended,
    nothing_can_be_added_to_the_disk,
];

const DISK_PATH: &CStr = c"/dev/disk";
const BLOCK_SIZE: usize = 512;
/// Ends in the middle of the second block.
const PART_LENGTH: usize = BLOCK_SIZE + 100;

fn write_to_disk(contents: &[u8]) -> Result<(), Failure> {
    let fd = sys_open(DISK_PATH, OpenFlags::WRITE_ONLY)?;
    let length = sys_write(fd, contents)?;
    sys_close(fd)?;
    expect(length == contents.len(), "the disk takes every byte")
}

fn read_from_disk(target: &mut [u8]) -> Result<(), Failure> {
    let fd = sys_open(DISK_PATH, OpenFlags::READ_ONLY)?;
    let length = sys_read(fd, target)?;
    sys_close(fd)?;
    expect(length == target.len(), "the disk fills the buffer")
}

fn the_disk_is_a_block_device() -> Result<(), Failure> {
    let stat = sys_stat(DISK_PATH)?;
    expect(stat.file_type == FileType::BlockDevice, "it has that type")?;
    expect(
        stat.size > 0 && stat.size.is_multiple_of(BLOCK_SIZE as u64),
        "it consists of whole blocks",
    )
}

fn the_disk_keeps_what_is_written() -> Result<(), Failure> {
    write_to_disk(&[b'a'; 2 * BLOCK_SIZE])?;
    write_to_disk(&[b'b'; PART_LENGTH])?;
    let mut contents = [0; 2 * BLOCK_SIZE];
    read_from_disk(&mut contents)?;
    let (replaced, kept) = contents.split_at(PART_LENGTH);
    expect(
        replaced.iter().all(|&byte| byte == b'b'),
        "the second write replaces the first",
    )?;
    expect(
        kept.iter().all(|&byte| byte == b'a'),
        "the rest of the block stays as it was",
    )
}

fn reads_of_the_disk_go_on_where_the_last_one_ended() -> Result<(), Failure> {
    let mut contents = [b'1'; 2 * BLOCK_SIZE];
    contents[BLOCK_SIZE..].fill(b'2');
    write_to_disk(&contents)?;
    let fd = sys_open(DISK_PATH, OpenFlags::READ_ONLY)?;
    for expected in [b'1', b'2'] {
        let mut block = [0; BLOCK_SIZE];
        let _ = sys_read(fd, &mut block)?;
        expect(block == [expected; BLOCK_SIZE], "each block comes in turn")?;
    }
    Ok(())
}

fn nothing_can_be_added_to_the_disk() -> Result<(), Failure> {
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::APPEND;
    let fd = sys_open(DISK_PATH, flags)?;
    expect(
        failed_with(sys_write(fd, b"more"), Errno::NoSpace),
        "there is no space after the last block",
    )
}
