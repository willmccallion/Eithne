//! Files and directories in memory.

use alloc::string::String;
use alloc::vec::Vec;

use abi::{DirEntry, Errno, FileType, NAME_MAX, Stat};

use crate::file_system::{NodeId, NodeKind};

/// A tree of files and directories.
///
/// Its methods work like those of the [`FileSystem`] trait.
///
/// [`FileSystem`]: crate::file_system::FileSystem
#[derive(Debug)]
pub struct RamTree {
    root: Node,
    /// Every other node, sorted by ID.
    nodes: Vec<Node>,
    next_id: NodeId,
}

#[derive(Debug)]
struct Node {
    id: NodeId,
    contents: Contents,
    /// Whether it is in a directory. No node is in more than one.
    is_linked: bool,
    hold_count: usize,
}

#[derive(Debug)]
enum Contents {
    File(Vec<u8>),
    /// Sorted by name.
    Directory(Vec<Entry>),
}

#[derive(Debug)]
struct Entry {
    name: String,
    node: NodeId,
}

impl RamTree {
    /// The directory that contains everything else.
    pub const ROOT: NodeId = NodeId(0);

    /// Only an empty root directory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            root: Node::new(Self::ROOT, NodeKind::Directory),
            nodes: Vec::new(),
            next_id: NodeId(1),
        }
    }

    /// Finds a name in a directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::NotADirectory`].
    pub fn lookup(&self, directory: NodeId, name: &str) -> Result<NodeId, Errno> {
        let entries = self.node(directory)?.entries()?;
        let index = find_entry(entries, name).map_err(|_| Errno::NotFound)?;
        Ok(entries[index].node)
    }

    /// Describes a node.
    ///
    /// # Errors
    /// [`Errno::NotFound`].
    pub fn stat(&self, node: NodeId) -> Result<Stat, Errno> {
        let node = self.node(node)?;
        let size = match &node.contents {
            Contents::File(bytes) => bytes.len(),
            Contents::Directory(_) => 0,
        };
        Ok(Stat::new(node.id.0, size as u64, node.file_type()))
    }

    /// Lists a directory, sorted by name.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::NotADirectory`].
    pub fn read_directory(&self, directory: NodeId) -> Result<Vec<DirEntry>, Errno> {
        let entries = self.node(directory)?.entries()?;
        let mut list = Vec::new();
        list.try_reserve_exact(entries.len())
            .map_err(|_| Errno::NoMemory)?;
        for entry in entries {
            let file_type = self.node(entry.node)?.file_type();
            let entry = DirEntry::new(entry.node.0, file_type, &entry.name);
            list.push(entry.ok_or(Errno::NameTooLong)?);
        }
        Ok(list)
    }

    /// Fills `target` from `offset` on, as far as the file goes.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::IsADirectory`].
    pub fn read_at(&self, node: NodeId, offset: u64, target: &mut [u8]) -> Result<usize, Errno> {
        let Contents::File(bytes) = &self.node(node)?.contents else {
            return Err(Errno::IsADirectory);
        };
        let rest = bytes.get(offset as usize..).unwrap_or_default();
        let count = rest.len().min(target.len());
        target[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }

    /// Stores `source` from `offset` on. Zeros fill the space between the old
    /// end and `offset`.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::IsADirectory`] and [`Errno::NoMemory`].
    pub fn write_at(&mut self, node: NodeId, offset: u64, source: &[u8]) -> Result<usize, Errno> {
        let bytes = self.node_mut(node)?.bytes_mut()?;
        let start = offset as usize;
        let end = start.checked_add(source.len()).ok_or(Errno::NoMemory)?;
        if let Some(growth) = end.checked_sub(bytes.len()) {
            bytes.try_reserve(growth).map_err(|_| Errno::NoMemory)?;
            bytes.resize(end, 0);
        }
        bytes[start..end].copy_from_slice(source);
        Ok(source.len())
    }

    /// Deletes the contents of a file.
    ///
    /// # Errors
    /// [`Errno::NotFound`] and [`Errno::IsADirectory`].
    pub fn truncate(&mut self, node: NodeId) -> Result<(), Errno> {
        *self.node_mut(node)?.bytes_mut()? = Vec::new();
        Ok(())
    }

    /// Creates an empty file or directory.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`], [`Errno::AlreadyExists`],
    /// [`Errno::NameTooLong`] and [`Errno::NoMemory`].
    pub fn create(
        &mut self,
        directory: NodeId,
        name: &str,
        kind: NodeKind,
    ) -> Result<NodeId, Errno> {
        if name.len() > NAME_MAX {
            return Err(Errno::NameTooLong);
        }
        self.nodes.try_reserve(1).map_err(|_| Errno::NoMemory)?;
        let id = self.next_id;
        let entries = self.node_mut(directory)?.entries_mut()?;
        let Err(index) = find_entry(entries, name) else {
            return Err(Errno::AlreadyExists);
        };
        entries.try_reserve(1).map_err(|_| Errno::NoMemory)?;
        let entry = Entry {
            name: String::from(name),
            node: id,
        };
        entries.insert(index, entry);
        self.next_id = NodeId(id.0 + 1);
        self.nodes.push(Node::new(id, kind));
        Ok(id)
    }

    /// Removes a file from its directory. It is deleted once nobody holds it.
    ///
    /// # Errors
    /// [`Errno::NotFound`], [`Errno::NotADirectory`] and
    /// [`Errno::IsADirectory`].
    pub fn unlink(&mut self, directory: NodeId, name: &str) -> Result<(), Errno> {
        let id = self.lookup(directory, name)?;
        let node = self.node_mut(id)?;
        let _ = node.bytes_mut()?;
        node.is_linked = false;

        let entries = self.node_mut(directory)?.entries_mut()?;
        entries.retain(|entry| entry.node != id);
        self.delete_if_unused(id);
        Ok(())
    }

    /// Keeps a node from being deleted until [`release`](Self::release).
    ///
    /// # Errors
    /// [`Errno::NotFound`].
    pub fn hold(&mut self, node: NodeId) -> Result<(), Errno> {
        self.node_mut(node)?.hold_count += 1;
        Ok(())
    }

    /// Ends one [`hold`](Self::hold).
    pub fn release(&mut self, node: NodeId) {
        if let Ok(held) = self.node_mut(node) {
            held.hold_count -= 1;
            self.delete_if_unused(node);
        }
    }

    fn delete_if_unused(&mut self, id: NodeId) {
        if let Ok(index) = self.find_node(id)
            && self.nodes[index].is_unused()
        {
            let _ = self.nodes.remove(index);
        }
    }

    fn node(&self, id: NodeId) -> Result<&Node, Errno> {
        if id == Self::ROOT {
            return Ok(&self.root);
        }
        self.find_node(id).map(|index| &self.nodes[index])
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, Errno> {
        if id == Self::ROOT {
            return Ok(&mut self.root);
        }
        self.find_node(id).map(|index| &mut self.nodes[index])
    }

    fn find_node(&self, id: NodeId) -> Result<usize, Errno> {
        self.nodes
            .binary_search_by_key(&id, |node| node.id)
            .map_err(|_| Errno::NotFound)
    }
}

impl Default for RamTree {
    fn default() -> Self {
        Self::new()
    }
}

/// Where the entry called `name` is, or else where it would have to be.
fn find_entry(entries: &[Entry], name: &str) -> Result<usize, usize> {
    entries.binary_search_by(|entry| entry.name.as_str().cmp(name))
}

impl Node {
    const fn new(id: NodeId, kind: NodeKind) -> Self {
        let contents = match kind {
            NodeKind::File => Contents::File(Vec::new()),
            NodeKind::Directory => Contents::Directory(Vec::new()),
        };
        Self {
            id,
            contents,
            is_linked: true,
            hold_count: 0,
        }
    }

    const fn is_unused(&self) -> bool {
        !self.is_linked && self.hold_count == 0
    }

    const fn file_type(&self) -> FileType {
        match self.contents {
            Contents::File(_) => FileType::Regular,
            Contents::Directory(_) => FileType::Directory,
        }
    }

    const fn bytes_mut(&mut self) -> Result<&mut Vec<u8>, Errno> {
        match &mut self.contents {
            Contents::File(bytes) => Ok(bytes),
            Contents::Directory(_) => Err(Errno::IsADirectory),
        }
    }

    fn entries(&self) -> Result<&[Entry], Errno> {
        match &self.contents {
            Contents::Directory(entries) => Ok(entries),
            Contents::File(_) => Err(Errno::NotADirectory),
        }
    }

    const fn entries_mut(&mut self) -> Result<&mut Vec<Entry>, Errno> {
        match &mut self.contents {
            Contents::Directory(entries) => Ok(entries),
            Contents::File(_) => Err(Errno::NotADirectory),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;

    const ROOT: NodeId = RamTree::ROOT;

    fn tree_with_file(name: &str, contents: &[u8]) -> (RamTree, NodeId) {
        let mut tree = RamTree::new();
        let file = tree.create(ROOT, name, NodeKind::File).unwrap();
        assert_eq!(tree.write_at(file, 0, contents), Ok(contents.len()));
        (tree, file)
    }

    fn contents(tree: &RamTree, file: NodeId) -> Vec<u8> {
        let mut bytes = std::vec![0; tree.stat(file).unwrap().size as usize];
        assert_eq!(tree.read_at(file, 0, &mut bytes), Ok(bytes.len()));
        bytes
    }

    #[test]
    fn written_bytes_are_read_back() {
        let (tree, file) = tree_with_file("file", b"some bytes");
        let mut target = [0; 5];
        assert_eq!(tree.read_at(file, 5, &mut target), Ok(5));
        assert_eq!(&target, b"bytes");
    }

    #[test]
    fn reading_at_or_past_the_end_finds_nothing() {
        let (tree, file) = tree_with_file("file", b"abc");
        for offset in [3, 4, u64::MAX] {
            assert_eq!(tree.read_at(file, offset, &mut [0; 2]), Ok(0));
        }
    }

    #[test]
    fn writing_over_the_end_makes_the_file_longer() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        assert_eq!(tree.write_at(file, 2, b"xyz"), Ok(3));
        assert_eq!(contents(&tree, file), b"abxyz");
    }

    #[test]
    fn zeros_fill_the_space_before_a_far_write() {
        let (mut tree, file) = tree_with_file("file", b"a");
        assert_eq!(tree.write_at(file, 3, b"b"), Ok(1));
        assert_eq!(contents(&tree, file), b"a\0\0b");
    }

    #[test]
    fn a_write_that_cannot_fit_changes_nothing() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        for offset in [isize::MAX as u64, u64::MAX] {
            assert_eq!(tree.write_at(file, offset, b"x"), Err(Errno::NoMemory));
        }
        assert_eq!(contents(&tree, file), b"abc");
    }

    #[test]
    fn truncating_empties_a_file() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        assert_eq!(tree.truncate(file), Ok(()));
        assert_eq!(tree.stat(file).unwrap().size, 0);
    }

    #[test]
    fn directories_list_their_entries_by_name() {
        let mut tree = RamTree::new();
        for name in ["b", "c", "a"] {
            let _ = tree.create(ROOT, name, NodeKind::Directory).unwrap();
        }
        let entries = tree.read_directory(ROOT).unwrap();
        let names: Vec<&[u8]> = entries.iter().map(DirEntry::name).collect();
        assert_eq!(names, [b"a", b"b", b"c"]);
    }

    #[test]
    fn nodes_are_found_in_their_directory() {
        let mut tree = RamTree::new();
        let directory = tree.create(ROOT, "dir", NodeKind::Directory).unwrap();
        let file = tree.create(directory, "file", NodeKind::File).unwrap();
        assert_eq!(tree.lookup(directory, "file"), Ok(file));
        assert_eq!(tree.lookup(ROOT, "file"), Err(Errno::NotFound));
        assert_eq!(tree.lookup(file, "file"), Err(Errno::NotADirectory));
    }

    #[test]
    fn names_are_taken_only_once() {
        let (mut tree, _) = tree_with_file("name", b"");
        for kind in [NodeKind::File, NodeKind::Directory] {
            let created = tree.create(ROOT, "name", kind);
            assert_eq!(created, Err(Errno::AlreadyExists));
        }
    }

    #[test]
    fn names_have_a_length_limit() {
        let mut tree = RamTree::new();
        let longest = "n".repeat(NAME_MAX);
        assert!(tree.create(ROOT, &longest, NodeKind::File).is_ok());
        let too_long = longest + "n";
        let created = tree.create(ROOT, &too_long, NodeKind::File);
        assert_eq!(created, Err(Errno::NameTooLong));
    }

    #[test]
    fn directories_are_not_files() {
        let mut tree = RamTree::new();
        let directory = tree.create(ROOT, "dir", NodeKind::Directory).unwrap();
        let refused = Err(Errno::IsADirectory);
        assert_eq!(tree.read_at(directory, 0, &mut [0]), refused);
        assert_eq!(tree.write_at(directory, 0, b"x"), refused);
        assert_eq!(tree.truncate(directory), Err(Errno::IsADirectory));
        assert_eq!(tree.unlink(ROOT, "dir"), Err(Errno::IsADirectory));
        assert_eq!(tree.lookup(ROOT, "dir"), Ok(directory));
    }

    #[test]
    fn an_unlinked_file_is_deleted() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        assert_eq!(tree.unlink(ROOT, "file"), Ok(()));
        assert_eq!(tree.lookup(ROOT, "file"), Err(Errno::NotFound));
        assert_eq!(tree.stat(file), Err(Errno::NotFound));
    }

    #[test]
    fn a_held_file_outlives_its_name() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        assert_eq!(tree.hold(file), Ok(()));
        assert_eq!(tree.hold(file), Ok(()));
        assert_eq!(tree.unlink(ROOT, "file"), Ok(()));
        tree.release(file);
        assert_eq!(contents(&tree, file), b"abc");
        tree.release(file);
        assert_eq!(tree.stat(file), Err(Errno::NotFound));
    }

    #[test]
    fn releasing_a_file_keeps_it_in_its_directory() {
        let (mut tree, file) = tree_with_file("file", b"abc");
        assert_eq!(tree.hold(file), Ok(()));
        tree.release(file);
        assert_eq!(contents(&tree, file), b"abc");
    }

    #[test]
    fn a_new_file_never_gets_an_old_number() {
        let (mut tree, old) = tree_with_file("file", b"");
        assert_eq!(tree.unlink(ROOT, "file"), Ok(()));
        let new = tree.create(ROOT, "file", NodeKind::File).unwrap();
        assert_ne!(old, new);
    }

    #[test]
    fn other_files_are_found_after_a_deletion() {
        let mut tree = RamTree::new();
        let ids: Vec<NodeId> = (0..5)
            .map(|i: u8| tree.create(ROOT, &i.to_string(), NodeKind::File).unwrap())
            .collect();
        assert_eq!(tree.unlink(ROOT, "2"), Ok(()));
        for i in [0, 1, 3, 4] {
            assert_eq!(tree.stat(ids[i]).unwrap().inode, ids[i].0);
        }
    }
}
