//! From the firmware to the first program.
//!
//! Each step needs what the ones before it did, so the stage that the machine
//! is in is part of its type.

mod error;
mod programs;
mod screen;

use alloc::vec::Vec;
use core::convert::Infallible;

use abi::Errno;
use kernel_core::file_system::NodeKind;
use kernel_core::path::AbsolutePath;
use uefi::boot::{MemoryType, exit_boot_services};
use uefi::{Status, entry};

use crate::arch::cpu::halt;
use crate::arch::{init_interrupts, paging, serial};
use crate::drivers::fb::FramebufferInfo;
use crate::drivers::pci::PciAddress;
use crate::drivers::{fb, pci, virtio};
use crate::mm::addr::PhysAddr;
use crate::mm::boot_info::BootMemoryInfo;
use crate::mm::frame;
use crate::{fs, println, process, sched};

use error::BootError;
use programs::BootPrograms;
use screen::find_framebuffer;

/// The directories that programs expect.
const DIRECTORIES: [&str; 6] = ["/bin", "/dev", "/etc", "/home", "/tmp", "/var"];

/// The machine while the kernel starts.
struct Machine<Stage> {
    programs: BootPrograms,
    framebuffer: Option<FramebufferInfo>,
    stage: Stage,
}

/// The firmware is still there, and lends its services.
struct Firmware;

/// The kernel has the memory to itself, and a heap.
struct OwnMemory {
    /// The first address past all memory.
    memory_end: PhysAddr,
}

/// The kernel reaches all memory, also that of devices.
struct Mapped {
    devices: Vec<PciAddress>,
}

/// Devices work, and interrupts have handlers.
struct Running;

#[entry]
fn main() -> Status {
    let Err(error) = start();
    println!("[boot] cannot {error}");
    halt()
}

fn start() -> Result<Infallible, BootError> {
    Machine::new()?
        .leave_firmware()?
        .map_memory()?
        .start_devices()
        .run_first_program()
}

impl Machine<Firmware> {
    fn new() -> Result<Self, BootError> {
        serial::init();
        println!("[boot] eithne");
        Ok(Self {
            programs: BootPrograms::read()
                .map_err(|error| BootError::Firmware("open the boot disk", error))?,
            framebuffer: find_framebuffer(),
            stage: Firmware,
        })
    }

    fn leave_firmware(self) -> Result<Machine<OwnMemory>, BootError> {
        // SAFETY: nothing here refers to the firmware any more.
        let map = unsafe { exit_boot_services(MemoryType::LOADER_DATA) };
        let memory = BootMemoryInfo::new(&map);
        // SAFETY: the firmware is gone, and its map says what it still uses.
        unsafe { frame::init(&memory) }
            .map_err(|errno| BootError::Kernel("manage the memory", errno))?;
        println!(
            "[boot] {} pages of memory are free",
            frame::free_page_count()
        );
        Ok(self.with_stage(OwnMemory {
            memory_end: memory.end,
        }))
    }
}

impl Machine<OwnMemory> {
    /// The firmware may have put the memory of devices behind all other.
    fn map_memory(self) -> Result<Machine<Mapped>, BootError> {
        let devices = pci::scan();
        let framebuffer_end = self.framebuffer.as_ref().map(FramebufferInfo::end);
        let end = self
            .stage
            .memory_end
            .max(pci::memory_end(&devices))
            .max(framebuffer_end.unwrap_or(PhysAddr::new(0)));
        // SAFETY: this stage still has the firmware's tables, and no tasks.
        unsafe { paging::init(end) }
            .map_err(|error| BootError::Kernel("map the memory", Errno::from(error)))?;
        Ok(self.with_stage(Mapped { devices }))
    }
}

impl Machine<Mapped> {
    fn start_devices(self) -> Machine<Running> {
        init_interrupts();
        virtio::init(&self.stage.devices);
        if let Some(info) = &self.framebuffer {
            // SAFETY: the firmware described it and is gone, and this stage has
            // it in the direct map.
            unsafe { fb::init(info) };
        }
        self.with_stage(Running)
    }
}

impl Machine<Running> {
    fn run_first_program(self) -> Result<Infallible, BootError> {
        for path in DIRECTORIES {
            fs::create(&AbsolutePath::root().join(path), NodeKind::Directory)
                .map_err(|errno| BootError::Kernel("create the directories", errno))?;
        }
        self.programs.store();
        let _first_task = self
            .programs
            .first()
            .ok_or(Errno::NotFound)
            .and_then(|program| process::start_first(program.contents()))
            .map_err(|errno| BootError::Kernel("start the first program", errno))?;
        sched::run_tasks()
    }
}

impl<Stage> Machine<Stage> {
    fn with_stage<Next>(self, stage: Next) -> Machine<Next> {
        Machine {
            programs: self.programs,
            framebuffer: self.framebuffer,
            stage,
        }
    }
}
