//! Types commands into the eithne shell.

use boot_tests::{BootError, Machine};

const TAB: u8 = b'\t';
const ENTER: u8 = b'\r';
const CTRL_C: u8 = 0x03;
const ESCAPE: u8 = 0x1B;
const BACKSPACE: u8 = 0x7F;

/// What a shell prints when it starts.
const WELCOME: &str = "eithne shell v0.2\n\n";

#[test]
fn ls_lists_the_root_directory() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("ls")?, "bin/\ndev/\netc/\nhome/\ntmp/\nvar/\n");
    Ok(())
}

#[test]
fn pipes_connect_commands() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("echo hello | cat | cat")?, "hello\n");
    Ok(())
}

#[test]
fn redirects_write_append_and_read_files() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("echo one > /tmp/file")?, "");
    assert_eq!(machine.run("echo two >> /tmp/file")?, "");
    assert_eq!(machine.run("cat < /tmp/file")?, "one\ntwo\n");
    Ok(())
}

#[test]
fn commands_use_the_working_directory() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("cd /tmp")?, "");
    assert_eq!(machine.run("mkdir inner")?, "");
    assert_eq!(machine.run("write inner/note some text")?, "");
    assert_eq!(machine.run("cat /tmp/inner/note")?, "some text");
    assert_eq!(machine.run("rm inner/note")?, "");
    assert_eq!(machine.run("ls inner")?, "");
    Ok(())
}

#[test]
fn error_messages_stay_out_of_redirected_output() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(
        machine.run("cat missing > /tmp/output")?,
        "cat: missing: NotFound\n"
    );
    assert_eq!(machine.run("cat /tmp/output")?, "");
    Ok(())
}

#[test]
fn usage_messages_stay_out_of_redirected_output() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    for (command, usage) in [
        ("mkdir", "usage: mkdir <path> ...\n"),
        ("rm", "usage: rm <path> ...\n"),
        ("stat", "usage: stat <path> ...\n"),
        ("write", "usage: write <path> <text> ...\n"),
        ("kill", "usage: kill <pid> [sig]\n"),
    ] {
        assert_eq!(machine.run(&format!("{command} > /tmp/output"))?, usage);
        assert_eq!(machine.run("cat /tmp/output")?, "");
    }
    Ok(())
}

#[test]
fn ctrl_c_gives_up_the_line() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("echo not this")?;
    machine.press(CTRL_C)?;
    let _given_up_line = machine.read_until("^C\n")?;
    let _prompt = machine.read_until("$ ")?;
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}

#[test]
fn ctrl_c_gives_up_the_line_within_an_escape_sequence() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("echo not this")?;
    machine.press(ESCAPE)?;
    machine.press(CTRL_C)?;
    let _given_up_line = machine.read_until("^C\n")?;
    let _prompt = machine.read_until("$ ")?;
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}

#[test]
fn the_keyboard_types_into_the_shell() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    for (keys, echo) in [
        ("e", "e"),
        ("c", "c"),
        ("h", "h"),
        ("o", "o"),
        ("spc", " "),
        ("shift-a", "A"),
        ("1", "1"),
        ("ret", "\n"),
    ] {
        machine.press_on_keyboard(keys)?;
        let _before_echo = machine.read_until(echo)?;
    }
    assert_eq!(machine.read_until("\n")?, "A1");
    Ok(())
}

#[test]
fn ctrl_c_on_the_keyboard_gives_up_the_line() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("echo not this")?;
    machine.press_on_keyboard("ctrl-c")?;
    let _given_up_line = machine.read_until("^C\n")?;
    let _prompt = machine.read_until("$ ")?;
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}

#[test]
fn backspace_removes_the_last_character() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("echo onee")?;
    machine.press(BACKSPACE)?;
    let _erased = machine.read_until("\x08 \x08")?;
    assert_eq!(machine.run(" two")?, "one two\n");
    Ok(())
}

#[test]
fn builtins_take_part_in_pipelines_and_redirections() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("pwd | cat > /tmp/directory")?, "");
    assert_eq!(machine.run("cat < /tmp/directory")?, "/\n");
    Ok(())
}

#[test]
fn long_lines_reach_the_program_whole() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    let text = "0123456789".repeat(40);
    assert_eq!(machine.run(&format!("echo {text}"))?, format!("{text}\n"));
    Ok(())
}

#[test]
fn mistakes_are_explained() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("nothing")?, "shell: nothing: NotFound\n");
    assert_eq!(machine.run("cat < missing")?, "shell: missing: NotFound\n");
    assert!(machine.run("ls |")?.ends_with(": a command is missing\n"));
    assert!(machine.run("ls >")?.ends_with(": a file name is missing\n"));
    assert_eq!(machine.run("kill me")?, "usage: kill <pid> [sig]\n");
    Ok(())
}

#[test]
fn a_new_shell_follows_one_that_exits() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("cd /tmp")?, "");
    assert_eq!(machine.run("exit")?, WELCOME);
    assert_eq!(machine.run("pwd")?, "/\n");
    Ok(())
}

#[test]
fn a_new_shell_follows_one_that_ends_before_its_commands() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("kill 2 9 | cat | cat")?, WELCOME);
    assert_eq!(machine.run("echo this | cat")?, "this\n");
    Ok(())
}

#[test]
fn a_missing_shell_is_explained() -> Result<(), BootError> {
    const EXPLANATION: &str = "init: /bin/shell: NotFound\ninit: press a key to try again\n";
    let mut machine = Machine::boot_to_prompt()?;
    assert_eq!(machine.run("rm /bin/shell")?, "");
    machine.type_text("exit")?;
    machine.press(ENTER)?;
    let _first_attempt = machine.read_until(EXPLANATION)?;
    machine.press(ENTER)?;
    let _second_attempt = machine.read_until(EXPLANATION)?;
    Ok(())
}

#[test]
fn poweroff_stops_the_machine() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    let outcome = machine.run("poweroff");
    assert!(
        matches!(outcome, Err(BootError::Stopped { .. })),
        "{outcome:?}"
    );
    Ok(())
}

#[test]
fn ctrl_c_is_not_lost_while_the_shell_is_busy() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("help")?;
    machine.press(ENTER)?;
    let _end_of_line = machine.read_until("\n")?;
    machine.press(CTRL_C)?;
    let _output = machine.read_until("^C\n")?;
    let _prompt = machine.read_until("$ ")?;
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}

/// The disk has so much to print that this would go on for minutes.
#[test]
fn ctrl_c_stops_a_program_that_reads_no_keys() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("cat /dev/disk")?;
    machine.press(ENTER)?;
    let _start_of_disk = machine.read_until("\0")?;
    machine.press(CTRL_C)?;
    let _rest = machine.read_until("^C\n")?;
    let _prompt = machine.read_until("$ ")?;
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}

/// The key arrives while the shell starts the commands, so some of them are not
/// even programs of their own yet.
#[test]
fn ctrl_c_stops_all_commands_of_a_pipeline() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    for _ in 0..20 {
        machine.type_text("cat /dev/disk | cat | cat > /tmp/copy")?;
        machine.press(ENTER)?;
        let _end_of_line = machine.read_until("\n")?;
        machine.press(CTRL_C)?;
        assert_eq!(machine.read_until("eithne:")?, "^C\n");
        let _prompt = machine.read_until("$ ")?;
    }
    Ok(())
}

#[test]
fn tab_lists_commands_in_order_if_several_are_possible() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("c")?;
    machine.press(TAB)?;
    assert_eq!(machine.read_until("\n")?, "");
    assert_eq!(machine.read_until("\n")?, "cat  cd  clear  ");
    let _prompt = machine.read_until("$ ")?;
    let _line = machine.read_until("c")?;
    assert_eq!(machine.run("at /tmp/none")?, "cat: /tmp/none: NotFound\n");
    Ok(())
}

#[test]
fn tab_completes_a_command_name() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.type_text("ec")?;
    machine.press(TAB)?;
    let _completion = machine.read_until("ho ")?;
    machine.type_text("done")?;
    machine.press(ENTER)?;
    let _end_of_line = machine.read_until("\n")?;
    let _output = machine.read_until("done\n")?;
    Ok(())
}
