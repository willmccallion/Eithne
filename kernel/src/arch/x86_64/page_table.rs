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
}

/// A level whose entries can point at another table.
pub trait ParentLevel: Level {
    /// The level those tables belong to.
    type Below: Level;
}

impl Level for Pml4 {
    const INDEX_SHIFT: u32 = 39;
}
impl Level for Pdpt {
    const INDEX_SHIFT: u32 = 30;
}
impl Level for Pd {
    const INDEX_SHIFT: u32 = 21;
}
impl Level for Pt {
    const INDEX_SHIFT: u32 = 12;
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

    /// The same permissions for a different page.
    pub const fn with_target(self, target: PhysAddr) -> Self {
        Self {
            bits: target.as_u64() | self.bits & !Self::ADDRESS_MASK,
            level: PhantomData,
        }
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
    pub fn table(&self, address: VirtAddr) -> Option<&PageTable<L::Below>> {
        // SAFETY: the borrow of this table keeps the tree in place.
        unsafe { self.entry(address).table() }
    }

    /// The table one level down that covers `address`, to change it.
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

/// The entries in use one level below `entry`, which covers memory from `start`.
///
/// # Safety
/// The tree that the entry comes from must stay in place while the iterator is used.
pub unsafe fn entries_below<L: ParentLevel>(
    (start, entry): (VirtAddr, Entry<L>),
) -> impl Iterator<Item = (VirtAddr, Entry<L::Below>)> {
    // SAFETY: the caller guarantees the same.
    let table = unsafe { entry.table::<'static>() };
    table
        .into_iter()
        .flat_map(move |table| table.entries_from(start))
        .filter(|(_, entry)| entry.is_present())
}
