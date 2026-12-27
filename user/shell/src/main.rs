//! eithne user-space shell.

#![no_std]
#![no_main]

mod builtins;
mod dispatch;
mod exec;
mod line;
mod pipeline;
mod redirect;

use dispatch::{dispatch_command, print_prompt};
use libsys::io::{CLR_CYAN, CLR_RESET, LINE_MAX, print};
use libsys::syscall::{call_handler, sys_sigaction};
use libsys::{Signal, SignalAction};
use line::read_line;

/// Handles Ctrl+C. It interrupts the read that `read_line` waits in, which is
/// all that has to happen. Programs start with the default action again.
const extern "C" fn give_up_line(_signal: i32) {}

#[unsafe(no_mangle)]
extern "C" fn main(_argc: usize, _argv: *const *const u8) -> ! {
    let _ = sys_sigaction(Signal::Interrupt, &call_handler(give_up_line));
    let _ = sys_sigaction(Signal::BrokenPipe, &SignalAction::IGNORE);

    print(CLR_CYAN);
    print("eithne");
    print(CLR_RESET);
    print(" shell v0.2\n\n");

    let mut cwd = [0u8; 256];
    cwd[0] = b'/';
    let mut cwd_len: usize = 1;

    let mut line = [0u8; LINE_MAX];
    loop {
        print_prompt(&cwd[..cwd_len]);
        let len = read_line(&mut line, &cwd[..cwd_len]);
        if len == 0 {
            continue;
        }
        let input = &line[..len];
        dispatch_command(input, &mut cwd, &mut cwd_len);
    }
}
