//! Checks what is on the disk after a machine stops.

use boot_tests::{BootError, DiskState, Image, Machine, PrivateDisk, check_disk};

const ENTER: u8 = b'\r';

/// What the kernel prints about a disk that was in use when a machine stopped.
const NOT_UNMOUNTED: &str = "[disk] was not unmounted";

/// More than it takes to create a few small files, but far fewer than to fill the
/// disk.
const SOME_WRITES: u64 = 300;

#[test]
fn files_are_there_after_a_reboot() -> Result<(), BootError> {
    let disk = PrivateDisk::copy_of(Image::Shell, "reboot")?;
    let mut machine = Machine::boot_from(&disk)?;
    let _boot_messages = machine.read_to_prompt()?;
    assert_eq!(machine.run("mkdir /home/notes")?, "");
    assert_eq!(machine.run("echo one > /home/notes/first")?, "");
    machine.turn_off()?;
    let state = check_disk(disk.path()).map_err(BootError::Setup)?;
    assert_eq!(state, DiskState::Intact);

    let mut machine = Machine::boot_from(&disk)?;
    let boot_messages = machine.read_to_prompt()?;
    assert!(!boot_messages.contains(NOT_UNMOUNTED), "{boot_messages}");
    assert_eq!(machine.run("echo two >> /home/notes/first")?, "");
    assert_eq!(machine.run("cat /home/notes/first")?, "one\ntwo\n");
    Ok(())
}

#[test]
fn a_power_cut_during_a_write_leaves_the_other_files() -> Result<(), BootError> {
    let disk = PrivateDisk::copy_of(Image::Shell, "power-cut")?;
    let mut machine = Machine::boot_from(&disk)?;
    let _boot_messages = machine.read_to_prompt()?;
    assert_eq!(machine.run("echo kept > /home/note")?, "");
    machine.type_text("cat /dev/disk > /home/copy")?;
    machine.press(ENTER)?;
    machine.wait_for_disk_writes(SOME_WRITES)?;
    drop(machine);

    let mut machine = Machine::boot_from(&disk)?;
    let boot_messages = machine.read_to_prompt()?;
    assert!(boot_messages.contains(NOT_UNMOUNTED), "{boot_messages}");
    drop(machine);

    let _repaired_or_intact = check_disk(disk.path()).map_err(BootError::Setup)?;
    let mut machine = Machine::boot_from(&disk)?;
    let boot_messages = machine.read_to_prompt()?;
    assert!(!boot_messages.contains(NOT_UNMOUNTED), "{boot_messages}");
    assert_eq!(machine.run("cat /home/note")?, "kept\n");
    Ok(())
}

#[test]
fn a_blank_disk_is_explained() -> Result<(), BootError> {
    let disk = PrivateDisk::blank("blank")?;
    let mut machine = Machine::boot_from(&disk)?;
    let _boot_messages =
        machine.read_until("[boot] cannot use the files on the disk: NotExt2\n")?;
    machine.wait_until_halted()
}
