//! Files and directories.

use core::mem::MaybeUninit;

use libsys::syscall::{
    sys_close, sys_mkdir, sys_open, sys_read, sys_readdir, sys_stat, sys_unlink, sys_write,
};
use libsys::{Errno, FileType, OpenFlags};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};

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
    appended_writes_do_not_overwrite_each_other,
    an_unlinked_file_lasts_until_it_is_closed,
    unlinked_files_free_their_storage,
    a_refused_open_keeps_no_storage,
    directories_cannot_be_opened_for_writing,
    write_only_files_cannot_be_read,
];

const REPLACE: OpenFlags = OpenFlags::from_bits(
    OpenFlags::WRITE_ONLY.bits() | OpenFlags::CREATE.bits() | OpenFlags::TRUNCATE.bits(),
);

fn write_file(path: &str, flags: OpenFlags, contents: &[u8]) -> Result<(), Failure> {
    let fd = succeeds("open", sys_open(path, flags))?;
    let written = succeeds("write", sys_write(fd, contents))?;
    expect(written == contents.len(), "write takes every byte")?;
    let _ = succeeds("close", sys_close(fd))?;
    Ok(())
}

fn expect_contents(path: &str, contents: &[u8]) -> Result<(), Failure> {
    let mut buffer = [0; 64];
    let fd = succeeds("open", sys_open(path, OpenFlags::READ_ONLY))?;
    let length = succeeds("read", sys_read(fd, &mut buffer))?;
    let _ = succeeds("close", sys_close(fd))?;
    expect(
        &buffer[..length] == contents,
        "the file holds what was written",
    )
}

fn written_bytes_are_read_back() -> Result<(), Failure> {
    write_file("/tmp/written", REPLACE, b"some bytes")?;
    expect_contents("/tmp/written", b"some bytes")
}

fn absolute_paths_can_go_up() -> Result<(), Failure> {
    write_file("/tmp/up", REPLACE, b"found")?;
    expect_contents("/bin/.././tmp/up", b"found")
}

fn append_writes_at_the_end() -> Result<(), Failure> {
    write_file("/tmp/append", REPLACE, b"one")?;
    write_file(
        "/tmp/append",
        OpenFlags::WRITE_ONLY | OpenFlags::APPEND,
        b"two",
    )?;
    expect_contents("/tmp/append", b"onetwo")
}

fn truncate_empties_a_file() -> Result<(), Failure> {
    write_file("/tmp/truncate", REPLACE, b"a long first version")?;
    write_file("/tmp/truncate", REPLACE, b"short")?;
    expect_contents("/tmp/truncate", b"short")
}

fn reading_past_a_new_end_finds_nothing() -> Result<(), Failure> {
    let flags = OpenFlags::READ_WRITE | OpenFlags::CREATE;
    let fd = succeeds("open", sys_open("/tmp/shortened", flags))?;
    let _ = succeeds("write", sys_write(fd, b"a long first version"))?;
    write_file("/tmp/shortened", REPLACE, b"short")?;
    let length = succeeds("read", sys_read(fd, &mut [0; 8]))?;
    expect(length == 0, "read reports the end of the file")
}

fn stat_reports_type_and_size() -> Result<(), Failure> {
    write_file("/tmp/stat", REPLACE, b"12345")?;
    let stat = sys_stat("/tmp/stat").map_err(|errno| Failure::Call {
        name: "stat",
        errno,
    })?;
    expect(stat.file_type == FileType::Regular, "it is a regular file")?;
    expect(stat.size == 5, "the size counts every byte")
}

fn unlinked_files_are_gone() -> Result<(), Failure> {
    write_file("/tmp/unlink", REPLACE, b"")?;
    let _ = succeeds("unlink", sys_unlink("/tmp/unlink"))?;
    expect(
        sys_stat("/tmp/unlink") == Err(Errno::NotFound),
        "stat no longer finds the file",
    )
}

fn opening_a_missing_file_fails() -> Result<(), Failure> {
    let returned = sys_open("/tmp/missing", OpenFlags::READ_ONLY);
    expect(
        failed_with(returned, Errno::NotFound),
        "open reports that the file is missing",
    )
}

fn readdir_lists_new_entries() -> Result<(), Failure> {
    let _ = succeeds("mkdir", sys_mkdir("/tmp/directory"))?;
    write_file("/tmp/directory/file", REPLACE, b"")?;
    let _ = succeeds("mkdir", sys_mkdir("/tmp/directory/inner"))?;

    let mut buffer = [const { MaybeUninit::uninit() }; 4];
    let entries = sys_readdir("/tmp/directory", &mut buffer).map_err(|errno| Failure::Call {
        name: "readdir",
        errno,
    })?;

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

fn appended_writes_do_not_overwrite_each_other() -> Result<(), Failure> {
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE | OpenFlags::APPEND;
    let first = succeeds("open", sys_open("/tmp/log", flags))?;
    let second = succeeds("open", sys_open("/tmp/log", flags))?;
    for (fd, text) in [(first, b"one"), (second, b"two"), (first, b"six")] {
        let _ = succeeds("write", sys_write(fd, text))?;
    }
    expect_contents("/tmp/log", b"onetwosix")
}

fn an_unlinked_file_lasts_until_it_is_closed() -> Result<(), Failure> {
    write_file("/tmp/unlinked", REPLACE, b"still here")?;
    let fd = succeeds("open", sys_open("/tmp/unlinked", OpenFlags::READ_ONLY))?;
    let _ = succeeds("unlink", sys_unlink("/tmp/unlinked"))?;
    write_file("/tmp/unlinked", REPLACE, b"another file")?;

    let mut buffer = [0; 16];
    let length = succeeds("read", sys_read(fd, &mut buffer))?;
    expect(
        &buffer[..length] == b"still here",
        "the open file keeps its contents",
    )
}

/// So many files of 64 KiB need more memory than the test machine has.
const STORAGE_ROUNDS: usize = 1000;

fn write_64_kib(fd: usize) -> Result<(), Failure> {
    let page = [7; 4096];
    for _ in 0..16 {
        let written = succeeds("write", sys_write(fd, &page))?;
        expect(written == page.len(), "write takes every byte")?;
    }
    Ok(())
}

fn unlinked_files_free_their_storage() -> Result<(), Failure> {
    for _ in 0..STORAGE_ROUNDS {
        let fd = succeeds("open", sys_open("/tmp/large", REPLACE))?;
        write_64_kib(fd)?;
        let _ = succeeds("close", sys_close(fd))?;
        let _ = succeeds("unlink", sys_unlink("/tmp/large"))?;
    }
    Ok(())
}

fn a_refused_open_keeps_no_storage() -> Result<(), Failure> {
    let mut last = succeeds("open", sys_open("/tmp/filler", REPLACE))?;
    while let Ok(fd) = succeeds("open", sys_open("/tmp/filler", OpenFlags::READ_ONLY)) {
        last = fd;
    }
    for _ in 0..STORAGE_ROUNDS {
        let _ = succeeds("close", sys_close(last))?;
        let fd = succeeds("open", sys_open("/tmp/refused", REPLACE))?;
        write_64_kib(fd)?;
        expect(
            failed_with(
                sys_open("/tmp/refused", OpenFlags::READ_ONLY),
                Errno::NoMemory,
            ),
            "no descriptor is left",
        )?;
        let _ = succeeds("unlink", sys_unlink("/tmp/refused"))?;
    }
    Ok(())
}

fn directories_cannot_be_opened_for_writing() -> Result<(), Failure> {
    for flags in [OpenFlags::WRITE_ONLY, OpenFlags::READ_WRITE, REPLACE] {
        expect(
            failed_with(sys_open("/tmp", flags), Errno::IsADirectory),
            "open refuses the directory",
        )?;
    }
    let _ = succeeds("open", sys_open("/tmp", OpenFlags::READ_ONLY))?;
    Ok(())
}

fn write_only_files_cannot_be_read() -> Result<(), Failure> {
    let fd = succeeds("open", sys_open("/tmp/write-only", REPLACE))?;
    expect(
        failed_with(sys_read(fd, &mut [0; 1]), Errno::PermissionDenied),
        "read is refused",
    )
}
