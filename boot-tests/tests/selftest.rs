//! Runs the self-test program inside eithne.

use boot_tests::{BootError, Image, Machine};

#[test]
fn every_selftest_case_passes() -> Result<(), BootError> {
    let mut machine = Machine::boot(Image::SelfTest)?;
    let _boot_messages = machine.read_until("selftest: started\n")?;
    let report = machine.read_until("selftest: finished\n")?;
    assert!(!report.contains("FAILED"), "{report}");
    Ok(())
}
