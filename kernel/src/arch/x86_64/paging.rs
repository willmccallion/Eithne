//! Address spaces: the kernel's own mappings and those of each process.
//!
//! The kernel maps all physical memory in the upper half. Its own image and what
//! is left of the firmware are also mapped in place, which is where they are
//! physically. Every process shares that, and keeps its own memory in top-level
//! slots that are left empty.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::ptr;

use abi::Errno;

use super::page_table::{Entry, EntryFlags, Level, Node, PageTable, Pdpt, Pml4, Pt, Visit};
use crate::mm::addr::{MemoryRegion, PAGE_SIZE, PhysAddr, VirtAddr, pages, phys_to_virt};
use crate::mm::frame;
use crate::mm::layout::{DIRECT_MAP_START, USER_SPACE_END};

/// The flags of entries that lead to a program's tables.
const USER_TABLES: EntryFlags = KERNEL_TABLES.with(EntryFlags::USER);

/// What may be done with a page besides reading it.
#[derive(Debug, Clone, Copy)]
pub struct PagePermissions {
    pub writable: bool,
    pub executable: bool,
}

/// Memory that the kernel uses where it is physically.
pub struct InPlace {
    pub region: MemoryRegion,
    pub permissions: PagePermissions,
}

impl PagePermissions {
    pub const READ_WRITE: Self = Self {
        writable: true,
        executable: false,
    };

    /// The flags of a page that a program gets once it uses it.
    const fn user_flags(self) -> EntryFlags {
        self.add_to(EntryFlags::USER, EntryFlags::MAY_WRITE)
    }

    /// The flags of a page of the kernel.
    const fn kernel_flags(self) -> EntryFlags {
        self.add_to(EntryFlags::PRESENT, EntryFlags::WRITABLE)
    }

    const fn add_to(self, mut flags: EntryFlags, if_writable: EntryFlags) -> EntryFlags {
        if self.writable {
            flags = flags.with(if_writable);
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

/// The top-level page table in use.
pub fn current_cr3() -> PhysAddr {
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

/// The memory of one process. Dropping it frees every page that no other
/// process shares.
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

    /// How many pages have memory, which includes those that are shared.
    pub fn page_count(&self) -> usize {
        let mut count = 0;
        let _ = self.walk(&mut |node| {
            if let Node::Page(_, entry) = node {
                count += usize::from(entry.is_present());
            }
            Ok(())
        });
        count
    }

    /// Promise a page of zeroes at `address`. It takes up memory only once the
    /// program or the kernel uses it.
    pub fn reserve_page(
        &mut self,
        address: VirtAddr,
        permissions: PagePermissions,
    ) -> Result<(), MapError> {
        *self.empty_entry(address)? = Entry::new(PhysAddr::new(0), permissions.user_flags());
        Ok(())
    }

    /// Copy `source` to user pages from `start` on, even to those that the
    /// program itself may only read.
    pub fn write(&mut self, start: VirtAddr, source: &[u8]) -> Result<(), MapError> {
        let mut address = start;
        let mut rest = source;
        while !rest.is_empty() {
            let offset = address.offset_in_page();
            let page = self.own_page(address, EntryFlags::USER)?;
            let target = phys_to_virt(page).offset(offset as u64).as_mut_ptr();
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
        let old_entry = *entry;
        entry.clear();
        if old_entry.is_present() {
            flush_tlb_entry(address);
            // SAFETY: this address space was an owner of the page until now.
            unsafe { frame::release_frame(old_entry.target()) };
        }
    }

    /// The frame behind the user page that covers `address`, which gets its
    /// memory now if it has none yet.
    pub fn page_to_read(&mut self, address: VirtAddr) -> Result<PhysAddr, MapError> {
        let entry = self.user_entry_mut(address).ok_or(MapError::NotMapped)?;
        with_memory(entry)
    }

    /// The same as `page_to_read` for a page that the program may write to. If
    /// the page is shared, this address space gets a copy of its own.
    pub fn page_to_write(&mut self, address: VirtAddr) -> Result<PhysAddr, MapError> {
        self.own_page(address, EntryFlags::MAY_WRITE)
    }

    /// The frame behind the user page that covers `address`, which has all of
    /// `flags`. No other address space uses the frame from here on.
    fn own_page(&mut self, address: VirtAddr, flags: EntryFlags) -> Result<PhysAddr, MapError> {
        let entry = self
            .user_entry_mut(address)
            .filter(|entry| entry.contains(flags))
            .ok_or(MapError::NotMapped)?;
        let page = with_own_memory(entry)?;
        flush_tlb_entry(address);
        Ok(page)
    }

    /// A new address space with the same contents. The two share each page
    /// until one of them writes to it.
    pub fn duplicate(&mut self) -> Result<Self, MapError> {
        let mut copy = Self::new()?;
        self.walk(&mut |node| {
            let Node::Page(address, entry) = node else {
                return Ok(());
            };
            let copied_entry = copy.empty_entry(address)?;
            if entry.is_present() {
                frame::share_frame(entry.target()).ok_or(MapError::OutOfMemory)?;
            }
            *copied_entry = entry.without(EntryFlags::WRITABLE);
            Ok(())
        })?;
        copy.walk(&mut |node| {
            if let Node::Page(address, _) = node {
                self.notice_writes(address);
            }
            Ok(())
        })?;
        Ok(copy)
    }

    /// Make the CPU report the next write to the user page at `address`.
    fn notice_writes(&mut self, address: VirtAddr) {
        if let Some(entry) = self.user_entry_mut(address) {
            *entry = entry.without(EntryFlags::WRITABLE);
            flush_tlb_entry(address);
        }
    }

    /// The entry of the user page at `address`, if there is one.
    fn user_entry_mut(&mut self, address: VirtAddr) -> Option<&mut Entry<Pt>> {
        self.pml4_mut()
            .page_entry_mut(address)
            .filter(|entry| entry.contains(EntryFlags::USER))
    }

    /// The unused entry for a user page at `address`, adding tables as needed.
    fn empty_entry(&mut self, address: VirtAddr) -> Result<&mut Entry<Pt>, MapError> {
        if address >= USER_SPACE_END {
            return Err(MapError::OutsideUserSpace);
        }
        let entry = self.pml4_mut().page_entry_or_new(address, USER_TABLES)?;
        if entry.is_used() {
            return Err(MapError::AlreadyMapped);
        }
        Ok(entry)
    }

    /// The top-level entries that this process does not share with the kernel.
    fn user_slots(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pml4>)> {
        // SAFETY: the kernel's top-level table is never freed, and stays as it
        // is once there are processes.
        let kernel_pml4 = unsafe { PageTable::<Pml4>::at(kernel_cr3()) };
        self.pml4()
            .entries_from(VirtAddr::new(0))
            .filter(|(start, entry)| entry.is_present() && !kernel_pml4.entry(*start).is_present())
    }

    /// Visit the pages of this process, and each table after all below it.
    fn walk(&self, visit: &mut Visit<'_>) -> Result<(), MapError> {
        for (start, entry) in self.user_slots() {
            // SAFETY: the borrow of the address space keeps its tables as they
            // are, except for what `visit` frees when it is dropped.
            unsafe { Pml4::walk(entry, start, visit) }?;
        }
        Ok(())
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
    fn drop(&mut self) {
        let _ = self.walk(&mut |node| {
            let frame = match node {
                Node::Page(_, entry) if !entry.is_present() => return Ok(()),
                Node::Page(_, entry) => entry.target(),
                Node::Table(table) => table,
            };
            // SAFETY: this address space is an owner of the frame. The scheduler
            // and exec load other tables before they drop one.
            unsafe { frame::release_frame(frame) };
            Ok(())
        });
        // SAFETY: as above.
        unsafe { frame::release_frame(self.cr3) };
    }
}

/// The frame behind the page of `entry`, which gets one if it has none yet.
fn with_memory(entry: &mut Entry<Pt>) -> Result<PhysAddr, MapError> {
    if !entry.is_present() {
        let page = frame::alloc_zeroed_frame().ok_or(MapError::OutOfMemory)?;
        *entry = entry.with_own_page(page);
    }
    Ok(entry.target())
}

/// The same as `with_memory`, but the page gets a frame of its own if it shares
/// one.
fn with_own_memory(entry: &mut Entry<Pt>) -> Result<PhysAddr, MapError> {
    let page = with_memory(entry)?;
    if !frame::is_shared(page) {
        *entry = entry.with_own_page(page);
        return Ok(page);
    }
    let copy = frame::alloc_frame().ok_or(MapError::OutOfMemory)?;
    // SAFETY: the new frame is unused.
    unsafe { copy_frame(page, copy) };
    *entry = entry.with_own_page(copy);
    // SAFETY: the entry was what made this address space an owner.
    unsafe { frame::release_frame(page) };
    Ok(copy)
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

/// Replace the mappings that UEFI set up by those of `parts`, which include the
/// kernel's image.
///
/// # Safety
/// Nothing may use the other mappings, not even for the current stack, and
/// there must be no tasks yet. The permissions must be enough for the kernel.
pub unsafe fn keep_only_in_place(parts: impl Iterator<Item = InPlace>) -> Result<(), MapError> {
    // The CPU needs the old mappings until the new ones are complete.
    let new_table = frame::alloc_zeroed_frame().ok_or(MapError::OutOfMemory)?;
    // SAFETY: a table of zeroes is valid, and nothing else uses the frame.
    let new_pml4 = unsafe { PageTable::<Pml4>::at_mut(new_table) };
    for part in parts {
        map_in_place(new_pml4, &part)?;
    }

    // SAFETY: nothing else uses the table before the first task.
    let pml4 = unsafe { PageTable::<Pml4>::at_mut(kernel_cr3()) };
    for (start, entry) in lower_half(new_pml4) {
        *pml4.entry_mut(start) = entry;
    }
    // SAFETY: the table is in use already. This makes the CPU forget what it
    // knows of the old mappings.
    unsafe { load_page_tables(kernel_cr3()) };
    // SAFETY: the entries are copied, so nothing uses this table any more.
    unsafe { frame::release_frame(new_table) };
    respect_read_only_pages();
    Ok(())
}

fn map_in_place(pml4: &mut PageTable<Pml4>, part: &InPlace) -> Result<(), MapError> {
    let InPlace {
        region,
        permissions,
    } = part;
    for page in pages(same_address(region.start), same_address(region.end())) {
        *pml4.page_entry_or_new(page, KERNEL_TABLES)? =
            Entry::new(PhysAddr::new(page.as_u64()), permissions.kernel_flags());
    }
    Ok(())
}

/// Make the CPU refuse to write to read-only pages in the kernel too.
fn respect_read_only_pages() {
    const WRITE_PROTECT: u64 = 1 << 16;
    // SAFETY: the kernel writes only to pages that allow it.
    unsafe {
        asm!(
            "mov {cr0}, cr0",
            "or {cr0}, {WRITE_PROTECT}",
            "mov cr0, {cr0}",
            cr0 = out(reg) _,
            WRITE_PROTECT = const WRITE_PROTECT,
            options(nostack),
        );
    }
}

const fn same_address(address: PhysAddr) -> VirtAddr {
    VirtAddr::new(address.as_u64())
}

/// The top-level entries of the half that is for programs, and in which the
/// kernel has only what is mapped in place.
fn lower_half(table: &PageTable<Pml4>) -> impl Iterator<Item = (VirtAddr, Entry<Pml4>)> {
    table
        .entries_from(VirtAddr::new(0))
        .take_while(|(start, _)| *start < USER_SPACE_END)
}

/// Give the kernel a new page at `address`, in every address space.
///
/// # Safety
/// The address must be from `KERNEL_STACKS_START` on, and have no page yet.
/// Nothing else may add or remove pages there meanwhile, and there must be no
/// address spaces before the first page, because they copy what leads there.
pub unsafe fn add_kernel_page(address: VirtAddr) -> Result<(), MapError> {
    // SAFETY: the caller guarantees that nothing else changes these tables.
    let pml4 = unsafe { PageTable::<Pml4>::at_mut(kernel_cr3()) };
    let entry = pml4.page_entry_or_new(address, KERNEL_TABLES)?;
    let page = frame::alloc_frame().ok_or(MapError::OutOfMemory)?;
    *entry = Entry::new(page, PagePermissions::READ_WRITE.kernel_flags());
    Ok(())
}

/// Take back a page from `add_kernel_page`, if there is one at `address`.
///
/// # Safety
/// Nothing may use the page any more, or add or remove others meanwhile.
pub unsafe fn remove_kernel_page(address: VirtAddr) {
    // SAFETY: the caller guarantees that nothing else changes these tables.
    let pml4 = unsafe { PageTable::<Pml4>::at_mut(kernel_cr3()) };
    let entry = pml4.page_entry_mut(address);
    if let Some(entry) = entry.filter(|entry| entry.is_present()) {
        let page = entry.target();
        entry.clear();
        flush_tlb_entry(address);
        // SAFETY: only this entry led to the page, and nothing uses it.
        unsafe { frame::release_frame(page) };
    }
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
