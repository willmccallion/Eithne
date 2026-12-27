//! Address spaces: the kernel's own mappings and those of each process.
//!
//! The kernel maps all physical memory in the upper half, and its own image also
//! where UEFI loaded it. Every process shares that, and keeps its own memory in
//! top-level slots that are left empty.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::iter::once;
use core::ptr;

use abi::Errno;

use super::page_table::{Entry, EntryFlags, Level, PageTable, Pd, Pdpt, Pml4, Pt, entries_below};
use crate::mm::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, VirtAddr, pages, phys_to_virt};
use crate::mm::frame;
use crate::mm::layout::{DIRECT_MAP_START, USER_SPACE_END};

/// The flags that every page of a program has.
const USER_PAGE: EntryFlags = EntryFlags::PRESENT.with(EntryFlags::USER);

/// What a program may do with a page besides reading it.
#[derive(Debug, Clone, Copy)]
pub struct PagePermissions {
    pub writable: bool,
    pub executable: bool,
}

impl PagePermissions {
    pub const READ_WRITE: Self = Self {
        writable: true,
        executable: false,
    };

    const fn entry_flags(self) -> EntryFlags {
        let mut flags = USER_PAGE;
        if self.writable {
            flags = flags.with(EntryFlags::WRITABLE);
        }
        if !self.executable {
            flags = flags.with(EntryFlags::NO_EXECUTE);
        }
        flags
    }
}

/// Why a page could not be mapped or written to.
#[derive(Debug)]
pub enum MapError {
    OutOfMemory,
    AlreadyMapped,
    NotMapped,
    OutsideUserSpace,
}

impl From<MapError> for Errno {
    fn from(error: MapError) -> Self {
        match error {
            MapError::OutOfMemory => Self::NoMemory,
            MapError::AlreadyMapped | MapError::NotMapped | MapError::OutsideUserSpace => {
                Self::BadAddress
            }
        }
    }
}

/// How far the direct map goes from the start. A table of its own covers this
/// much, so it needs no memory that the kernel would have to find first.
pub const INITIAL_MAP_END: PhysAddr = PhysAddr::new(1 << Pml4::INDEX_SHIFT);

/// The flags of entries that lead to the kernel's tables.
const KERNEL_TABLES: EntryFlags = EntryFlags::PRESENT.with(EntryFlags::WRITABLE);

/// The flags of what the direct map consists of, which is pages of 1 GiB.
const DIRECT_MAP: EntryFlags = KERNEL_TABLES
    .with(EntryFlags::HUGE)
    .with(EntryFlags::GLOBAL)
    .with(EntryFlags::NO_EXECUTE);

/// A table in the kernel's image. That is mapped where it is physically, so
/// this is a frame like any other.
struct ImageTable<L>(UnsafeCell<PageTable<L>>);

// SAFETY: only the boot code changes these tables, before there are any tasks.
unsafe impl<L> Sync for ImageTable<L> {}

impl<L: Level> ImageTable<L> {
    const fn new() -> Self {
        Self(UnsafeCell::new(PageTable::EMPTY))
    }

    fn address(&self) -> PhysAddr {
        PhysAddr::new(self.0.get().expose_provenance() as u64)
    }
}

/// The top-level table that holds only the kernel's mappings.
static KERNEL_TABLE: ImageTable<Pml4> = ImageTable::new();

/// The direct map up to `INITIAL_MAP_END`.
static DIRECT_MAP_TABLE: ImageTable<Pdpt> = ImageTable::new();

/// The top-level page table with only the kernel's mappings, which the idle
/// loop runs on.
pub fn kernel_cr3() -> PhysAddr {
    KERNEL_TABLE.address()
}

fn current_cr3() -> PhysAddr {
    let cr3: u64;
    // SAFETY: reading CR3 has no side effects.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    // The low bits hold cache attributes.
    PhysAddr::new(cr3 & !(PAGE_SIZE as u64 - 1))
}

/// Make the CPU translate addresses through the top-level table at `cr3`.
///
/// # Safety
/// The table must map the kernel the way `kernel_cr3` does, and stay allocated
/// until another one is loaded.
pub unsafe fn load_page_tables(cr3: PhysAddr) {
    // SAFETY: the caller guarantees that the kernel stays mapped.
    unsafe { asm!("mov cr3, {}", in(reg) cr3.as_u64(), options(nostack, preserves_flags)) };
}

/// The memory of one process. Dropping it frees every page.
pub struct AddressSpace {
    cr3: PhysAddr,
}

impl AddressSpace {
    /// An address space with nothing but the kernel's mappings.
    pub fn new() -> Result<Self, MapError> {
        let cr3 = frame::alloc_frame().ok_or(MapError::OutOfMemory)?;
        // SAFETY: the new frame is as large as the table and unused.
        unsafe { copy_frame(kernel_cr3(), cr3) };
        Ok(Self { cr3 })
    }

    /// Physical address of the top-level table.
    pub const fn cr3(&self) -> PhysAddr {
        self.cr3
    }

    /// The lowest address of the first top-level slot that nothing uses.
    pub fn find_free_user_base(&self) -> Option<VirtAddr> {
        lower_half(self.pml4())
            .find(|(_, entry)| !entry.is_present())
            .map(|(start, _)| start)
    }

    /// Map a new page of zeroes at `address`.
    pub fn map_zeroed_page(
        &mut self,
        address: VirtAddr,
        permissions: PagePermissions,
    ) -> Result<(), MapError> {
        let entry = self.empty_entry(address)?;
        let page = frame::alloc_zeroed_frame().ok_or(MapError::OutOfMemory)?;
        *entry = Entry::new(page, permissions.entry_flags());
        Ok(())
    }

    /// Copy `source` to user pages from `start` on, even to those that the
    /// program itself may only read.
    pub fn write(&mut self, start: VirtAddr, source: &[u8]) -> Result<(), MapError> {
        let mut address = start;
        let mut rest = source;
        while !rest.is_empty() {
            let offset = address.offset_in_page();
            let entry = self.user_entry_mut(address).ok_or(MapError::NotMapped)?;
            let target = phys_to_virt(entry.target())
                .offset(offset as u64)
                .as_mut_ptr();
            let (piece, later) = rest.split_at(rest.len().min(PAGE_SIZE - offset));
            // SAFETY: the piece fits on the page, which belongs to this address
            // space alone, and that is borrowed mutably.
            unsafe { ptr::copy_nonoverlapping(piece.as_ptr(), target, piece.len()) };
            address = address.offset(piece.len() as u64);
            rest = later;
        }
        Ok(())
    }

    /// Unmap and free the user page at `address`, if there is one.
    pub fn free_page(&mut self, address: VirtAddr) {
        let Some(entry) = self.user_entry_mut(address) else {
            return;
        };
        let page = entry.target();
        entry.clear();
        flush_tlb_entry(address);
        // SAFETY: only this address space mapped the page, until just now.
        unsafe { frame::dealloc_frame(page) };
    }

    /// The frame behind the user page that covers `address`.
    pub fn user_page(&self, address: VirtAddr) -> Option<PhysAddr> {
        self.user_entry(address).map(Entry::target)
    }

    /// The frame behind the user page that covers `address`, if the program
    /// may write to it.
    pub fn writable_user_page(&self, address: VirtAddr) -> Option<PhysAddr> {
        self.user_entry(address)
            .filter(|entry| entry.contains(EntryFlags::WRITABLE))
            .map(Entry::target)
    }

    /// A new address space with a copy of every user page.
    pub fn duplicate(&self) -> Result<Self, MapError> {
        let mut copy = Self::new()?;
        for (address, entry) in self.user_pages() {
            let copied_entry = copy.empty_entry(address)?;
            let page = frame::alloc_frame().ok_or(MapError::OutOfMemory)?;
            // SAFETY: the new frame is unused.
            unsafe { copy_frame(entry.target(), page) };
            *copied_entry = entry.with_target(page);
        }
        Ok(copy)
    }

    /// The entry that maps the user page at `address`.
    fn user_entry(&self, address: VirtAddr) -> Option<Entry<Pt>> {
        let table = self.pml4().table(address)?.table(address)?.table(address)?;
        Some(table.entry(address)).filter(|entry| entry.contains(USER_PAGE))
    }

    fn user_entry_mut(&mut self, address: VirtAddr) -> Option<&mut Entry<Pt>> {
        let table = self
            .pml4_mut()
            .table_mut(address)?
            .table_mut(address)?
            .table_mut(address)?;
        Some(table.entry_mut(address)).filter(|entry| entry.contains(USER_PAGE))
    }

    /// The unused entry for a user page at `address`, adding tables as needed.
    fn empty_entry(&mut self, address: VirtAddr) -> Result<&mut Entry<Pt>, MapError> {
        const USER_TABLE: EntryFlags = USER_PAGE.with(EntryFlags::WRITABLE);

        if address >= USER_SPACE_END {
            return Err(MapError::OutsideUserSpace);
        }
        let entry = self
            .pml4_mut()
            .table_or_new(address, USER_TABLE)?
            .table_or_new(address, USER_TABLE)?
            .table_or_new(address, USER_TABLE)?
            .entry_mut(address);
        if entry.is_present() {
            return Err(MapError::AlreadyMapped);
        }
        Ok(entry)
    }

    /// The top-level entries that this process does not share with the kernel.
    fn user_slots(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pml4>)> {
        // SAFETY: the kernel's table is never changed or freed.
        let kernel_pml4 = unsafe { PageTable::<Pml4>::at(kernel_cr3()) };
        self.pml4()
            .entries_from(VirtAddr::new(0))
            .filter(|(start, entry)| entry.is_present() && !kernel_pml4.entry(*start).is_present())
    }

    /// The entries that lead to a page directory of this process.
    fn user_directories(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pdpt>)> {
        // SAFETY: the borrow of the address space keeps its tables in place.
        self.user_slots()
            .flat_map(|slot| unsafe { entries_below(slot) })
    }

    /// The entries that lead to a bottom level table of this process.
    fn user_tables(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pd>)> {
        // SAFETY: as for the directories.
        self.user_directories()
            .flat_map(|entry| unsafe { entries_below(entry) })
    }

    fn user_pages(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pt>)> {
        // SAFETY: as for the directories.
        self.user_tables()
            .flat_map(|entry| unsafe { entries_below(entry) })
    }

    const fn pml4(&self) -> &PageTable<Pml4> {
        // SAFETY: the address space owns the table, and is borrowed.
        unsafe { PageTable::at(self.cr3) }
    }

    const fn pml4_mut(&mut self) -> &mut PageTable<Pml4> {
        // SAFETY: the address space owns the table, and is borrowed mutably.
        unsafe { PageTable::at_mut(self.cr3) }
    }
}

impl Drop for AddressSpace {
    /// Frees the pages first and then the tables from the bottom up, because
    /// finding a frame takes the tables above it.
    fn drop(&mut self) {
        let frames = targets(self.user_pages())
            .chain(targets(self.user_tables()))
            .chain(targets(self.user_directories()))
            .chain(targets(self.user_slots()))
            .chain(once(self.cr3));
        for frame in frames {
            // SAFETY: only this address space maps the frame. The scheduler and
            // exec load other tables before they drop one.
            unsafe { frame::dealloc_frame(frame) };
        }
    }
}

/// The frame that each entry points at.
fn targets<L: Level>(
    entries: impl Iterator<Item = (VirtAddr, Entry<L>)>,
) -> impl Iterator<Item = PhysAddr> {
    entries.map(|(_, entry)| entry.target())
}

/// Copy the contents of one frame to another.
///
/// # Safety
/// Nothing else may use the target frame.
const unsafe fn copy_frame(source: PhysAddr, target: PhysAddr) {
    let source = phys_to_virt(source).as_ptr::<u8>();
    let target = phys_to_virt(target).as_mut_ptr::<u8>();
    // SAFETY: the direct map covers both frames, and they are different.
    unsafe { ptr::copy_nonoverlapping(source, target, PAGE_SIZE) };
}

/// Forget the cached translation of `address`.
fn flush_tlb_entry(address: VirtAddr) {
    // SAFETY: this only drops a cached copy of the page table entry.
    unsafe { asm!("invlpg [{}]", in(reg) address.as_u64(), options(nostack, preserves_flags)) };
}

/// Use the kernel's own top-level table from here on. It has the mappings that
/// UEFI set up, and a direct map of the memory up to `INITIAL_MAP_END`.
///
/// # Safety
/// UEFI's page tables must be in use, and there must be no tasks yet.
pub unsafe fn add_direct_map() {
    let firmware_table = ptr::with_exposed_provenance(current_cr3().as_u64() as usize);
    // SAFETY: UEFI maps its tables where they are physically, and nothing uses
    // the kernel's before the first task.
    unsafe { ptr::copy_nonoverlapping(firmware_table, KERNEL_TABLE.0.get(), 1) };
    // SAFETY: as above.
    let direct_map = unsafe { &mut *DIRECT_MAP_TABLE.0.get() };
    for start in gibibytes(PhysAddr::new(0), INITIAL_MAP_END) {
        *direct_map.entry_mut(phys_to_virt(start)) = Entry::new(start, DIRECT_MAP);
    }
    // SAFETY: as above.
    let pml4 = unsafe { &mut *KERNEL_TABLE.0.get() };
    *pml4.entry_mut(DIRECT_MAP_START) = Entry::new(DIRECT_MAP_TABLE.address(), KERNEL_TABLES);

    // SAFETY: the table keeps every mapping in use, and is never freed.
    unsafe { load_page_tables(kernel_cr3()) };
}

/// Drop the mappings that UEFI set up, except for those of the kernel's image.
///
/// # Safety
/// Nothing may use those mappings, not even for the current stack, and there
/// must be no tasks yet.
pub unsafe fn keep_only_image(image: &MemoryRegion) -> Result<(), MapError> {
    let mut image_map = PageTable::<Pml4>::EMPTY;
    for page in pages(same_address(image.start), same_address(image.end())) {
        let entry = image_map
            .table_or_new(page, KERNEL_TABLES)?
            .table_or_new(page, KERNEL_TABLES)?
            .table_or_new(page, KERNEL_TABLES)?
            .entry_mut(page);
        *entry = Entry::new(PhysAddr::new(page.as_u64()), KERNEL_TABLES);
    }

    // SAFETY: nothing else uses the table before the first task.
    let pml4 = unsafe { PageTable::<Pml4>::at_mut(kernel_cr3()) };
    for (start, entry) in lower_half(&image_map) {
        *pml4.entry_mut(start) = entry;
    }
    // SAFETY: the table is in use already. This makes the CPU forget what it
    // knows of the old mappings.
    unsafe { load_page_tables(kernel_cr3()) };
    Ok(())
}

/// Where the kernel's image is mapped, which is where it is physically.
const fn same_address(address: PhysAddr) -> VirtAddr {
    VirtAddr::new(address.as_u64())
}

/// The top-level entries of the half that is for programs, and in which the
/// kernel has only its image.
fn lower_half(table: &PageTable<Pml4>) -> impl Iterator<Item = (VirtAddr, Entry<Pml4>)> {
    table
        .entries_from(VirtAddr::new(0))
        .take_while(|(start, _)| *start < USER_SPACE_END)
}

/// Make the direct map go on to `end`, if it does not reach that far.
///
/// # Safety
/// There must be no tasks yet, because they would not get the new part.
pub unsafe fn extend_direct_map(end: PhysAddr) -> Result<(), MapError> {
    // SAFETY: nothing else uses the table before the first task.
    let pml4 = unsafe { PageTable::<Pml4>::at_mut(kernel_cr3()) };
    for start in gibibytes(INITIAL_MAP_END, end) {
        let address = phys_to_virt(start);
        let table = pml4.table_or_new(address, KERNEL_TABLES)?;
        *table.entry_mut(address) = Entry::new(start, DIRECT_MAP);
    }
    Ok(())
}

fn gibibytes(start: PhysAddr, end: PhysAddr) -> impl Iterator<Item = PhysAddr> {
    const GIB: usize = 1 << 30;
    (start.as_u64()..end.as_u64())
        .step_by(GIB)
        .map(PhysAddr::new)
}
