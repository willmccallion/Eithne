//! The kernel itself, as the firmware loaded it.

use uefi::boot::{image_handle, open_protocol_exclusive};
use uefi::proto::loaded_image::LoadedImage;

use crate::mm::addr::{MemoryRegion, PAGE_SIZE, PhysAddr};

/// Ask the firmware which memory the kernel's code and data are in.
pub fn find_image() -> uefi::Result<MemoryRegion> {
    let (start, size_bytes) = open_protocol_exclusive::<LoadedImage>(image_handle())?.info();
    Ok(MemoryRegion {
        start: PhysAddr::new(start.expose_provenance() as u64),
        page_count: size_bytes.div_ceil(PAGE_SIZE as u64),
    })
}
