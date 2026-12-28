//! The file system in memory.

use alloc::vec::Vec;
use core::ops::Range;

use abi::{DirEntry, Errno, Stat};
use kernel_core::file_system::{FileSystem, NodeId, NodeKind, WriteStart};
use kernel_core::ram_tree::RamTree;

use crate::mm::addr::PAGE_SIZE;
use crate::mm::frame::free_page_count;
use crate::sync::IrqSpinlock;

/// How many pages files leave free. Programs can still start with that, such as
/// one that deletes files.
const RESERVED_PAGES: u64 = 256;

pub struct RamFs {
    tree: IrqSpinlock<RamTree>,
}

/// Fail if this many more bytes would take memory from the reserve.
fn expect_space_for(byte_count: u64) -> Result<(), Errno> {
    let needed = byte_count.div_ceil(PAGE_SIZE as u64);
    if free_page_count() as u64 >= needed.saturating_add(RESERVED_PAGES) {
        Ok(())
    } else {
        Err(Errno::NoSpace)
    }
}

impl RamFs {
    pub const fn new() -> Self {
        Self {
            tree: IrqSpinlock::new(RamTree::new()),
        }
    }
}

impl FileSystem for RamFs {
    fn root(&self) -> NodeId {
        RamTree::ROOT
    }

    fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        self.tree.lock().lookup(directory, name)
    }

    fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        self.tree.lock().stat(node)
    }

    fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        self.tree.lock().read_directory(directory)
    }

    fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        self.tree.lock().read_at(node, offset, target)
    }

    fn write(&self, node: NodeId, start: WriteStart, source: &[u8]) -> Result<Range<u64>, Errno> {
        let mut tree = self.tree.lock();
        let size = tree.stat(node)?.size;
        let offset = start.in_file_of(size);
        let growth = offset
            .saturating_add(source.len() as u64)
            .saturating_sub(size);
        if growth > 0 {
            expect_space_for(growth)?;
        }
        let length = tree.write_at(node, offset, source)?;
        Ok(offset..offset + length as u64)
    }

    fn truncate(&self, node: NodeId) -> Result<(), Errno> {
        self.tree.lock().truncate(node)
    }

    fn create(&self, directory: NodeId, name: &str, kind: NodeKind) -> Result<NodeId, Errno> {
        expect_space_for(name.len() as u64)?;
        self.tree.lock().create(directory, name, kind)
    }

    fn unlink(&self, directory: NodeId, name: &str) -> Result<(), Errno> {
        self.tree.lock().unlink(directory, name)
    }

    fn hold(&self, node: NodeId) -> Result<(), Errno> {
        self.tree.lock().hold(node)
    }

    fn release(&self, node: NodeId) {
        self.tree.lock().release(node);
    }
}
