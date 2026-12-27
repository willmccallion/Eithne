//! Processes: fork, exec, wait and scheduling.

use core::hint::black_box;
use core::ptr;

use libsys::syscall::{sys_exec, sys_sbrk, sys_stat, sys_waitpid};
use libsys::{Errno, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    exit_code_reaches_the_parent,
    child_memory_is_separate,
    exec_passes_arguments,
    exec_of_a_missing_file_fails,
    ended_processes_give_their_memory_back,
    memory_is_free_once_wait_returns,
    waiting_without_children_fails,
    preemption_after_a_system_call_is_survived,
];

/// Enough work for the timer to interrupt it many times over.
const LONG_LOOP: u64 = 400_000_000;

/// Together these need far more memory than the boot tests' machine has.
const MANY_PROCESSES: usize = 50;

/// Less memory than any process needs.
const SMALL_GROWTH: isize = 8 * 4096;

fn exit_code_reaches_the_parent() -> Result<(), Failure> {
    expect(
        run_in_child(|| 42)? == WaitStatus::Exited(42),
        "wait reports the child's exit code",
    )
}

fn child_memory_is_separate() -> Result<(), Failure> {
    let mut value = 1;
    let _ = run_in_child(|| {
        value = black_box(2);
        value
    })?;
    expect(
        black_box(value) == 1,
        "the child's write stays in the child",
    )
}

/// Runs the program that writes "four" to `/tmp/exec`.
fn run_write_program() -> Result<(), Failure> {
    let argv = [
        c"/bin/write".as_ptr().cast(),
        c"/tmp/exec".as_ptr().cast(),
        c"four".as_ptr().cast(),
        ptr::null(),
    ];
    let status = run_in_child(|| {
        let _ = sys_exec("/bin/write", argv.as_ptr());
        1
    })?;
    expect(status == WaitStatus::Exited(0), "the program runs")
}

fn exec_passes_arguments() -> Result<(), Failure> {
    run_write_program()?;
    let size = sys_stat("/tmp/exec").map(|stat| stat.size);
    expect(size == Ok(4), "the program sees its arguments")
}

fn exec_of_a_missing_file_fails() -> Result<(), Failure> {
    expect(
        failed_with(sys_exec("/bin/missing", ptr::null()), Errno::NotFound),
        "exec reports that the file is missing",
    )
}

fn ended_processes_give_their_memory_back() -> Result<(), Failure> {
    for _ in 0..MANY_PROCESSES {
        run_write_program()?;
    }
    Ok(())
}

fn memory_is_free_once_wait_returns() -> Result<(), Failure> {
    let _ = run_in_child(|| {
        while !sys_sbrk(SMALL_GROWTH).is_null() {}
        // The kernel needs a little memory of its own to end the process.
        let _ = sys_sbrk(-SMALL_GROWTH);
        0
    })?;
    let status = run_in_child(|| 0)?;
    expect(status == WaitStatus::Exited(0), "another process can run")
}

fn waiting_without_children_fails() -> Result<(), Failure> {
    expect(
        failed_with(sys_waitpid(usize::MAX, &mut 0), Errno::NoChildren),
        "wait reports that there is no child",
    )
}

fn preemption_after_a_system_call_is_survived() -> Result<(), Failure> {
    let _ = sys_stat("/");
    let sum = (0..LONG_LOOP).fold(0, |sum, step| sum + black_box(step));
    expect(
        sum == LONG_LOOP * (LONG_LOOP - 1) / 2,
        "registers keep their values",
    )
}
