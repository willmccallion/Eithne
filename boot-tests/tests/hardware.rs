//! Lets the hardware fail while eithne runs.

use boot_tests::{BootError, Machine};

#[test]
fn a_panic_stops_the_cpu_for_good() -> Result<(), BootError> {
    let mut machine = Machine::boot_to_prompt()?;
    machine.report_hardware_failure()?;
    let outcome = machine.read_until("$ ");
    assert!(
        matches!(&outcome, Err(BootError::Panicked { transcript }) if transcript.contains("NMI")),
        "{outcome:?}"
    );
    machine.wait_until_halted()
}

#[test]
fn a_disk_that_stops_answering_is_given_up() -> Result<(), BootError> {
    const FAILURE: &str = "shell: cat: Io\n";
    let mut machine = Machine::boot_to_prompt()?;
    machine.stall_disk()?;
    let first_attempt = machine.run("cat /dev/console")?;
    assert!(
        first_attempt.starts_with("[disk] no answer"),
        "{first_attempt}"
    );
    assert!(first_attempt.ends_with(FAILURE), "{first_attempt}");
    assert_eq!(machine.run("cat /dev/console")?, FAILURE);
    assert_eq!(machine.run("echo this")?, "this\n");
    Ok(())
}
