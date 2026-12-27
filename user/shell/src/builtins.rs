//! Commands that the shell carries out itself.

use alloc::ffi::CString;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::str::FromStr;

use libsys::file::{STDOUT, read_directory, sys_chdir, working_directory, write_all};
use libsys::io::{CLR_BOLD, CLR_RESET, print, print_bytes, println, report};
use libsys::process::{EXIT_FAILURE, EXIT_SUCCESS, Pid, sys_exit};
use libsys::signal::sys_kill;
use libsys::{Errno, Signal};

use crate::run::PROGRAM_DIRECTORY;

/// How wide the names and arguments are in the list of commands.
const USAGE_WIDTH: usize = 18;

const CLEAR_SCREEN: &[u8] = b"\x1b[2J\x1b[H";

pub struct Builtin {
    pub name: &'static str,
    arguments: &'static str,
    description: &'static str,
    action: fn(&[CString]) -> Result<(), Failure<'_>>,
}

/// Why a builtin did not do what it was asked to.
enum Failure<'a> {
    WrongArguments,
    Refused { subject: &'a CStr, errno: Errno },
}

impl Builtin {
    /// Do the work, tell the user if it fails, and return the exit code.
    pub fn run(&self, arguments: &[CString]) -> u8 {
        match (self.action)(arguments) {
            Ok(()) => return EXIT_SUCCESS,
            Err(Failure::Refused { subject, errno }) => report(self.name, subject, errno),
            Err(Failure::WrongArguments) => {
                print("usage: ");
                print(self.name);
                print(" ");
                println(self.arguments);
            }
        }
        EXIT_FAILURE
    }
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "help",
        arguments: "",
        description: "show this message",
        action: print_help,
    },
    Builtin {
        name: "echo",
        arguments: "[text]",
        description: "print text",
        action: print_arguments,
    },
    Builtin {
        name: "cd",
        arguments: "[path]",
        description: "change directory",
        action: change_directory,
    },
    Builtin {
        name: "pwd",
        arguments: "",
        description: "print working directory",
        action: print_directory,
    },
    Builtin {
        name: "clear",
        arguments: "",
        description: "clear screen",
        action: clear_screen,
    },
    Builtin {
        name: "exit",
        arguments: "[code]",
        description: "exit shell",
        action: exit,
    },
    Builtin {
        name: "kill",
        arguments: "<pid> [sig]",
        description: "send signal to process",
        action: send_signal,
    },
];

pub fn find_builtin(name: &CStr) -> Option<&'static Builtin> {
    BUILTINS
        .iter()
        .find(|builtin| builtin.name.as_bytes() == name.to_bytes())
}

fn print_help(_arguments: &[CString]) -> Result<(), Failure<'_>> {
    println("builtins:");
    for builtin in BUILTINS {
        print("  ");
        print(CLR_BOLD);
        print(builtin.name);
        print(CLR_RESET);
        print(" ");
        print(builtin.arguments);
        let used = builtin.name.len() + 1 + builtin.arguments.len();
        for _ in used..USAGE_WIDTH {
            print(" ");
        }
        println(builtin.description);
    }
    let programs = read_directory(PROGRAM_DIRECTORY).map_err(|errno| Failure::Refused {
        subject: PROGRAM_DIRECTORY,
        errno,
    })?;
    println("\nprograms:");
    for program in programs {
        print("  ");
        print_bytes(program.name());
    }
    print("\n");
    Ok(())
}

fn print_arguments(arguments: &[CString]) -> Result<(), Failure<'_>> {
    let words: Vec<&[u8]> = arguments.iter().map(|word| word.to_bytes()).collect();
    write_output(&words.join(&b' '))?;
    write_output(b"\n")
}

fn change_directory(arguments: &[CString]) -> Result<(), Failure<'_>> {
    let path = match arguments {
        [] => c"/",
        [path] => path,
        _ => return Err(Failure::WrongArguments),
    };
    sys_chdir(path).map_err(|errno| Failure::Refused {
        subject: path,
        errno,
    })
}

fn print_directory(_arguments: &[CString]) -> Result<(), Failure<'_>> {
    let path = working_directory().map_err(|errno| Failure::Refused {
        subject: c".",
        errno,
    })?;
    write_output(path.to_bytes())?;
    write_output(b"\n")
}

fn clear_screen(_arguments: &[CString]) -> Result<(), Failure<'_>> {
    write_output(CLEAR_SCREEN)
}

fn write_output(text: &[u8]) -> Result<(), Failure<'static>> {
    write_all(STDOUT, text).map_err(|errno| Failure::Refused {
        subject: c"standard output",
        errno,
    })
}

fn exit(arguments: &[CString]) -> Result<(), Failure<'_>> {
    match arguments {
        [] => sys_exit(EXIT_SUCCESS),
        [code] => sys_exit(parse_number(code)?),
        _ => Err(Failure::WrongArguments),
    }
}

fn send_signal(arguments: &[CString]) -> Result<(), Failure<'_>> {
    let (target, signal) = match arguments {
        [target] => (target, Signal::Terminate),
        [target, signal] => {
            let signal = Signal::from_number(parse_number(signal)?);
            (target, signal.ok_or(Failure::WrongArguments)?)
        }
        _ => return Err(Failure::WrongArguments),
    };
    sys_kill(Pid(parse_number(target)?), signal).map_err(|errno| Failure::Refused {
        subject: target,
        errno,
    })
}

fn parse_number<T: FromStr>(text: &CStr) -> Result<T, Failure<'_>> {
    text.to_str()
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(Failure::WrongArguments)
}
