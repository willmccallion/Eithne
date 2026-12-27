//! Running the commands of a line.

use alloc::ffi::CString;
use alloc::vec::Vec;
use core::ffi::CStr;

use libsys::file::{Fd, OpenFile, Pipe, STDIN, STDOUT, sys_close, sys_dup2, sys_pipe};
use libsys::io::{print, print_bytes, println, report};
use libsys::process::{Pid, exec, spawn, wait_for};
use libsys::{Errno, OpenFlags, Signal, WaitStatus};

use crate::builtins::find_builtin;
use crate::syntax::{Command, Output, OutputMode};

/// Where programs are that are called by their name alone.
pub const PROGRAM_DIRECTORY: &CStr = c"/bin";

/// The exit code of a child process that could not run its command.
const EXIT_NOT_STARTED: u8 = 127;

struct Child<'a> {
    name: &'a CStr,
    pid: Pid,
}

/// Why a command could not run, and what that is about.
struct StartError<'a> {
    subject: &'a CStr,
    errno: Errno,
}

/// Run commands that are connected by pipes, and wait until all have ended.
pub fn run(commands: &[Command]) {
    if let [command] = commands
        && command.input.is_none()
        && command.output.is_none()
        && let Some(builtin) = find_builtin(&command.name)
    {
        // Only here can it change the shell itself, such as its directory.
        let _exit_code = builtin.run(&command.arguments);
        return;
    }
    let mut children = Vec::new();
    if let Err(StartError { subject, errno }) = start_all(commands, &mut children) {
        report("shell", subject, errno);
    }
    for Child { name, pid } in children {
        match wait_for(pid) {
            Ok(status) => report_signal(name, status),
            Err(errno) => report("shell", name, errno),
        }
    }
}

/// Start each command in a child process, and add it to `children`.
fn start_all<'a>(
    commands: &'a [Command],
    children: &mut Vec<Child<'a>>,
) -> Result<(), StartError<'a>> {
    let mut input = None;
    for (position, command) in commands.iter().enumerate() {
        let name = &command.name;
        let fail = |errno| StartError {
            subject: name,
            errno,
        };
        let is_last = position + 1 == commands.len();
        let pipe = if is_last {
            None
        } else {
            Some(open_pipe().map_err(fail)?)
        };
        let (next_input, output) = pipe.unzip();
        let unused = next_input.as_ref().map(OpenFile::fd);
        // The shell drops the closure, and with it its copies of both files.
        let pid = spawn(move || {
            if let Some(fd) = unused {
                let _ = sys_close(fd);
            }
            run_in_child(command, input, output)
        })
        .map_err(fail)?;
        children.push(Child { name, pid });
        input = next_input;
    }
    Ok(())
}

/// Create a pipe, and return its reader and its writer.
fn open_pipe() -> Result<(OpenFile, OpenFile), Errno> {
    let Pipe { reader, writer } = sys_pipe()?;
    Ok((OpenFile::from_fd(reader), OpenFile::from_fd(writer)))
}

/// Run a command in a process of its own, and return the exit code if that is
/// up to the shell.
fn run_in_child(command: &Command, input: Option<OpenFile>, output: Option<OpenFile>) -> u8 {
    match become_command(command, input, output) {
        Ok(exit_code) => exit_code,
        Err(StartError { subject, errno }) => {
            report("shell", subject, errno);
            EXIT_NOT_STARTED
        }
    }
}

/// Turn this process into the command, or do its work here if it is a builtin
/// and return the exit code.
fn become_command(
    command: &Command,
    input: Option<OpenFile>,
    output: Option<OpenFile>,
) -> Result<u8, StartError<'_>> {
    let name = &command.name;
    let fail = |errno| StartError {
        subject: name,
        errno,
    };
    for (file, stream) in [(input, STDIN), (output, STDOUT)] {
        if let Some(file) = file {
            replace_stream(stream, &file).map_err(fail)?;
        }
    }
    redirect_to_files(command)?;
    if let Some(builtin) = find_builtin(name) {
        return Ok(builtin.run(&command.arguments));
    }
    let path = program_path(name).map_err(fail)?;
    Err(fail(exec(&path, name, &command.arguments)))
}

fn redirect_to_files(command: &Command) -> Result<(), StartError<'_>> {
    if let Some(path) = &command.input {
        open_as(STDIN, path, OpenFlags::READ_ONLY)?;
    }
    if let Some(Output { path, mode }) = &command.output {
        let flags = match mode {
            OutputMode::Replace => OpenFlags::TRUNCATE,
            OutputMode::Append => OpenFlags::APPEND,
        };
        open_as(
            STDOUT,
            path,
            flags | OpenFlags::WRITE_ONLY | OpenFlags::CREATE,
        )?;
    }
    Ok(())
}

/// Open a file as one of the standard streams.
fn open_as(stream: Fd, path: &CStr, flags: OpenFlags) -> Result<(), StartError<'_>> {
    OpenFile::open(path, flags)
        .and_then(|file| replace_stream(stream, &file))
        .map_err(|errno| StartError {
            subject: path,
            errno,
        })
}

fn replace_stream(stream: Fd, file: &OpenFile) -> Result<(), Errno> {
    sys_dup2(file.fd(), stream).map(drop)
}

/// Where the program is that is called `name`.
fn program_path(name: &CStr) -> Result<CString, Errno> {
    if name.to_bytes().contains(&b'/') {
        return Ok(name.into());
    }
    let path = [PROGRAM_DIRECTORY.to_bytes(), name.to_bytes()].join(&b'/');
    CString::new(path).map_err(|_| Errno::InvalidArgument)
}

/// Tell the user if a signal ended a command, unless it only had no reader.
fn report_signal(name: &CStr, status: WaitStatus) {
    match status {
        WaitStatus::Exited(_) | WaitStatus::Signaled(Signal::BrokenPipe) => {}
        WaitStatus::Signaled(Signal::Interrupt) => println("^C"),
        WaitStatus::Signaled(signal) => {
            print_bytes(name.to_bytes());
            print(": ended by ");
            println(signal.name());
        }
    }
}
