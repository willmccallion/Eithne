//! The programs on the boot disk, which only the firmware can read.

use core::ptr;
use core::slice;

use abi::{Errno, OpenFlags};
use kernel_core::path::AbsolutePath;
use uefi::boot::{MemoryType, allocate_pool, get_image_file_system, image_handle};
use uefi::proto::media::file::{Directory, File, FileAttribute, FileMode, RegularFile};
use uefi::{CStr16, Status, cstr16};

use crate::fs::NodeFile;
use crate::mm::addr::{PhysAddr, phys_to_virt};
use crate::println;

/// Where each program is on the boot disk, and where programs find it later.
/// The first one is the first to run.
const PROGRAMS: [(&CStr16, &str); 7] = [
    (cstr16!(r"\EFI\eithne\init"), "/bin/shell"),
    (cstr16!(r"\EFI\eithne\bin\cat"), "/bin/cat"),
    (cstr16!(r"\EFI\eithne\bin\ls"), "/bin/ls"),
    (cstr16!(r"\EFI\eithne\bin\mkdir"), "/bin/mkdir"),
    (cstr16!(r"\EFI\eithne\bin\rm"), "/bin/rm"),
    (cstr16!(r"\EFI\eithne\bin\stat"), "/bin/stat"),
    (cstr16!(r"\EFI\eithne\bin\write"), "/bin/write"),
];

/// The programs that could be read, in memory that the firmware leaves alone.
pub struct BootPrograms([Option<BootProgram>; PROGRAMS.len()]);

pub struct BootProgram {
    path: &'static str,
    start: PhysAddr,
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

    pub const fn first(&self) -> Option<&BootProgram> {
        self.0[0].as_ref()
    }

    /// Store the programs as files.
    pub fn store(&self) {
        for program in self.0.iter().flatten() {
            if let Err(errno) = program.store() {
                println!("[boot] cannot store {}: {errno:?}", program.path);
            }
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

        let memory = allocate_pool(MemoryType::LOADER_DATA, size_bytes)?.as_ptr();
        // SAFETY: the memory is new and has this size.
        unsafe { ptr::write_bytes(memory, 0, size_bytes) };
        // SAFETY: the memory now has a value, and nothing else uses it.
        let target = unsafe { slice::from_raw_parts_mut(memory, size_bytes) };
        let size_bytes = file.read(target)?;
        Ok(Self {
            path,
            start: PhysAddr::new(memory.expose_provenance() as u64),
            size_bytes,
        })
    }

    /// What the file holds.
    pub const fn contents(&self) -> &[u8] {
        // SAFETY: the file was read to this memory, which is never freed.
        unsafe { slice::from_raw_parts(phys_to_virt(self.start).as_ptr(), self.size_bytes) }
    }

    fn store(&self) -> Result<(), Errno> {
        let path = AbsolutePath::root().join(self.path);
        let file = NodeFile::open(&path, OpenFlags::WRITE_ONLY | OpenFlags::CREATE)?;
        file.write(self.contents()).map(drop)
    }
}
