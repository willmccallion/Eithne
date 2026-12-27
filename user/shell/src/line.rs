//! Reading and editing a line.

use alloc::string::String;
use alloc::vec::Vec;

use libsys::Errno;
use libsys::file::{STDIN, read_directory, sys_read, working_directory};
use libsys::io::{CLR_BLUE, CLR_CYAN, CLR_GREEN, CLR_RESET, print, print_bytes};

use crate::builtins::BUILTINS;
use crate::run::PROGRAM_DIRECTORY;

const BACKSPACE: u8 = 0x08;
const DELETE: u8 = 0x7F;
const ESCAPE: u8 = 0x1B;

/// Moves back, prints a space over the character, and moves back again.
const ERASE_CHARACTER: &str = "\x08 \x08";

enum Key {
    Character(char),
    Enter,
    Backspace,
    Tab,
}

/// Let the user type a line. `None` once there is no more input.
pub fn read_line() -> Result<Option<String>, Errno> {
    loop {
        print_prompt()?;
        match edit_line() {
            Err(Errno::Interrupted) => print("^C\n"),
            other => return other,
        }
    }
}

fn print_prompt() -> Result<(), Errno> {
    print(CLR_CYAN);
    print("eithne");
    print(CLR_RESET);
    print(":");
    print(CLR_BLUE);
    print_bytes(working_directory()?.to_bytes());
    print(CLR_GREEN);
    print("$ ");
    print(CLR_RESET);
    Ok(())
}

fn edit_line() -> Result<Option<String>, Errno> {
    let mut line = String::new();
    while let Some(key) = read_key()? {
        match key {
            Key::Character(character) => {
                line.push(character);
                print(character.encode_utf8(&mut [0; 4]));
            }
            Key::Enter => {
                print("\n");
                return Ok(Some(line));
            }
            Key::Backspace => {
                if line.pop().is_some() {
                    print(ERASE_CHARACTER);
                }
            }
            Key::Tab => complete(&mut line)?,
        }
    }
    Ok(None)
}

/// Read the next key that has a meaning. `None` once there is no more input.
fn read_key() -> Result<Option<Key>, Errno> {
    while let Some(byte) = read_byte()? {
        match byte {
            b'\r' | b'\n' => return Ok(Some(Key::Enter)),
            BACKSPACE | DELETE => return Ok(Some(Key::Backspace)),
            b'\t' => return Ok(Some(Key::Tab)),
            b' '..=b'~' => return Ok(Some(Key::Character(byte.into()))),
            ESCAPE => skip_escape_sequence()?,
            _ => {}
        }
    }
    Ok(None)
}

/// Skip what terminals send for keys such as the arrows.
fn skip_escape_sequence() -> Result<(), Errno> {
    if read_byte()? == Some(b'[') {
        while !matches!(read_byte()?, None | Some(b'@'..=b'~')) {}
    }
    Ok(())
}

fn read_byte() -> Result<Option<u8>, Errno> {
    let mut byte = [0];
    let length = sys_read(STDIN, &mut byte)?;
    Ok((length > 0).then_some(byte[0]))
}

/// Complete the name of a command, or list the ones that are possible.
fn complete(line: &mut String) -> Result<(), Errno> {
    if line.contains(' ') {
        return Ok(());
    }
    let mut names = command_names()?;
    names.retain(|name| name.starts_with(line.as_str()));
    match names.as_slice() {
        [] => {}
        [name] => {
            print(&name[line.len()..]);
            print(" ");
            line.clone_from(name);
            line.push(' ');
        }
        several => {
            print("\n");
            for name in several {
                print(name);
                print("  ");
            }
            print("\n");
            print_prompt()?;
            print(line);
        }
    }
    Ok(())
}

/// The names of all builtins and programs in alphabetical order.
fn command_names() -> Result<Vec<String>, Errno> {
    let programs = read_directory(PROGRAM_DIRECTORY)?;
    let program_names = programs
        .iter()
        .filter_map(|program| str::from_utf8(program.name()).ok());
    let builtin_names = BUILTINS.iter().map(|builtin| builtin.name);

    let mut names: Vec<String> = Vec::new();
    for name in program_names.chain(builtin_names) {
        // The sort functions would add 6 KB to the shell.
        let position = names.partition_point(|other| other.as_str() < name);
        names.insert(position, name.into());
    }
    Ok(names)
}
