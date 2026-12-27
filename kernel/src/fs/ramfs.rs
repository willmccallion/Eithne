//! The file system in memory.

use alloc::vec::Vec;

use abi::{DirEntry, Errno, Stat};
use kernel_core::file_system::{FileSystem, NodeId, NodeKind};
use kernel_core::ram_tree::RamTree;

use crate::sync::IrqSpinlock;

pub struct RamFs {
    tree: IrqSpinlock<RamTree>,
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

    fn write_at(&self, node: NodeId, offset: u64, source: &[u8]) -> Result<usize, Errno> {
        self.tree.lock().write_at(node, offset, source)
    }

    fn truncate(&self, node: NodeId) -> Result<(), Errno> {
        self.tree.lock().truncate(node)
    }

    fn create(&self, directory: NodeId, name: &str, kind: NodeKind) -> Result<NodeId, Errno> {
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
