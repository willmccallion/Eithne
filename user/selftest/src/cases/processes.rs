//! Processes: fork, exec, wait and scheduling.

use core::hint::black_box;
use core::ptr;

use libsys::file::{sys_close, sys_pipe, sys_read, sys_stat};
use libsys::memory::{grow, shrink};
use libsys::process::{spawn, sys_exec, sys_waitpid};
use libsys::{Errno, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    exit_code_reaches_the_parent,
    any_child_can_be_waited_for,
    child_memory_is_separate,
    exec_passes_arguments,
    exec_of_a_missing_file_fails,
    ended_processes_give_their_memory_back,
    many_processes_wait_at_once,
    memory_is_free_once_wait_returns,
    waiting_without_children_fails,
    preemption_after_a_system_call_is_survived,
];

/// Enough work for the timer to interrupt it many times over.
const LONG_LOOP: u64 = 400_000_000;

/// Together these need far more memory than the boot tests' machine has.
const MANY_PROCESSES: usize = 500;

/// More processes than that machine could hold if each had a whole stack.
const WAITING_PROCESSES: usize = 200;

/// Less memory than any process needs.
const SMALL_GROWTH: usize = 8 * 4096;

fn exit_code_reaches_the_parent() -> Result<(), Failure> {
    let child = spawn(|| 42)?;
    expect(
        sys_waitpid(Some(child))? == (child, WaitStatus::Exited(42)),
        "wait reports the child and its exit code",
    )
}

fn any_child_can_be_waited_for() -> Result<(), Failure> {
    let child = spawn(|| 42)?;
    expect(
        sys_waitpid(None)? == (child, WaitStatus::Exited(42)),
        "wait finds the only child",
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
    let arguments = [
        c"/bin/write".as_ptr(),
        c"/tmp/exec".as_ptr(),
        c"four".as_ptr(),
        ptr::null(),
    ];
    let status = run_in_child(|| {
        let _ = sys_exec(c"/bin/write", arguments.as_ptr());
        1
    })?;
    expect(status == WaitStatus::Exited(0), "the program runs")
}

fn exec_passes_arguments() -> Result<(), Failure> {
    run_write_program()?;
    let stat = sys_stat(c"/tmp/exec")?;
    expect(stat.size == 4, "the program sees its arguments")
}

fn exec_of_a_missing_file_fails() -> Result<(), Failure> {
    expect(
        sys_exec(c"/bin/missing", ptr::null()) == Errno::NotFound,
        "exec reports that the file is missing",
    )
}

fn ended_processes_give_their_memory_back() -> Result<(), Failure> {
    for _ in 0..MANY_PROCESSES {
        run_write_program()?;
    }
    Ok(())
}

fn many_processes_wait_at_once() -> Result<(), Failure> {
    let pipe = sys_pipe()?;
    for _ in 0..WAITING_PROCESSES {
        let _ = spawn(|| {
            let _ = sys_close(pipe.writer);
            u8::from(sys_read(pipe.reader, &mut [0; 1]) != Ok(0))
        })?;
    }
    sys_close(pipe.writer)?;
    for _ in 0..WAITING_PROCESSES {
        let (_, status) = sys_waitpid(None)?;
        expect(status == WaitStatus::Exited(0), "each reads the end")?;
    }
    Ok(())
}

fn memory_is_free_once_wait_returns() -> Result<(), Failure> {
    let _ = run_in_child(|| {
        while grow(SMALL_GROWTH).is_ok() {}
        // The kernel needs a little memory of its own to end the process.
        // SAFETY: nothing uses the memory from the loop above.
        u8::from(unsafe { shrink(SMALL_GROWTH) }.is_err())
    })?;
    let status = run_in_child(|| 0)?;
    expect(status == WaitStatus::Exited(0), "another process can run")
}

fn waiting_without_children_fails() -> Result<(), Failure> {
    expect(
        failed_with(sys_waitpid(None), Errno::NoChildren),
        "wait reports that there is no child",
    )
}

fn preemption_after_a_system_call_is_survived() -> Result<(), Failure> {
    let _ = sys_stat(c"/")?;
    let sum = (0..LONG_LOOP).fold(0, |sum, step| sum + black_box(step));
    expect(
        sum == LONG_LOOP * (LONG_LOOP - 1) / 2,
        "registers keep their values",
    )
}
