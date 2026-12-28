//! The x86_64 page table format: a tree of 512-entry tables, four levels deep.
//!
//! Each level is a type, so an entry can only lead to the level below its own.

use core::marker::PhantomData;

use super::paging::MapError;
use crate::mm::addr::{PAGE_SIZE, PhysAddr, VirtAddr, phys_to_virt};
use crate::mm::frame;

const ENTRY_COUNT: usize = 512;

/// The top level, which CR3 points at.
#[derive(Clone, Copy)]
pub enum Pml4 {}

/// The second level. An entry covers 1 GiB.
#[derive(Clone, Copy)]
pub enum Pdpt {}

/// The third level. An entry covers 2 MiB.
#[derive(Clone, Copy)]
pub enum Pd {}

/// The bottom level. An entry maps one page.
#[derive(Clone, Copy)]
pub enum Pt {}

/// A level of the tree.
pub trait Level: Copy + 'static {
    /// The lowest address bit that selects an entry at this level.
    const INDEX_SHIFT: u32;

    /// Visit what `entry` leads to, which covers memory from `start`. A table
    /// comes after everything below it, so that `visit` can free it.
    ///
    /// # Safety
    /// The entry must come from a valid tree. Nothing else may change that
    /// during the walk.
    unsafe fn walk(
        entry: Entry<Self>,
        start: VirtAddr,
        visit: &mut Visit<'_>,
    ) -> Result<(), MapError>;
}

/// A level whose entries can point at another table.
pub trait ParentLevel: Level {
    /// The level those tables belong to.
    type Below: Level;
}

macro_rules! impl_level_with_tables_below {
    ($level:ty, $index_shift:literal) => {
        impl Level for $level {
            const INDEX_SHIFT: u32 = $index_shift;

            unsafe fn walk(
                entry: Entry<Self>,
                start: VirtAddr,
                visit: &mut Visit<'_>,
            ) -> Result<(), MapError> {
                // SAFETY: the caller guarantees the same.
                unsafe { walk_table(entry, start, visit) }
            }
        }
    };
}
impl_level_with_tables_below!(Pml4, 39);
impl_level_with_tables_below!(Pdpt, 30);
impl_level_with_tables_below!(Pd, 21);

impl Level for Pt {
    const INDEX_SHIFT: u32 = 12;

    unsafe fn walk(
        entry: Entry<Self>,
        start: VirtAddr,
        visit: &mut Visit<'_>,
    ) -> Result<(), MapError> {
        visit(Node::Page(start, entry))
    }
}

impl ParentLevel for Pml4 {
    type Below = Pdpt;
}
impl ParentLevel for Pdpt {
    type Below = Pd;
}
impl ParentLevel for Pd {
    type Below = Pt;
}

/// Attribute bits of an entry.
#[derive(Clone, Copy)]
pub struct EntryFlags(u64);

impl EntryFlags {
    pub const PRESENT: Self = Self(1 << 0);
    pub const WRITABLE: Self = Self(1 << 1);
    pub const USER: Self = Self(1 << 2);
    /// Maps memory directly from a level above the bottom one.
    pub const HUGE: Self = Self(1 << 7);
    /// Stays in the TLB when CR3 is reloaded.
    pub const GLOBAL: Self = Self(1 << 8);
    /// The program may write to the page, though `WRITABLE` is missing as long
    /// as the page is shared. The CPU ignores this bit.
    pub const MAY_WRITE: Self = Self(1 << 9);
    /// Needs EFER.NXE, which UEFI sets.
    pub const NO_EXECUTE: Self = Self(1 << 63);

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// One slot of a table at level `L`.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Entry<L> {
    bits: u64,
    level: PhantomData<L>,
}

impl<L: Level> Entry<L> {
    const ADDRESS_MASK: u64 = 0x000F_FFFF_FFFF_F000;

    const EMPTY: Self = Self {
        bits: 0,
        level: PhantomData,
    };

    pub const fn new(target: PhysAddr, flags: EntryFlags) -> Self {
        Self {
            bits: target.as_u64() & Self::ADDRESS_MASK | flags.0,
            level: PhantomData,
        }
    }

    /// Whether the entry says anything, even if the CPU cannot use it.
    pub const fn is_used(self) -> bool {
        self.bits != 0
    }

    pub const fn is_present(self) -> bool {
        self.contains(EntryFlags::PRESENT)
    }

    pub const fn contains(self, flags: EntryFlags) -> bool {
        self.bits & flags.0 == flags.0
    }

    /// The table or page that the entry points at.
    pub const fn target(self) -> PhysAddr {
        PhysAddr::new(self.bits & Self::ADDRESS_MASK)
    }

    pub const fn clear(&mut self) {
        *self = Self::EMPTY;
    }

    pub const fn without(self, flags: EntryFlags) -> Self {
        Self {
            bits: self.bits & !flags.0,
            level: PhantomData,
        }
    }
}

impl Entry<Pt> {
    /// An entry for the same address that leads to `page`, which is not shared.
    pub const fn with_own_page(self, page: PhysAddr) -> Self {
        let present = self.bits & !Self::ADDRESS_MASK | EntryFlags::PRESENT.0;
        let flags = if self.contains(EntryFlags::MAY_WRITE) {
            present | EntryFlags::WRITABLE.0
        } else {
            present
        };
        Self::new(page, EntryFlags(flags))
    }
}

impl<L: ParentLevel> Entry<L> {
    /// Whether the entry points at a table rather than nothing or a huge page.
    const fn has_table(self) -> bool {
        self.is_present() && !self.contains(EntryFlags::HUGE)
    }

    /// The table that the entry points at, if it points at one.
    ///
    /// # Safety
    /// The tree that the entry comes from must outlive `'a`.
    unsafe fn table<'a>(self) -> Option<&'a PageTable<L::Below>> {
        // SAFETY: an entry of a valid tree points at a table one level down.
        self.has_table()
            .then(|| unsafe { PageTable::at(self.target()) })
    }
}

/// A table at level `L`. It fills one frame.
#[repr(C, align(4096))]
pub struct PageTable<L> {
    entries: [Entry<L>; ENTRY_COUNT],
}

const _: () = assert!(size_of::<PageTable<Pml4>>() == PAGE_SIZE);

impl<L: Level> PageTable<L> {
    pub const EMPTY: Self = Self {
        entries: [Entry::EMPTY; ENTRY_COUNT],
    };

    /// The table in `frame`.
    ///
    /// # Safety
    /// The frame must hold a table of this level, whose entries lead to valid
    /// tables, and nothing may change it during `'a`.
    pub const unsafe fn at<'a>(frame: PhysAddr) -> &'a Self {
        // SAFETY: the direct map covers every frame.
        unsafe { &*phys_to_virt(frame).as_ptr() }
    }

    /// The table in `frame`, to change it.
    ///
    /// # Safety
    /// As for `at`, and nothing else may read the table during `'a`.
    pub const unsafe fn at_mut<'a>(frame: PhysAddr) -> &'a mut Self {
        // SAFETY: the direct map covers every frame.
        unsafe { &mut *phys_to_virt(frame).as_mut_ptr() }
    }

    const fn index_of(address: VirtAddr) -> usize {
        (address.as_u64() >> L::INDEX_SHIFT) as usize % ENTRY_COUNT
    }

    /// The entry that covers `address`.
    pub const fn entry(&self, address: VirtAddr) -> Entry<L> {
        self.entries[Self::index_of(address)]
    }

    /// The entry that covers `address`, to change it.
    pub const fn entry_mut(&mut self, address: VirtAddr) -> &mut Entry<L> {
        &mut self.entries[Self::index_of(address)]
    }

    /// Every entry, with the first address it covers, for a table that itself
    /// covers memory from `start`.
    pub fn entries_from(&self, start: VirtAddr) -> impl Iterator<Item = (VirtAddr, Entry<L>)> {
        self.entries
            .iter()
            .enumerate()
            .map(move |(index, &entry)| (start.offset((index as u64) << L::INDEX_SHIFT), entry))
    }
}

impl<L: ParentLevel> PageTable<L> {
    /// The table one level down that covers `address`, if there is one.
    pub fn table_mut(&mut self, address: VirtAddr) -> Option<&mut PageTable<L::Below>> {
        let entry = self.entry_mut(address);
        // SAFETY: this table is borrowed mutably, and it alone leads there.
        entry
            .has_table()
            .then(|| unsafe { PageTable::at_mut(entry.target()) })
    }

    /// The table one level down that covers `address`, which is added if there
    /// is none. One that is already there must have all of `flags`.
    pub fn table_or_new(
        &mut self,
        address: VirtAddr,
        flags: EntryFlags,
    ) -> Result<&mut PageTable<L::Below>, MapError> {
        let entry = self.entry_mut(address);
        if !entry.is_present() {
            let table = frame::alloc_zeroed_frame().ok_or(MapError::OutOfMemory)?;
            *entry = Entry::new(table, flags);
        } else if !entry.contains(flags) {
            return Err(MapError::AlreadyMapped);
        }
        self.table_mut(address).ok_or(MapError::AlreadyMapped)
    }
}

impl PageTable<Pml4> {
    /// The entry of the page at `address`, if there are tables down to it.
    pub fn page_entry_mut(&mut self, address: VirtAddr) -> Option<&mut Entry<Pt>> {
        let table = self
            .table_mut(address)?
            .table_mut(address)?
            .table_mut(address)?;
        Some(table.entry_mut(address))
    }

    /// The entry of the page at `address`. The tables down to it are added as
    /// needed, and have all of `flags`.
    pub fn page_entry_or_new(
        &mut self,
        address: VirtAddr,
        flags: EntryFlags,
    ) -> Result<&mut Entry<Pt>, MapError> {
        let table = self
            .table_or_new(address, flags)?
            .table_or_new(address, flags)?
            .table_or_new(address, flags)?;
        Ok(table.entry_mut(address))
    }
}

/// Something that a tree consists of.
pub enum Node {
    /// The entry of a page, with the address that it is for.
    Page(VirtAddr, Entry<Pt>),
    /// The frame of a table.
    Table(PhysAddr),
}

/// What to do with a part of a tree. An error ends the walk.
pub type Visit<'a> = dyn FnMut(Node) -> Result<(), MapError> + 'a;

/// Visit the table that `entry` leads to, and first all that is below it.
///
/// # Safety
/// As for `Level::walk`.
unsafe fn walk_table<L: ParentLevel>(
    entry: Entry<L>,
    start: VirtAddr,
    visit: &mut Visit<'_>,
) -> Result<(), MapError> {
    // SAFETY: the table is in place until `visit` gets it.
    let Some(table) = (unsafe { entry.table() }) else {
        return Ok(());
    };
    for (start, entry) in table.entries_from(start) {
        if entry.is_used() {
            // SAFETY: the entry is in the same tree.
            unsafe { L::Below::walk(entry, start, visit) }?;
        }
    }
    visit(Node::Table(entry.target()))
}
