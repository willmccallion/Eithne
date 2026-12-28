//! What happens to calls when the machine has no memory left.

use core::ffi::CStr;
use core::hint::black_box;
use core::mem::MaybeUninit;

use libsys::file::{
    Fd, OpenFile, sys_chdir, sys_close, sys_dup2, sys_pipe, sys_read, sys_readdir, sys_stat,
    sys_unlink, sys_write,
};
use libsys::memory::{grow, shrink};
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS, spawn, wait_for};
use libsys::{Errno, OpenFlags, Signal, WaitStatus};

use super::memory::unused_memory;
use super::processes::exec_write_program;
use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    calls_report_that_memory_ran_out,
    a_refused_exec_leaves_the_program_running,
    a_refused_fork_leaves_no_files_open,
    the_largest_process_ends_for_one_in_need,
];

const PAGE: usize = 4096;

const DIRECTORY: &[u8] = b"/tmp/";
/// How many digits at the end of a name tell files apart.
const DIGITS: usize = 6;

/// The kernel keeps memory for each of these sizes apart.
const NAME_LENGTHS: [usize; 6] = [8, 16, 32, 64, 128, LONGEST_NAME];
const LONGEST_NAME: usize = 250;
const PATH_SIZE: usize = DIRECTORY.len() + LONGEST_NAME + 1;

/// Takes all memory that programs can get.
fn fill_memory() {
    while grow(PAGE).is_ok() {}
}

/// Gives back a page from `fill_memory`.
fn free_page() -> Result<(), Errno> {
    // SAFETY: nothing uses the memory from `fill_memory`.
    unsafe { shrink(PAGE) }
}

/// The path of a file whose name has this length.
fn numbered_path(
    path: &mut [u8; PATH_SIZE],
    name_length: usize,
    number: usize,
) -> Result<&CStr, Errno> {
    let end = DIRECTORY.len() + name_length;
    path.fill(b'0');
    path[..DIRECTORY.len()].copy_from_slice(DIRECTORY);
    path[end] = 0;
    let mut rest = number;
    for digit in path[end - DIGITS..end].iter_mut().rev() {
        *digit = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
    CStr::from_bytes_until_nul(path).map_err(|_| Errno::InvalidArgument)
}

/// Creates files until there is no memory for another one. Returns how many
/// there may be.
fn create_files(name_length: usize) -> Result<usize, Errno> {
    let mut path = [0; PATH_SIZE];
    let mut count = 0;
    loop {
        let path = numbered_path(&mut path, name_length, count)?;
        count += 1;
        match OpenFile::open(path, OpenFlags::WRITE_ONLY | OpenFlags::CREATE) {
            Ok(_) => {}
            // The file itself can exist even so.
            Err(Errno::NoMemory) => return Ok(count),
            Err(errno) => return Err(errno),
        }
    }
}

fn remove_files(name_length: usize, count: usize) -> Result<(), Errno> {
    let mut path = [0; PATH_SIZE];
    for number in 0..count {
        match sys_unlink(numbered_path(&mut path, name_length, number)?) {
            Ok(()) | Err(Errno::NotFound) => {}
            Err(errno) => return Err(errno),
        }
    }
    Ok(())
}

/// Makes each call that the kernel needs memory for, up to the first error.
fn use_kernel_memory() -> Result<(), Errno> {
    let far = Fd(100);
    let _ = sys_stat(c"/tmp/../tmp/.")?;
    sys_chdir(c"/tmp")?;
    sys_chdir(c"/")?;
    let _ = sys_readdir(c"/bin", &mut [const { MaybeUninit::uninit() }; 8])?;
    let _ = sys_dup2(Fd(1), far)?;
    sys_close(far)?;
    let _ = OpenFile::open(c"/tmp", OpenFlags::READ_ONLY)?;
    let pipe = sys_pipe()?;
    sys_close(pipe.reader)?;
    sys_close(pipe.writer)
}

/// Gives back a page at a time until every call works, so that each of them
/// fails first.
fn calls_report_that_memory_ran_out() -> Result<(), Failure> {
    // The program has all the memory that it needs itself after this.
    use_kernel_memory()?;
    remove_files(LONGEST_NAME, 1)?;

    fill_memory();
    let mut counts = [0; NAME_LENGTHS.len()];
    for (count, name_length) in counts.iter_mut().zip(NAME_LENGTHS) {
        *count = create_files(name_length)?;
    }
    let mut failure_count = 0;
    while let Err(errno) = use_kernel_memory() {
        expect(errno == Errno::NoMemory, "the calls say what is missing")?;
        failure_count += 1;
        free_page()?;
    }
    for (count, name_length) in counts.into_iter().zip(NAME_LENGTHS) {
        remove_files(name_length, count)?;
    }
    expect(failure_count > 0, "there was no memory left")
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
