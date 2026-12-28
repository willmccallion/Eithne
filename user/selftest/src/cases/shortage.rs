//! What happens to calls when the machine has no memory left.

use core::ffi::CStr;
use core::hint::black_box;
use core::mem::MaybeUninit;
use core::ptr;

use libsys::file::{
    OpenFile, sys_chdir, sys_close, sys_mkdir, sys_pipe, sys_read, sys_readdir, sys_stat,
    sys_write, write_all,
};
use libsys::memory::{grow, shrink};
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS, spawn, sys_exec, wait_for};
use libsys::{Errno, OpenFlags, Signal, WaitStatus};

use super::memory::unused_memory;
use super::processes::exec_write_program;
use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    calls_report_that_memory_ran_out,
    files_leave_memory_for_programs,
    a_refused_exec_leaves_the_program_running,
    a_refused_fork_leaves_no_files_open,
    the_largest_process_ends_for_one_in_need,
];

const PAGE: usize = 4096;

/// So long that the kernel's copy of the path takes a page of its own.
const LONG_PATH_LENGTH: usize = 3000;

/// Takes all memory that programs can get.
fn fill_memory() {
    while grow(PAGE).is_ok() {}
}

/// Gives back a page from `fill_memory`.
fn free_page() -> Result<(), Errno> {
    // SAFETY: nothing uses the memory from `fill_memory`.
    unsafe { shrink(PAGE) }
}

fn open_root(path: &CStr) -> Result<(), Errno> {
    OpenFile::open(path, OpenFlags::READ_ONLY).map(drop)
}

fn use_pipe(_path: &CStr) -> Result<(), Errno> {
    let pipe = sys_pipe()?;
    sys_close(pipe.reader)?;
    sys_close(pipe.writer)
}

type CallOnRoot = fn(&CStr) -> Result<(), Errno>;

/// Calls that the kernel needs at least a page for. Each one gets the path of
/// the root directory.
const HUNGRY_CALLS: [CallOnRoot; 5] = [
    |path| sys_stat(path).map(drop),
    sys_chdir,
    |path| sys_readdir(path, &mut [const { MaybeUninit::uninit() }; 8]).map(drop),
    open_root,
    use_pipe,
];

/// Gives back a page at a time until each call works.
fn calls_report_that_memory_ran_out() -> Result<(), Failure> {
    let mut path = [b'/'; LONG_PATH_LENGTH + 1];
    path[LONG_PATH_LENGTH] = 0;
    let path = CStr::from_bytes_until_nul(&path).map_err(|_| Errno::InvalidArgument)?;
    // The program has all the memory that it needs itself after this.
    for call in HUNGRY_CALLS {
        call(path)?;
    }

    for call in HUNGRY_CALLS {
        fill_memory();
        expect(
            failed_with(call(path), Errno::NoMemory),
            "the call says what is missing",
        )?;
        while failed_with(call(path), Errno::NoMemory) {
            free_page()?;
        }
        call(path)?;
    }
    Ok(())
}

/// Fills the machine with a file, which a program can still delete then.
fn files_leave_memory_for_programs() -> Result<(), Failure> {
    let path = c"/tmp/full";
    let file = OpenFile::open(path, OpenFlags::WRITE_ONLY | OpenFlags::CREATE)?;
    let block = unused_memory();
    let outcome = loop {
        if let Err(errno) = write_all(file.fd(), block) {
            break errno;
        }
    };
    expect(outcome == Errno::NoSpace, "the file system is full")?;
    expect(
        failed_with(sys_mkdir(c"/tmp/one-more"), Errno::NoSpace),
        "there is no space for a name either",
    )?;
    drop(file);

    let status = run_in_child(|| {
        let arguments = [c"/bin/rm".as_ptr(), path.as_ptr(), ptr::null()];
        let _ = sys_exec(c"/bin/rm", arguments.as_ptr());
        EXIT_FAILURE
    })?;
    expect(status == WaitStatus::Exited(0), "a program can delete it")?;
    sys_mkdir(c"/tmp/one-more")?;
    Ok(())
}

fn a_refused_exec_leaves_the_program_running() -> Result<(), Failure> {
    let status = run_in_child(|| {
        fill_memory();
        while exec_write_program() == Errno::NoMemory && free_page().is_ok() {}
        EXIT_FAILURE
    })?;
    expect(status == WaitStatus::Exited(0), "exec works in the end")
}

/// Frees one page at a time until the fork works, so that it also fails when the
/// child already has the files. The last read returns once nobody has the pipe's
/// writer any more.
fn a_refused_fork_leaves_no_files_open() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    let _ = run_in_child(|| {
        fill_memory();
        while failed_with(spawn(|| EXIT_SUCCESS), Errno::NoMemory) && free_page().is_ok() {}
        EXIT_SUCCESS
    })?;
    sys_close(pipe.writer)?;
    expect(
        sys_read(pipe.reader, &mut [0; 1])? == 0,
        "the pipe has reached its end",
    )
}

fn the_largest_process_ends_for_one_in_need() -> Result<(), Failure> {
    let ready = sys_pipe()?;
    let silent = sys_pipe()?;
    let largest = spawn(|| {
        fill_memory();
        let _ = sys_write(ready.writer, b"!");
        let _ = sys_read(silent.reader, &mut [0; 1]);
        EXIT_FAILURE
    })?;
    sys_close(ready.writer)?;
    let _ = sys_read(ready.reader, &mut [0; 1])?;
    black_box(unused_memory()).fill(1);
    expect(
        wait_for(largest)? == WaitStatus::Signaled(Signal::Kill),
        "the largest process ends",
    )
}
