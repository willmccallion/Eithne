//! Finding PCI devices and reading how they are set up.
//!
//! This uses two I/O ports that every x86_64 machine has. A device is selected
//! with one and accessed with the other, so only the boot code may do it.

use alloc::vec::Vec;
use core::fmt;
use core::iter::{from_fn, successors};

use abi::Errno;
use kernel_core::fallible::try_collect;

use crate::arch::port::Port;
use crate::mm::addr::PhysAddr;
use crate::println;

// SAFETY: this only chooses what the data port leads to.
const CONFIG_ADDRESS: Port = unsafe { Port::new(0x0CF8) };
// SAFETY: reading changes nothing, and only `write_u32` writes to it, which
// passes the condition on.
const CONFIG_DATA: Port = unsafe { Port::new(0x0CFC) };
const CONFIG_ENABLE: u32 = 1 << 31;

const DEVICES_PER_BUS: u8 = 32;
const FUNCTIONS_PER_DEVICE: u8 = 8;

// Where the registers are that every device has.
const VENDOR_ID: u8 = 0x00;
const DEVICE_ID: u8 = 0x02;
const COMMAND: u8 = 0x04;
const STATUS: u8 = 0x06;
const CLASS: u8 = 0x0A;
const HEADER_TYPE: u8 = 0x0E;
const FIRST_BAR: u8 = 0x10;
const CAPABILITIES: u8 = 0x34;

const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_BUS_MASTER: u16 = 1 << 2;
const STATUS_HAS_CAPABILITIES: u16 = 1 << 4;
const HEADER_HAS_FUNCTIONS: u8 = 1 << 7;
const HEADER_OF_DEVICE: u8 = 0;
const HEADER_OF_BRIDGE: u8 = 1;

/// How many base address registers a device has. Bridges have fewer.
const BAR_COUNT: u8 = 6;
/// How far apart the base address registers are.
const BAR_SIZE: u8 = 4;
const BAR_IS_FOR_PORTS: u32 = 1;
const BAR_TYPE_MASK: u32 = 0b110;
const BAR_TYPE_64_BIT: u32 = 0b100;
const BAR_FLAGS: u32 = 0xF;

/// More than fit in the space for them, so a list this long goes in circles.
const CAPABILITIES_MAX: usize = 64;

/// What kind of device it is, whoever made the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciId {
    pub vendor: u16,
    pub device: u16,
}

/// Where a device is on the PCI buses.
#[derive(Debug, Clone, Copy)]
pub struct PciAddress {
    bus: u8,
    device: u8,
    function: u8,
}

/// A base address register that sets where in memory a part of a device is.
#[derive(Debug, Clone, Copy)]
pub struct MemoryBar {
    pub start: PhysAddr,
    register: u8,
    /// Whether the next register holds the upper half of the address.
    is_64_bit: bool,
}

impl fmt::Display for PciAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02x}:{:02x}.{}", self.bus, self.device, self.function)
    }
}

/// Find every device.
pub fn scan() -> Result<Vec<PciAddress>, Errno> {
    let functions = (0..=u8::MAX)
        .flat_map(|bus| (0..DEVICES_PER_BUS).map(move |device| (bus, device)))
        .flat_map(|(bus, device)| PciAddress::functions(bus, device));
    let devices = try_collect(functions.map(Ok))?;
    for device in &devices {
        let PciId { vendor, device: id } = device.id();
        let class = device.read_u16(CLASS);
        println!("[pci] {device} vendor={vendor:#06x} device={id:#06x} class={class:#06x}");
    }
    Ok(devices)
}

/// The first address past the memory of all `devices`.
pub fn memory_end(devices: &[PciAddress]) -> PhysAddr {
    devices
        .iter()
        .flat_map(|&device| device.memory_bars().map(move |bar| device.end_of(bar)))
        .max()
        .unwrap_or(PhysAddr::new(0))
}

impl PciAddress {
    /// The functions of the device in one place, which is none without one.
    fn functions(bus: u8, device: u8) -> impl Iterator<Item = Self> {
        let first = Self {
            bus,
            device,
            function: 0,
        };
        let count = if !first.exists() {
            0
        } else if first.read_u8(HEADER_TYPE) & HEADER_HAS_FUNCTIONS != 0 {
            FUNCTIONS_PER_DEVICE
        } else {
            1
        };
        (0..count)
            .map(move |function| Self { function, ..first })
            .filter(|function| function.exists())
    }

    fn exists(self) -> bool {
        self.read_u16(VENDOR_ID) != u16::MAX
    }

    pub fn id(self) -> PciId {
        PciId {
            vendor: self.read_u16(VENDOR_ID),
            device: self.read_u16(DEVICE_ID),
        }
    }

    fn select(self, register: u8) {
        let address = CONFIG_ENABLE
            | u32::from(self.bus) << 16
            | u32::from(self.device) << 11
            | u32::from(self.function) << 8
            | u32::from(register & !0b11);
        CONFIG_ADDRESS.write_u32(address);
    }

    pub fn read_u32(self, register: u8) -> u32 {
        self.select(register);
        CONFIG_DATA.read_u32()
    }

    fn read_u16(self, register: u8) -> u16 {
        (self.read_u32(register) >> ((register & 0b10) * 8)) as u16
    }

    pub fn read_u8(self, register: u8) -> u8 {
        (self.read_u32(register) >> ((register & 0b11) * 8)) as u8
    }

    /// # Safety
    /// The device must not do anything with the new value that breaks memory
    /// safety.
    unsafe fn write_u32(self, register: u8, value: u32) {
        self.select(register);
        CONFIG_DATA.write_u32(value);
    }

    fn write_command(self, command: u16) {
        // The other half of this is the status, where writing 0 has no effect.
        // SAFETY: devices only use memory that their drivers give them.
        unsafe { self.write_u32(COMMAND, command.into()) };
    }

    /// Let the device answer to its memory addresses and use the memory itself.
    pub fn enable(self) {
        let command = self.read_u16(COMMAND);
        self.write_command(command | COMMAND_MEMORY | COMMAND_BUS_MASTER);
    }

    /// Where the capabilities are that the device lists.
    pub fn capabilities(self) -> impl Iterator<Item = u8> {
        let read_link = move |register| match self.read_u8(register) & !0b11 {
            0 => None,
            next => Some(next),
        };
        let has_list = self.read_u16(STATUS) & STATUS_HAS_CAPABILITIES != 0;
        let first = has_list.then(|| read_link(CAPABILITIES)).flatten();
        successors(first, move |&capability| read_link(capability + 1)).take(CAPABILITIES_MAX)
    }

    /// What base address register number `index` holds. `None` if it is unused,
    /// for ports, or does not exist.
    pub fn memory_bar(self, index: u8) -> Option<MemoryBar> {
        if index >= BAR_COUNT {
            return None;
        }
        let register = FIRST_BAR + index * BAR_SIZE;
        let low = self.read_u32(register);
        if low == 0 || low & BAR_IS_FOR_PORTS != 0 {
            return None;
        }
        let is_64_bit = low & BAR_TYPE_MASK == BAR_TYPE_64_BIT;
        let high = if is_64_bit {
            self.read_u32(register + BAR_SIZE)
        } else {
            0
        };
        Some(MemoryBar {
            register,
            is_64_bit,
            start: PhysAddr::new(join(low & !BAR_FLAGS, high)),
        })
    }

    fn memory_bars(self) -> impl Iterator<Item = MemoryBar> {
        let count = match self.read_u8(HEADER_TYPE) & !HEADER_HAS_FUNCTIONS {
            HEADER_OF_DEVICE => BAR_COUNT,
            HEADER_OF_BRIDGE => 2,
            _ => 0,
        };
        let mut index = 0;
        from_fn(move || {
            while index < count {
                let bar = self.memory_bar(index);
                index += if bar.is_some_and(|bar| bar.is_64_bit) {
                    2
                } else {
                    1
                };
                if bar.is_some() {
                    return bar;
                }
            }
            None
        })
    }

    /// The first address past the memory that `bar` leads to.
    fn end_of(self, bar: MemoryBar) -> PhysAddr {
        let command = self.read_u16(COMMAND);
        // The device must not answer to the addresses that this tries out.
        self.write_command(command & !COMMAND_MEMORY);
        let low = self.find_address_bits(bar.register) & !BAR_FLAGS;
        let high = if bar.is_64_bit {
            self.find_address_bits(bar.register + BAR_SIZE)
        } else {
            u32::MAX
        };
        self.write_command(command);
        bar.start.offset((!join(low, high)).wrapping_add(1))
    }

    /// The bits of a base address register that can be changed. The others are
    /// 0 because the address is a multiple of the size.
    fn find_address_bits(self, register: u8) -> u32 {
        let address = self.read_u32(register);
        // SAFETY: the device does not answer to memory addresses meanwhile.
        unsafe { self.write_u32(register, u32::MAX) };
        let changed = self.read_u32(register);
        // SAFETY: this is the address that the device had before.
        unsafe { self.write_u32(register, address) };
        changed
    }
}

const fn join(low: u32, high: u32) -> u64 {
    (high as u64) << 32 | low as u64
}
