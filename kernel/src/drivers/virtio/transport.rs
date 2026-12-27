//! How a driver reaches a virtio device on PCI.

use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::ops::Deref;
use core::ptr::NonNull;

use super::SetupError;
use crate::drivers::pci::PciAddress;
use crate::mm::addr::{PhysAddr, VirtAddr, phys_to_virt};

/// Marks the PCI capabilities that say where a virtio structure is.
const VENDOR_SPECIFIC: u8 = 0x09;

// Where the fields of such a capability are.
const STRUCTURE_KIND: u8 = 3;
const STRUCTURE_BAR: u8 = 4;
const STRUCTURE_OFFSET: u8 = 8;
const DOORBELL_SPACING: u8 = 16;

const COMMON_CONFIG: u8 = 1;
const DOORBELLS: u8 = 2;
const DEVICE_CONFIG: u8 = 4;

const STATUS_ACKNOWLEDGED: u8 = 1 << 0;
const STATUS_HAS_DRIVER: u8 = 1 << 1;
const STATUS_RUNNING: u8 = 1 << 2;
const STATUS_FEATURES_OK: u8 = 1 << 3;

/// The device follows version 1 of the standard. This is in the second half of
/// the 64 feature bits.
const FEATURE_VERSION_1: u32 = 1 << 0;

/// How often to look for a change before giving up on the device.
const POLL_LIMIT: usize = 100_000_000;

/// Registers or memory that a driver uses together with its device.
pub struct Shared<T>(NonNull<T>);

// SAFETY: `at` makes sure that nothing else on this side uses the memory.
unsafe impl<T: Send> Send for Shared<T> {}

impl<T> Shared<T> {
    /// # Safety
    /// There must be a `T` at `address` for good, which only this driver uses.
    /// It must consist of [`Volatile`] values.
    pub const unsafe fn at(address: VirtAddr) -> Self {
        // SAFETY: the caller guarantees that the address is not null.
        Self(unsafe { NonNull::new_unchecked(address.as_mut_ptr()) })
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: `at` makes sure that this is a `T` for good.
        unsafe { self.0.as_ref() }
    }
}

/// A value that a device may read or write at any time, so any bits must be
/// valid for it.
#[repr(transparent)]
pub struct Volatile<T>(UnsafeCell<T>);

impl<T: Copy> Volatile<T> {
    pub fn read(&self) -> T {
        // SAFETY: the reference makes sure that there is a `T`.
        unsafe { self.0.get().read_volatile() }
    }

    pub fn write(&self, value: T) {
        // SAFETY: the reference makes sure that there is a `T`, and only this
        // CPU uses it because the cell is not `Sync`.
        unsafe { self.0.get().write_volatile(value) };
    }
}

/// A 64-bit value that a device only lets drivers access in halves.
#[repr(C)]
pub struct VolatileHalves {
    low: Volatile<u32>,
    high: Volatile<u32>,
}

impl VolatileHalves {
    pub fn read(&self) -> u64 {
        u64::from(self.high.read()) << 32 | u64::from(self.low.read())
    }

    fn write(&self, value: u64) {
        self.low.write(value as u32);
        self.high.write((value >> 32) as u32);
    }
}

/// The settings that every kind of virtio device has.
#[repr(C)]
struct CommonConfig {
    device_feature_half: Volatile<u32>,
    device_features: Volatile<u32>,
    driver_feature_half: Volatile<u32>,
    driver_features: Volatile<u32>,
    _config_interrupt: Volatile<u16>,
    _queue_count: Volatile<u16>,
    status: Volatile<u8>,
    /// Changes whenever the device changes its own settings.
    generation: Volatile<u8>,
    /// Which queue the fields from here on are about.
    selected_queue: Volatile<u16>,
    queue_size: Volatile<u16>,
    _queue_interrupt: Volatile<u16>,
    queue_enabled: Volatile<u16>,
    queue_doorbell: Volatile<u16>,
    queue_descriptors: VolatileHalves,
    queue_available: VolatileHalves,
    queue_used: VolatileHalves,
}

const _: () = assert!(size_of::<CommonConfig>() == 56);

/// Where the parts of a queue are.
pub struct QueueAddresses {
    pub descriptors: PhysAddr,
    pub available: PhysAddr,
    pub used: PhysAddr,
}

/// Tells the device that a queue has new requests.
pub struct Doorbell {
    register: Shared<Volatile<u16>>,
    queue: u16,
}

impl Doorbell {
    pub fn ring(&self) {
        self.register.write(self.queue);
    }
}

/// Access to the registers of a virtio device.
pub struct Transport {
    common: Shared<CommonConfig>,
    doorbells: VirtAddr,
    /// How many bytes one doorbell is from the next.
    doorbell_spacing: u32,
    device_config: VirtAddr,
}

impl Transport {
    pub fn new(device: PciAddress) -> Option<Self> {
        let common = structure_address(device, find_structure(device, COMMON_CONFIG)?)?;
        let doorbells = find_structure(device, DOORBELLS)?;
        let device_config = find_structure(device, DEVICE_CONFIG)?;
        let transport = Self {
            // SAFETY: the device has this structure there, and the direct map
            // covers the memory of every device for good.
            common: unsafe { Shared::at(common) },
            doorbells: structure_address(device, doorbells)?,
            doorbell_spacing: device.read_u32(doorbells + DOORBELL_SPACING),
            device_config: structure_address(device, device_config)?,
        };
        device.enable();
        Some(transport)
    }

    /// Make the device forget everything and stop using memory.
    pub fn reset(&self) -> Result<(), SetupError> {
        self.common.status.write(0);
        if poll(|| self.common.status.read() == 0) {
            Ok(())
        } else {
            Err(SetupError::ResetTimedOut)
        }
    }

    /// Agree on the features that both sides support, which is only what
    /// version 1 of the standard requires.
    pub fn negotiate(&self) -> Result<(), SetupError> {
        self.add_status(STATUS_ACKNOWLEDGED);
        self.add_status(STATUS_HAS_DRIVER);

        self.common.device_feature_half.write(1);
        if self.common.device_features.read() & FEATURE_VERSION_1 == 0 {
            return Err(SetupError::TooOld);
        }
        for (half, features) in [(0, 0), (1, FEATURE_VERSION_1)] {
            self.common.driver_feature_half.write(half);
            self.common.driver_features.write(features);
        }

        self.add_status(STATUS_FEATURES_OK);
        if self.common.status.read() & STATUS_FEATURES_OK == 0 {
            return Err(SetupError::FeaturesRefused);
        }
        Ok(())
    }

    /// Give the device a queue with space for `size` descriptors.
    pub fn add_queue(
        &self,
        queue: u16,
        size: u16,
        addresses: &QueueAddresses,
    ) -> Result<Doorbell, SetupError> {
        self.common.selected_queue.write(queue);
        if self.common.queue_size.read() < size {
            return Err(SetupError::QueueTooSmall);
        }
        self.common.queue_size.write(size);
        let QueueAddresses {
            descriptors,
            available,
            used,
        } = addresses;
        self.common.queue_descriptors.write(descriptors.as_u64());
        self.common.queue_available.write(available.as_u64());
        self.common.queue_used.write(used.as_u64());
        self.common.queue_enabled.write(1);

        let index = u64::from(self.common.queue_doorbell.read());
        let register = self
            .doorbells
            .offset(index * u64::from(self.doorbell_spacing));
        Ok(Doorbell {
            // SAFETY: the device has the doorbell of this queue there, and the
            // direct map covers the memory of every device for good.
            register: unsafe { Shared::at(register) },
            queue,
        })
    }

    /// Let the device take requests.
    pub fn start(&self) {
        self.add_status(STATUS_RUNNING);
    }

    /// What `read` finds in the settings that only this kind of device has.
    ///
    /// # Safety
    /// This kind of device must have a `T` there, which consists of
    /// [`Volatile`] values.
    pub unsafe fn read_device_config<T, V>(&self, read: impl Fn(&T) -> V) -> V {
        // SAFETY: the caller guarantees the type, and the direct map covers the
        // memory of every device for good.
        let config = unsafe { Shared::at(self.device_config) };
        loop {
            let generation = self.common.generation.read();
            let value = read(&config);
            if self.common.generation.read() == generation {
                return value;
            }
        }
    }

    fn add_status(&self, status: u8) {
        self.common.status.write(self.common.status.read() | status);
    }
}

/// Wait until `is_done`, and return whether it was before the limit.
pub fn poll(is_done: impl Fn() -> bool) -> bool {
    (0..POLL_LIMIT).any(|_| {
        spin_loop();
        is_done()
    })
}

/// Find the PCI capability about the virtio structure `kind`.
fn find_structure(device: PciAddress, kind: u8) -> Option<u8> {
    device.capabilities().find(|&capability| {
        device.read_u8(capability) == VENDOR_SPECIFIC
            && device.read_u8(capability + STRUCTURE_KIND) == kind
    })
}

/// Where the structure is that a PCI capability is about.
fn structure_address(device: PciAddress, capability: u8) -> Option<VirtAddr> {
    let bar = device.memory_bar(device.read_u8(capability + STRUCTURE_BAR))?;
    let offset = device.read_u32(capability + STRUCTURE_OFFSET);
    Some(phys_to_virt(bar.start.offset(offset.into())))
}
