//! Files and directories.

use alloc::ffi::CString;
use alloc::format;
use core::ffi::CStr;

use libsys::file::{
    Fd, read_directory, sys_close, sys_mkdir, sys_open, sys_read, sys_stat, sys_unlink, sys_write,
};
use libsys::{Errno, FileType, OpenFlags};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};

pub const CASES: &[Case] = cases![
    written_bytes_are_read_back,
    absolute_paths_can_go_up,
    append_writes_at_the_end,
    truncate_empties_a_file,
    reading_past_a_new_end_finds_nothing,
    stat_reports_type_and_size,
    unlinked_files_are_gone,
    opening_a_missing_file_fails,
    readdir_lists_new_entries,
    large_directories_are_listed_whole,
    appended_writes_do_not_overwrite_each_other,
    an_unlinked_file_lasts_until_it_is_closed,
    unlinked_files_free_their_storage,
    a_file_can_outgrow_any_piece_of_memory,
    a_refused_open_keeps_no_storage,
    directories_cannot_be_opened_for_writing,
    write_only_files_cannot_be_read,
];

const REPLACE: OpenFlags = OpenFlags::from_bits(
    OpenFlags::WRITE_ONLY.bits() | OpenFlags::CREATE.bits() | OpenFlags::TRUNCATE.bits(),
);

fn write_file(path: &CStr, flags: OpenFlags, contents: &[u8]) -> Result<(), Failure> {
    let fd = sys_open(path, flags)?;
    let written = sys_write(fd, contents)?;
    expect(written == contents.len(), "write takes every byte")?;
    Ok(sys_close(fd)?)
}

fn expect_contents(path: &CStr, contents: &[u8]) -> Result<(), Failure> {
    let mut buffer = [0; 64];
    let fd = sys_open(path, OpenFlags::READ_ONLY)?;
    let length = sys_read(fd, &mut buffer)?;
    sys_close(fd)?;
    expect(
        &buffer[..length] == contents,
        "the file holds what was written",
    )
}

fn written_bytes_are_read_back() -> Result<(), Failure> {
    write_file(c"/tmp/written", REPLACE, b"some bytes")?;
    expect_contents(c"/tmp/written", b"some bytes")
}

fn absolute_paths_can_go_up() -> Result<(), Failure> {
    write_file(c"/tmp/up", REPLACE, b"found")?;
    expect_contents(c"/bin/.././tmp/up", b"found")
}

fn append_writes_at_the_end() -> Result<(), Failure> {
    write_file(c"/tmp/append", REPLACE, b"one")?;
    write_file(
        c"/tmp/append",
        OpenFlags::WRITE_ONLY | OpenFlags::APPEND,
        b"two",
    )?;
    expect_contents(c"/tmp/append", b"onetwo")
}

fn truncate_empties_a_file() -> Result<(), Failure> {
    write_file(c"/tmp/truncate", REPLACE, b"a long first version")?;
    write_file(c"/tmp/truncate", REPLACE, b"short")?;
    expect_contents(c"/tmp/truncate", b"short")
}

fn reading_past_a_new_end_finds_nothing() -> Result<(), Failure> {
    let flags = OpenFlags::READ_WRITE | OpenFlags::CREATE;
    let fd = sys_open(c"/tmp/shortened", flags)?;
    let _ = sys_write(fd, b"a long first version")?;
    write_file(c"/tmp/shortened", REPLACE, b"short")?;
    let length = sys_read(fd, &mut [0; 8])?;
    expect(length == 0, "read reports the end of the file")
}

fn stat_reports_type_and_size() -> Result<(), Failure> {
    write_file(c"/tmp/stat", REPLACE, b"12345")?;
    let stat = sys_stat(c"/tmp/stat")?;
    expect(stat.file_type == FileType::Regular, "it is a regular file")?;
    expect(stat.size == 5, "the size counts every byte")
}

fn unlinked_files_are_gone() -> Result<(), Failure> {
    write_file(c"/tmp/unlink", REPLACE, b"")?;
    sys_unlink(c"/tmp/unlink")?;
    expect(
        failed_with(sys_stat(c"/tmp/unlink"), Errno::NotFound),
        "stat no longer finds the file",
    )
}

fn opening_a_missing_file_fails() -> Result<(), Failure> {
    let returned = sys_open(c"/tmp/missing", OpenFlags::READ_ONLY);
    expect(
        failed_with(returned, Errno::NotFound),
        "open reports that the file is missing",
    )
}

fn readdir_lists_new_entries() -> Result<(), Failure> {
    sys_mkdir(c"/tmp/directory")?;
    write_file(c"/tmp/directory/file", REPLACE, b"")?;
    sys_mkdir(c"/tmp/directory/inner")?;

    let entries = read_directory(c"/tmp/directory")?;

    expect(entries.len() == 2, "both entries are listed")?;
    expect(
        entries[0].name() == b"file" && entries[0].file_type == FileType::Regular,
        "the file comes first",
    )?;
    expect(
        entries[1].name() == b"inner" && entries[1].file_type == FileType::Directory,
        "the directory comes second",
    )
}

/// The library asks again with more space if the entries do not fit.
fn large_directories_are_listed_whole() -> Result<(), Failure> {
    const COUNT: usize = 100;
    sys_mkdir(c"/tmp/large-directory")?;
    for number in 0..COUNT {
        let path = CString::new(format!("/tmp/large-directory/{number:03}"))
            .map_err(|_| Failure::Expectation("the path has no NUL character"))?;
        sys_mkdir(&path)?;
    }
    let entries = read_directory(c"/tmp/large-directory")?;
    expect(entries.len() == COUNT, "every entry is listed")?;
    expect(
        entries
            .iter()
            .zip(0..)
            .all(|(entry, number)| entry.name() == format!("{number:03}").as_bytes()),
        "no entry is listed twice",
    )
}

fn appended_writes_do_not_overwrite_each_other() -> Result<(), Failure> {
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE | OpenFlags::APPEND;
    let first = sys_open(c"/tmp/log", flags)?;
    let second = sys_open(c"/tmp/log", flags)?;
    for (fd, text) in [(first, b"one"), (second, b"two"), (first, b"six")] {
        let _ = sys_write(fd, text)?;
    }
    expect_contents(c"/tmp/log", b"onetwosix")
}

fn an_unlinked_file_lasts_until_it_is_closed() -> Result<(), Failure> {
    write_file(c"/tmp/unlinked", REPLACE, b"still here")?;
    let fd = sys_open(c"/tmp/unlinked", OpenFlags::READ_ONLY)?;
    sys_unlink(c"/tmp/unlinked")?;
    write_file(c"/tmp/unlinked", REPLACE, b"another file")?;

    let mut buffer = [0; 16];
    let length = sys_read(fd, &mut buffer)?;
    expect(
        &buffer[..length] == b"still here",
        "the open file keeps its contents",
    )
}

/// So many files of 64 KiB need more memory than the test machine has.
const STORAGE_ROUNDS: usize = 1000;

fn write_64_kib(fd: Fd) -> Result<(), Failure> {
    let page = [7; 4096];
    for _ in 0..16 {
        let written = sys_write(fd, &page)?;
        expect(written == page.len(), "write takes every byte")?;
    }
    Ok(())
}

fn unlinked_files_free_their_storage() -> Result<(), Failure> {
    for _ in 0..STORAGE_ROUNDS {
        let fd = sys_open(c"/tmp/large", REPLACE)?;
        write_64_kib(fd)?;
        sys_close(fd)?;
        sys_unlink(c"/tmp/large")?;
    }
    Ok(())
}

/// The kernel gets at most 4 MiB of memory in one piece.
fn a_file_can_outgrow_any_piece_of_memory() -> Result<(), Failure> {
    const ROUNDS: u64 = 80;
    let path = c"/tmp/huge";
    let fd = sys_open(path, REPLACE)?;
    for _ in 0..ROUNDS {
        write_64_kib(fd)?;
    }
    sys_close(fd)?;
    expect(
        sys_stat(path)?.size == ROUNDS * (64 << 10),
        "every byte is counted",
    )?;
    Ok(sys_unlink(path)?)
}

fn a_refused_open_keeps_no_storage() -> Result<(), Failure> {
    let mut last = sys_open(c"/tmp/filler", REPLACE)?;
    while let Ok(fd) = sys_open(c"/tmp/filler", OpenFlags::READ_ONLY) {
        last = fd;
    }
    for _ in 0..STORAGE_ROUNDS {
        sys_close(last)?;
        let fd = sys_open(c"/tmp/refused", REPLACE)?;
        write_64_kib(fd)?;
        expect(
            failed_with(
                sys_open(c"/tmp/refused", OpenFlags::READ_ONLY),
                Errno::NoMemory,
            ),
            "no descriptor is left",
        )?;
        sys_unlink(c"/tmp/refused")?;
    }
    Ok(())
}

fn directories_cannot_be_opened_for_writing() -> Result<(), Failure> {
    for flags in [OpenFlags::WRITE_ONLY, OpenFlags::READ_WRITE, REPLACE] {
        expect(
            failed_with(sys_open(c"/tmp", flags), Errno::IsADirectory),
            "open refuses the directory",
        )?;
    }
    let _ = sys_open(c"/tmp", OpenFlags::READ_ONLY)?;
    Ok(())
}

fn write_only_files_cannot_be_read() -> Result<(), Failure> {
    let fd = sys_open(c"/tmp/write-only", REPLACE)?;
    expect(
        failed_with(sys_read(fd, &mut [0; 1]), Errno::PermissionDenied),
        "read is refused",
    )
}
