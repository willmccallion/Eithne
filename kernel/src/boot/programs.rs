//! The programs on the boot disk, which only the firmware can read.

use core::ptr;
use core::slice;

use abi::{Errno, OpenFlags};
use kernel_core::path::AbsolutePath;
use uefi::boot::{AllocateType, MemoryType, allocate_pages, get_image_file_system, image_handle};
use uefi::proto::media::file::{Directory, File, FileAttribute, FileMode, RegularFile};
use uefi::{CStr16, Status, cstr16};

use crate::arch::paging::INITIAL_MAP_END;
use crate::fs::NodeFile;
use crate::mm::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, phys_to_virt};
use crate::mm::frame;
use crate::println;

/// The program to run first.
pub const FIRST_PROGRAM: &str = "/bin/init";

/// Where each program is on the boot disk, and where programs find it later.
const PROGRAMS: [(&CStr16, &str); 9] = [
    (cstr16!(r"\EFI\eithne\init"), FIRST_PROGRAM),
    (cstr16!(r"\EFI\eithne\bin\cat"), "/bin/cat"),
    (cstr16!(r"\EFI\eithne\bin\ls"), "/bin/ls"),
    (cstr16!(r"\EFI\eithne\bin\mkdir"), "/bin/mkdir"),
    (cstr16!(r"\EFI\eithne\bin\poweroff"), "/bin/poweroff"),
    (cstr16!(r"\EFI\eithne\bin\rm"), "/bin/rm"),
    (cstr16!(r"\EFI\eithne\bin\shell"), "/bin/shell"),
    (cstr16!(r"\EFI\eithne\bin\stat"), "/bin/stat"),
    (cstr16!(r"\EFI\eithne\bin\write"), "/bin/write"),
];

/// Makes the firmware pick memory that the kernel can still reach later.
const IN_DIRECT_MAP: AllocateType = AllocateType::MaxAddress(INITIAL_MAP_END.as_u64() - 1);

/// The programs that could be read, in memory that the firmware leaves alone.
pub struct BootPrograms([Option<BootProgram>; PROGRAMS.len()]);

struct BootProgram {
    path: &'static str,
    memory: MemoryRegion,
    size_bytes: usize,
}

impl BootPrograms {
    /// Read the programs, as long as the firmware is there. One that is missing
    /// is left out.
    pub fn read() -> uefi::Result<Self> {
        let mut file_system = get_image_file_system(image_handle())?;
        let mut root = file_system.open_volume()?;
        Ok(Self(PROGRAMS.map(|(file, path)| {
            BootProgram::read(&mut root, file, path)
                .inspect_err(|error| println!("[boot] cannot read {file}: {}", error.status()))
                .ok()
        })))
    }

    /// Move the programs into files.
    pub fn into_files(self) {
        for program in self.0.into_iter().flatten() {
            if let Err(errno) = program.store() {
                println!("[boot] cannot store {}: {errno:?}", program.path);
            }
            program.free();
        }
    }
}

impl BootProgram {
    fn read(root: &mut Directory, file: &CStr16, path: &'static str) -> uefi::Result<Self> {
        let mut file = root
            .open(file, FileMode::Read, FileAttribute::empty())?
            .into_regular_file()
            .ok_or(Status::INVALID_PARAMETER)?;
        file.set_position(RegularFile::END_OF_FILE)?;
        let size_bytes = file.get_position()? as usize;
        file.set_position(0)?;

        let page_count = size_bytes.div_ceil(PAGE_SIZE);
        let memory = allocate_pages(IN_DIRECT_MAP, MemoryType::LOADER_DATA, page_count)?.as_ptr();
        // SAFETY: the memory is new and has this size.
        unsafe { ptr::write_bytes(memory, 0, size_bytes) };
        // SAFETY: the memory now has a value, and nothing else uses it.
        let target = unsafe { slice::from_raw_parts_mut(memory, size_bytes) };
        let size_bytes = file.read(target)?;
        Ok(Self {
            path,
            memory: MemoryRegion {
                start: PhysAddr::new(memory.expose_provenance() as u64),
                page_count: page_count as u64,
            },
            size_bytes,
        })
    }

    /// What the file holds.
    const fn contents(&self) -> &[u8] {
        let start = phys_to_virt(self.memory.start).as_ptr();
        // SAFETY: the file was read to this memory, which only `free` gives up.
        unsafe { slice::from_raw_parts(start, self.size_bytes) }
    }

    /// Give the memory to the kernel.
    fn free(self) {
        // SAFETY: the firmware set the memory aside for the program, which is
        // gone after this.
        unsafe { frame::add(self.memory) };
    }

    fn store(&self) -> Result<(), Errno> {
        let path = AbsolutePath::root().join(self.path)?;
        let file = NodeFile::open(&path, OpenFlags::WRITE_ONLY | OpenFlags::CREATE)?;
        file.write(self.contents()).map(drop)
    }
}
