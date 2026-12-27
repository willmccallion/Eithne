//! Address spaces: the kernel's own mappings and those of each process.
//!
//! The kernel's mappings are the ones UEFI set up plus a direct map of all
//! physical memory. Every process shares them, and keeps its own memory in
//! top-level slots that they leave empty.

use core::arch::asm;
use core::ptr;

use abi::Errno;

use super::page_table::{Entry, EntryFlags, Level, PageTable, Pml4, Pt, entries_below};
use crate::mm::addr::{PAGE_SIZE, PhysAddr, VirtAddr, phys_to_virt};
use crate::mm::frame;
use crate::mm::layout::{KERNEL_VIRT_BASE, USER_SPACE_END};
use crate::println;
use crate::sync::Once;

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

/// The top-level table that holds only the kernel's mappings.
static KERNEL_CR3: Once<PhysAddr> = Once::new();

/// Keep the current page tables as the kernel's own.
///
/// Must be called once, after `init_higher_half` and before the first process.
pub fn save_boot_mappings() {
    let _ = KERNEL_CR3.call_once(current_cr3);
}

/// The top-level page table with only the kernel's mappings, which the idle
/// loop runs on.
#[allow(clippy::expect_used)] // Boot-time invariant: save_boot_mappings() comes before any task.
pub fn kernel_cr3() -> PhysAddr {
    *KERNEL_CR3.get().expect("save_boot_mappings() not called")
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
        self.pml4()
            .entries_from(VirtAddr::new(0))
            .take_while(|(start, _)| *start < USER_SPACE_END)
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

    fn user_pages(&self) -> impl Iterator<Item = (VirtAddr, Entry<Pt>)> {
        // SAFETY: the borrow of the address space keeps its tables in place.
        self.user_slots()
            .flat_map(|slot| unsafe { entries_below(slot) })
            .flat_map(|entry| unsafe { entries_below(entry) })
            .flat_map(|entry| unsafe { entries_below(entry) })
    }

    fn pml4(&self) -> &PageTable<Pml4> {
        // SAFETY: the address space owns the table, and is borrowed.
        unsafe { PageTable::at(self.cr3) }
    }

    fn pml4_mut(&mut self) -> &mut PageTable<Pml4> {
        // SAFETY: the address space owns the table, and is borrowed mutably.
        unsafe { PageTable::at_mut(self.cr3) }
    }
}

impl Drop for AddressSpace {
    /// Frees the pages first and then the tables from the bottom up, so that
    /// each step can still read the tables above.
    fn drop(&mut self) {
        // SAFETY: only this address space maps the frames. The scheduler and
        // exec load other tables before they drop one.
        unsafe {
            free_targets(self.user_pages());
            free_targets(
                self.user_slots()
                    .flat_map(|slot| entries_below(slot))
                    .flat_map(|entry| entries_below(entry)),
            );
            free_targets(self.user_slots().flat_map(|slot| entries_below(slot)));
            free_targets(self.user_slots());
            frame::dealloc_frame(self.cr3);
        }
    }
}

/// Free the frame that each entry points at.
///
/// # Safety
/// The frames must have come from `alloc_frame`, with nothing using them.
unsafe fn free_targets<L: Level>(entries: impl Iterator<Item = (VirtAddr, Entry<L>)>) {
    for (_, entry) in entries {
        // SAFETY: the caller guarantees the same.
        unsafe { frame::dealloc_frame(entry.target()) };
    }
}

/// Copy the contents of one frame to another.
///
/// # Safety
/// Nothing else may use the target frame.
unsafe fn copy_frame(source: PhysAddr, target: PhysAddr) {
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

/// Map all physical memory below `max_phys` at `KERNEL_VIRT_BASE` as well,
/// keeping the mappings that UEFI set up.
#[allow(clippy::expect_used)] // Nothing can run without the direct map.
pub fn init_higher_half(max_phys: u64) {
    const GIB: u64 = 1 << 30;
    const KERNEL_TABLE: EntryFlags = EntryFlags::PRESENT.with(EntryFlags::WRITABLE);
    const DIRECT_MAP: EntryFlags = KERNEL_TABLE
        .with(EntryFlags::HUGE)
        .with(EntryFlags::GLOBAL)
        .with(EntryFlags::NO_EXECUTE);

    let cr3 = frame::alloc_frame().expect("no memory for the kernel's page table");
    // SAFETY: the new frame is unused, and nothing else refers to it yet.
    let pml4 = unsafe {
        copy_frame(current_cr3(), cr3);
        PageTable::<Pml4>::at_mut(cr3)
    };

    let gib_count = max_phys.div_ceil(GIB);
    for start in (0..gib_count).map(|index| index * GIB) {
        let address = VirtAddr::new(KERNEL_VIRT_BASE + start);
        let pdpt = pml4
            .table_or_new(address, KERNEL_TABLE)
            .expect("no memory for the direct map");
        *pdpt.entry_mut(address) = Entry::new(PhysAddr::new(start), DIRECT_MAP);
    }

    // SAFETY: the table keeps every mapping in use, and is never freed.
    unsafe { load_page_tables(cr3) };
    println!("[paging] direct map of {gib_count} GiB at {KERNEL_VIRT_BASE:#x}");
}
