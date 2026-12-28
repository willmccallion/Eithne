//! The kernel itself, as the firmware loaded it.

use core::slice;

use abi::Errno;
use kernel_core::pe::{self, Section};
use uefi::boot::{image_handle, open_protocol_exclusive};
use uefi::proto::loaded_image::LoadedImage;

use crate::arch::paging::{InPlace, PagePermissions};
use crate::mm::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, phys_to_virt};

/// Where the kernel's image is.
pub struct Image {
    start: PhysAddr,
}

impl Image {
    /// Ask the firmware for it.
    pub fn find() -> uefi::Result<Self> {
        let (start, _size) = open_protocol_exclusive::<LoadedImage>(image_handle())?.info();
        Ok(Self {
            start: PhysAddr::new(start.expose_provenance() as u64),
        })
    }

    /// The code and data, each with what the kernel does with it.
    pub fn sections(&self) -> Result<impl Iterator<Item = InPlace>, Errno> {
        // SAFETY: the image starts with its headers, which fill less than the
        // page that they have to themselves. Nothing writes to them.
        let headers =
            unsafe { slice::from_raw_parts(phys_to_virt(self.start).as_ptr(), PAGE_SIZE) };
        let sections = pe::sections(headers).ok_or(Errno::NotExecutable)?;
        Ok(sections.map(|section| self.locate(section)))
    }

    fn locate(&self, section: Section) -> InPlace {
        InPlace {
            region: MemoryRegion {
                start: self.start.offset(section.offset.into()),
                page_count: u64::from(section.size).div_ceil(PAGE_SIZE as u64),
            },
            permissions: PagePermissions {
                writable: section.is_writable,
                executable: section.is_executable,
            },
        }
    }
}
