//! eithne UEFI kernel.
#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod console;
mod drivers;
mod fs;
mod mm;
mod panic;
mod process;
mod sched;
mod sync;
mod syscall;

use core::ptr::NonNull;
use core::slice;

use abi::OpenFlags;
use drivers::{pci, virtio};
use fs::NodeFile;
use kernel_core::file_system::NodeKind;
use kernel_core::path::AbsolutePath;
use mm::addr::{PhysAddr, phys_to_virt};
use mm::layout::KERNEL_VIRT_BASE;
use uefi::CStr16;
use uefi::boot::{self, MemoryType};
use uefi::prelude::*;
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};
use uefi::proto::media::file::{File, FileAttribute, FileInfo, FileMode};

/// Maximum number of ELF binaries loaded from ESP at boot.
const MAX_ESP_BINARIES: usize = 16;

/// A single ELF binary loaded from the ESP into LOADER_DATA memory.
struct EspBinary {
    /// Physical pointer to the loaded data.
    ptr: NonNull<u8>,
    /// Size in bytes.
    len: usize,
    /// Target VFS path (e.g. "/bin/shell").
    vfs_path: &'static str,
}

impl EspBinary {
    /// What was loaded, once the direct map is in place.
    fn contents(&self) -> &[u8] {
        let start = phys_to_virt(PhysAddr::new(self.ptr.as_ptr() as u64));
        // SAFETY: `len` bytes were loaded there, and the memory is never freed.
        unsafe { slice::from_raw_parts(start.as_ptr::<u8>(), self.len) }
    }
}

/// Collection of ELF binaries loaded from ESP before `exit_boot_services`.
struct EspBinaries {
    /// Loaded binaries.
    entries: [Option<EspBinary>; MAX_ESP_BINARIES],
    /// Number of entries loaded.
    count: usize,
}

/// GOP framebuffer info captured before exit_boot_services.
///
/// Contains only plain scalar values — no UEFI pointers — so it survives
/// after boot services are torn down.
#[derive(Debug)]
pub struct FrameBufferInfo {
    /// Framebuffer base address.
    pub base: u64,
    /// Size in bytes.
    pub size: usize,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Stride in pixels.
    pub stride: usize,
    /// Whether pixel format is BGR.
    pub is_bgr: bool,
}

#[allow(clippy::expect_used)] // Boot-time entry point: panicking is appropriate for fatal init failures.
#[entry]
fn efi_main() -> Status {
    arch::serial::init();

    println!("[eithne] kernel booting...");

    // Load ELF binaries from ESP before exiting boot services.
    let esp_bins = load_esp_binaries();

    // Capture GOP framebuffer info before exiting boot services.
    let fb_info = capture_gop_info();

    // Exit UEFI boot services and get the final memory map.
    let mmap = unsafe { boot::exit_boot_services(MemoryType::LOADER_DATA) };

    let boot_info = mm::boot_info::BootMemoryInfo::from_uefi_mmap(&mmap);

    kernel_main(&boot_info, &esp_bins, fb_info.as_ref())
}

/// Capture GOP framebuffer information before exiting boot services.
///
/// The physical framebuffer address remains valid after exit_boot_services
/// even though the protocol handle itself becomes invalid.
fn capture_gop_info() -> Option<FrameBufferInfo> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>().ok()?;
    let mut gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle).ok()?;

    let mode_info = gop.current_mode_info();
    let (width, height) = mode_info.resolution();
    let stride = mode_info.stride();

    let is_bgr = match mode_info.pixel_format() {
        PixelFormat::Bgr => true,
        PixelFormat::Rgb => false,
        other => {
            println!("[gop] unsupported pixel format: {:?}", other);
            return None;
        }
    };

    let mut fb = gop.frame_buffer();
    let base = fb.as_mut_ptr() as u64;
    let size = fb.size();

    println!(
        "[gop] {}x{} stride={} {} base={:#x} size={:#x}",
        width,
        height,
        stride,
        if is_bgr { "BGR" } else { "RGB" },
        base,
        size
    );

    Some(FrameBufferInfo {
        base,
        size,
        width,
        height,
        stride,
        is_bgr,
    })
}

/// Load user-space ELF binaries from the ESP into LOADER_DATA pool allocations.
///
/// Loads the init shell and all `/bin/` utilities so they survive
/// `exit_boot_services` and can be placed into the VFS later.
#[allow(clippy::expect_used)] // Boot-time: panicking is appropriate if ESP is unreadable.
fn load_esp_binaries() -> EspBinaries {
    #[repr(align(8))]
    struct AlignedBuf([u8; 256]);

    const NONE: Option<EspBinary> = None;

    let binaries: &[(&CStr16, &str)] = &[
        (cstr16!(r"\EFI\eithne\init"), "/bin/shell"),
        (cstr16!(r"\EFI\eithne\bin\cat"), "/bin/cat"),
        (cstr16!(r"\EFI\eithne\bin\ls"), "/bin/ls"),
        (cstr16!(r"\EFI\eithne\bin\mkdir"), "/bin/mkdir"),
        (cstr16!(r"\EFI\eithne\bin\rm"), "/bin/rm"),
        (cstr16!(r"\EFI\eithne\bin\stat"), "/bin/stat"),
        (cstr16!(r"\EFI\eithne\bin\write"), "/bin/write"),
    ];

    let mut sfs = boot::get_image_file_system(boot::image_handle())
        .expect("[esp] failed to open ESP filesystem");
    let mut root = sfs.open_volume().expect("[esp] failed to open root");

    let mut bins = EspBinaries {
        entries: [NONE; MAX_ESP_BINARIES],
        count: 0,
    };

    for &(esp_path, vfs_path) in binaries {
        let Ok(handle) = root.open(esp_path, FileMode::Read, FileAttribute::empty()) else {
            println!("[esp] skipping {} (not found)", vfs_path);
            continue;
        };

        let Some(mut file) = handle.into_regular_file() else {
            continue;
        };

        let mut info_buf = AlignedBuf([0u8; 256]);
        let Ok(info) = file.get_info::<FileInfo>(&mut info_buf.0) else {
            continue;
        };
        let file_size = info.file_size() as usize;
        if file_size == 0 {
            continue;
        }

        let buf_ptr = boot::allocate_pool(MemoryType::LOADER_DATA, file_size)
            .expect("[esp] failed to allocate pool");
        let buf_slice = unsafe { slice::from_raw_parts_mut(buf_ptr.as_ptr(), file_size) };
        let bytes_read = file.read(buf_slice).expect("[esp] failed to read file");

        println!("[esp] loaded {} ({} bytes)", vfs_path, bytes_read);

        if bins.count < MAX_ESP_BINARIES {
            bins.entries[bins.count] = Some(EspBinary {
                ptr: buf_ptr,
                len: bytes_read,
                vfs_path,
            });
            bins.count += 1;
        }
    }

    bins
}

fn kernel_main(
    boot_info: &mm::boot_info::BootMemoryInfo,
    esp_bins: &EspBinaries,
    fb_info: Option<&FrameBufferInfo>,
) -> ! {
    println!("[eithne] entering kernel_main");

    mm::init(boot_info);
    let pci_devices = pci::scan();

    // The direct map also has to cover the framebuffer and the PCI device
    // memory, which the firmware may place above 4 GiB.
    let mut max_phys = boot_info.max_phys_addr.as_u64();
    if let Some(fb) = fb_info {
        max_phys = max_phys.max(fb.base + fb.size as u64);
    }
    max_phys = max_phys.max(pci::memory_end(&pci_devices).as_u64());
    arch::paging::init_higher_half(max_phys);
    mm::set_higher_half_offset(KERNEL_VIRT_BASE);
    arch::paging::save_boot_mappings();

    // The GDT and IDT are addressed through the direct map.
    arch::init_interrupts();
    arch::syscall::init();

    arch::serial::enable_rx_interrupt();
    virtio::init(&pci_devices);

    if let Some(fb) = fb_info {
        drivers::fb::init(fb);
        drivers::fb::console::init();
        println!("[fb] framebuffer console initialized");
    }

    create_directories();
    store_programs(esp_bins);

    // The first program on the boot disk becomes the init process.
    if let Some(bin) = &esp_bins.entries[0]
        && let Err(errno) = process::start_first(bin.contents())
    {
        println!("[init] cannot start {}: {errno:?}", bin.vfs_path);
    }

    println!("[eithne] initialization complete - entering scheduler loop.");

    sched::run_tasks()
}

/// Create the directories that programs expect.
fn create_directories() {
    for path in ["/bin", "/dev", "/etc", "/home", "/tmp", "/var"] {
        let directory = AbsolutePath::root().join(path);
        if let Err(errno) = fs::create(&directory, NodeKind::Directory) {
            println!("[init] cannot create {path}: {errno:?}");
        }
    }
}

/// Store the programs from the boot disk as files.
fn store_programs(bins: &EspBinaries) {
    for bin in bins.entries.iter().flatten() {
        let path = AbsolutePath::root().join(bin.vfs_path);
        let stored = NodeFile::open(&path, OpenFlags::WRITE_ONLY | OpenFlags::CREATE)
            .and_then(|file| file.write(bin.contents()));
        if let Err(errno) = stored {
            println!("[init] cannot store {}: {errno:?}", bin.vfs_path);
        }
    }
}
