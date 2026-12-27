//! The addresses that programs pass to system calls.

use core::ptr;

use libsys::syscall::{
    sys_close, sys_exec, sys_open, sys_pipe, sys_read, sys_sbrk, sys_write, syscall3,
};
use libsys::{Errno, OpenFlags, Syscall};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};

pub const CASES: &[Case] = cases![
    writing_from_a_bad_address_is_refused,
    reading_to_a_bad_address_is_refused,
    read_only_memory_stays_as_it_is,
    buffers_can_span_pages,
    write_stops_where_memory_ends,
    path_at_a_bad_address_is_refused,
    path_without_an_end_is_refused,
    exec_with_bad_arguments_is_refused,
    failed_pipe_leaves_no_descriptors,
];

const PAGE_SIZE: usize = 4096;

const BAD_ADDRESSES: &[usize] = &[
    0,
    UNMAPPED,
    // Memory that only the kernel may use.
    0x10_0000,
    0xFFFF_8000_0010_0000,
    // Not an address at all, since the top bits have to be equal.
    0x0001_0000_0000_0000,
    usize::MAX,
];

/// In the program's half, but far from anything it has mapped.
const UNMAPPED: usize = 0x7000_0000_0000;

fn open_scratch_file() -> Result<usize, Failure> {
    let flags = OpenFlags::READ_WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    succeeds("open", sys_open("/tmp/addresses", flags))
}

fn writing_from_a_bad_address_is_refused() -> Result<(), Failure> {
    let fd = open_scratch_file()?;
    for &address in BAD_ADDRESSES {
        // SAFETY: write does not change the program's memory.
        let returned = unsafe { syscall3(Syscall::Write, fd, address, 1) };
        expect(
            failed_with(returned, Errno::BadAddress),
            "write reports the address",
        )?;
    }
    Ok(())
}

fn reading_to_a_bad_address_is_refused() -> Result<(), Failure> {
    let fd = succeeds("open", sys_open("/bin/write", OpenFlags::READ_ONLY))?;
    for &address in BAD_ADDRESSES {
        // SAFETY: none of the addresses are the program's own.
        let returned = unsafe { syscall3(Syscall::Read, fd, address, 1) };
        expect(
            failed_with(returned, Errno::BadAddress),
            "read reports the address",
        )?;
    }
    Ok(())
}

fn read_only_memory_stays_as_it_is() -> Result<(), Failure> {
    static CONSTANT: [u8; 4] = *b"same";
    let fd = succeeds("open", sys_open("/bin/write", OpenFlags::READ_ONLY))?;
    let address = ptr::from_ref(&CONSTANT).addr();
    // SAFETY: the kernel must refuse to write to constants.
    let returned = unsafe { syscall3(Syscall::Read, fd, address, CONSTANT.len()) };
    expect(
        failed_with(returned, Errno::BadAddress),
        "read reports the address",
    )
}

fn buffers_can_span_pages() -> Result<(), Failure> {
    let mut contents = [0; 3 * PAGE_SIZE];
    for (index, byte) in contents.iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }
    let fd = open_scratch_file()?;
    let written = succeeds("write", sys_write(fd, &contents))?;
    expect(written == contents.len(), "write takes every byte")?;

    let mut copy = [0; 3 * PAGE_SIZE];
    let fd = succeeds("open", sys_open("/tmp/addresses", OpenFlags::READ_ONLY))?;
    let length = succeeds("read", sys_read(fd, &mut copy))?;
    expect(length == copy.len(), "read fills the buffer")?;
    expect(copy == contents, "the bytes arrive in order")
}

fn write_stops_where_memory_ends() -> Result<(), Failure> {
    let last_page = sys_sbrk(PAGE_SIZE as isize);
    expect(!last_page.is_null(), "the heap grows")?;
    let fd = open_scratch_file()?;
    let near_end = last_page.addr() + PAGE_SIZE - 3;
    // SAFETY: write does not change the program's memory.
    let returned = unsafe { syscall3(Syscall::Write, fd, near_end, 10) };
    let written = succeeds("write", returned)?;
    expect(written == 3, "write takes what there is")
}

fn path_at_a_bad_address_is_refused() -> Result<(), Failure> {
    for &address in BAD_ADDRESSES {
        // SAFETY: open does not change the program's memory.
        let returned = unsafe { syscall3(Syscall::Open, address, 0, 0) };
        expect(
            failed_with(returned, Errno::BadAddress),
            "open reports the address",
        )?;
    }
    Ok(())
}

fn path_without_an_end_is_refused() -> Result<(), Failure> {
    let path = [b'a'; 2 * PAGE_SIZE];
    // SAFETY: open does not change the program's memory.
    let returned = unsafe { syscall3(Syscall::Open, path.as_ptr().addr(), 0, 0) };
    expect(
        failed_with(returned, Errno::NameTooLong),
        "open reports that the path is too long",
    )
}

fn exec_with_bad_arguments_is_refused() -> Result<(), Failure> {
    let bad_text = ptr::without_provenance::<u8>(UNMAPPED);
    let argv = [bad_text, ptr::null()];
    expect(
        failed_with(sys_exec("/bin/write", argv.as_ptr()), Errno::BadAddress),
        "exec reports the address",
    )
}

fn failed_pipe_leaves_no_descriptors() -> Result<(), Failure> {
    let mut before = [0; 2];
    let _ = succeeds("pipe", sys_pipe(&mut before))?;
    for fd in before {
        let _ = succeeds("close", sys_close(fd as usize))?;
    }

    // SAFETY: the address is not the program's own.
    let returned = unsafe { syscall3(Syscall::Pipe, UNMAPPED, 0, 0) };
    expect(
        failed_with(returned, Errno::BadAddress),
        "pipe reports the address",
    )?;

    let mut after = [0; 2];
    let _ = succeeds("pipe", sys_pipe(&mut after))?;
    expect(after == before, "the same descriptors are free again")
}
