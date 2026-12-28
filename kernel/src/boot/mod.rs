//! From the firmware to the first program.
//!
//! Each step needs what the ones before it did, so the stage that the machine
//! is in is part of its type.

mod error;
mod image;
mod programs;
mod screen;

use alloc::vec::Vec;
use core::convert::Infallible;

use abi::Errno;
use kernel_core::fallible::try_collect;
use kernel_core::file_system::NodeKind;
use kernel_core::path::AbsolutePath;
use uefi::boot::{MemoryType, exit_boot_services};
use uefi::{Status, entry};

use crate::arch::cpu::{disable_interrupts, halt};
use crate::arch::paging::{InPlace, PagePermissions};
use crate::arch::{init_interrupts, paging, serial};
use crate::drivers::fb::FramebufferInfo;
use crate::drivers::pci::PciAddress;
use crate::drivers::{fb, pci, virtio};
use crate::mm::addr::{MemoryRegion, PhysAddr};
use crate::mm::frame;
use crate::mm::memory_map::{firmware_regions, runtime_regions};
use crate::sched::stack::TaskStack;
use crate::{fs, println, process, sched};

use error::BootError;
use image::Image;
use programs::{BootPrograms, FIRST_PROGRAM};
use screen::find_framebuffer;

/// The directories that programs expect.
const DIRECTORIES: [&str; 6] = ["/bin", "/dev", "/etc", "/home", "/tmp", "/var"];

/// The firmware does not say where its code ends and its variables start.
const FIRMWARE_PERMISSIONS: PagePermissions = PagePermissions {
    writable: true,
    executable: true,
};

/// The machine while the kernel starts.
struct Machine<Stage> {
    programs: BootPrograms,
    framebuffer: Option<FramebufferInfo>,
    stage: Stage,
}

/// The firmware is still there, and lends its services.
struct Firmware {
    image: Image,
}

/// The firmware is gone, and the kernel has a heap.
struct OwnMemory {
    image: Image,
    /// What the services of the firmware need that outlast booting.
    services: Vec<MemoryRegion>,
    firmware_memory: Vec<MemoryRegion>,
}

/// The kernel reaches the memory of devices, and has dropped the firmware's
/// mappings.
struct DevicesMapped {
    devices: Vec<PciAddress>,
    firmware_memory: Vec<MemoryRegion>,
}

/// Devices work, and interrupts have handlers.
struct Running;

#[entry]
fn main() -> Status {
    let Err(error) = take_over();
    give_up(&error)
}

fn give_up(error: &BootError) -> ! {
    println!("[boot] cannot {error}");
    halt()
}

/// What runs on the stack of the firmware.
fn take_over() -> Result<Infallible, BootError> {
    let machine = Machine::new()?.leave_firmware()?;
    let stack = TaskStack::allocate()
        .ok_or(Errno::NoMemory)
        .map_err(|errno| BootError::Kernel("get a stack", errno))?;
    stack.call(start, machine)
}

fn start(machine: Machine<OwnMemory>) -> ! {
    let Err(error) = machine.start();
    give_up(&error)
}

impl Machine<Firmware> {
    fn new() -> Result<Self, BootError> {
        serial::init();
        println!("[boot] eithne");
        Ok(Self {
            programs: BootPrograms::read()
                .map_err(|error| BootError::Firmware("open the boot disk", error))?,
            framebuffer: find_framebuffer(),
            stage: Firmware {
                image: Image::find()
                    .map_err(|error| BootError::Firmware("find its own image", error))?,
            },
        })
    }

    fn leave_firmware(self) -> Result<Machine<OwnMemory>, BootError> {
        // SAFETY: nothing here refers to the firmware any more.
        let map = unsafe { exit_boot_services(MemoryType::LOADER_DATA) };
        // The firmware's handlers do not work without its mappings.
        disable_interrupts();
        // SAFETY: the firmware's tables are still in use, and there are no tasks.
        unsafe { paging::add_direct_map() };
        // SAFETY: the firmware is gone, and the direct map was just added.
        unsafe { frame::init(&map) }
            .map_err(|errno| BootError::Kernel("manage the memory", errno))?;
        let firmware_memory = list_regions(firmware_regions(&map))?;
        let services = list_regions(runtime_regions(&map))?;
        Ok(self.advance(|stage| OwnMemory {
            image: stage.image,
            services,
            firmware_memory,
        }))
    }
}

fn list_regions(
    regions: impl Iterator<Item = MemoryRegion>,
) -> Result<Vec<MemoryRegion>, BootError> {
    try_collect(regions.map(Ok))
        .map_err(|errno| BootError::Kernel("list the memory of the firmware", errno))
}

impl Machine<OwnMemory> {
    fn start(self) -> Result<Infallible, BootError> {
        self.replace_mappings()?.start_devices().run_first_program()
    }

    /// Must run on the kernel's own stack.
    fn replace_mappings(self) -> Result<Machine<DevicesMapped>, BootError> {
        let sections = self.stage.image.sections();
        let sections = sections.map_err(|errno| BootError::Kernel("read its own image", errno))?;
        let services = self.stage.services.iter().map(|&region| InPlace {
            region,
            permissions: FIRMWARE_PERMISSIONS,
        });
        // SAFETY: the kernel's stack and heap are in the direct map, interrupts
        // are off, and there are no tasks at this stage.
        unsafe { paging::keep_only_in_place(sections.chain(services)) }
            .map_err(|error| BootError::Kernel("map its own image", Errno::from(error)))?;

        // The firmware may have put the memory of devices behind all other.
        let devices = pci::scan().map_err(|errno| BootError::Kernel("list the devices", errno))?;
        let framebuffer_end = self.framebuffer.as_ref().map(FramebufferInfo::end);
        let end = pci::memory_end(&devices).max(framebuffer_end.unwrap_or(PhysAddr::new(0)));
        // SAFETY: as above.
        unsafe { paging::extend_direct_map(end) }
            .map_err(|error| BootError::Kernel("map the devices", Errno::from(error)))?;
        Ok(self.advance(|stage| DevicesMapped {
            devices,
            firmware_memory: stage.firmware_memory,
        }))
    }
}

impl Machine<DevicesMapped> {
    fn start_devices(self) -> Machine<Running> {
        // SAFETY: the machine is in this stage only once.
        unsafe { init_interrupts() };
        for region in &self.stage.firmware_memory {
            // SAFETY: the kernel has its own stack, page tables and interrupt
            // tables now, so it uses nothing of the firmware's any more.
            unsafe { frame::add(*region) };
        }
        virtio::init(&self.stage.devices);
        if let Some(info) = &self.framebuffer {
            // SAFETY: the firmware described it and is gone, and this stage has
            // it in the direct map.
            unsafe { fb::init(info) };
        }
        self.advance(|_| Running)
    }
}

impl Machine<Running> {
    fn run_first_program(self) -> Result<Infallible, BootError> {
        for path in DIRECTORIES {
            AbsolutePath::root()
                .join(path)
                .and_then(|path| fs::create(&path, NodeKind::Directory))
                .map_err(|errno| BootError::Kernel("create the directories", errno))?;
        }
        self.programs.into_files();
        let _first_task = AbsolutePath::root()
            .join(FIRST_PROGRAM)
            .and_then(|path| process::start_first(&path))
            .map_err(|errno| BootError::Kernel("start the first program", errno))?;
        println!(
            "[boot] {} pages of memory are free",
            frame::free_page_count()
        );
        sched::run_tasks()
    }
}

impl<Stage> Machine<Stage> {
    fn advance<Next>(self, next: impl FnOnce(Stage) -> Next) -> Machine<Next> {
        Machine {
            programs: self.programs,
            framebuffer: self.framebuffer,
            stage: next(self.stage),
        }
    }
}
