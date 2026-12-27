//! Turns the machine off.

#![no_std]
#![no_main]

use libsys::entry_point;
use libsys::power::sys_power_off;
use libsys::program::Arguments;

entry_point!(power_off);

fn power_off(_arguments: Arguments) -> u8 {
    sys_power_off()
}
