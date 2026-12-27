//! In-memory filesystem.
//!
//! A simple tmpfs-like filesystem that stores all data in RAM.
//! Useful for early boot before disk drivers are ready.

extern crate alloc;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use abi::{DirEntry, Errno, FileType, NAME_MAX, OpenFlags, Stat};

use crate::sync::IrqSpinlock;

use super::traits::{FileHandle, FileSystem};

struct Inode {
    file_type: FileType,
    /// File content (Regular files only).
    data: Vec<u8>,
    /// Directory children: name → child inode number (Directory only).
    children: BTreeMap<String, u64>,
}

struct OpenFile {
    ino: u64,
    cursor: usize,
    flags: OpenFlags,
}

struct RamFsInner {
    /// Inode table. Index = inode number. [0] = root directory.
    inodes: Vec<Inode>,
    /// Open file handles → open file state.
    open_files: BTreeMap<u64, OpenFile>,
    /// Next handle counter.
    next_handle: u64,
}

impl RamFsInner {
    /// Resolve an absolute path to an inode number.
    fn resolve_path(&self, path: &str) -> Result<u64, Errno> {
        if !path.starts_with('/') {
            return Err(Errno::InvalidArgument);
        }
        let mut ino: u64 = 0; // root
        for component in path.split('/').filter(|c| !c.is_empty()) {
            let inode = &self.inodes[ino as usize];
            if inode.file_type != FileType::Directory {
                return Err(Errno::NotADirectory);
            }
            ino = *inode.children.get(component).ok_or(Errno::NotFound)?;
        }
        Ok(ino)
    }

    /// Resolve a path to its parent directory inode and the final component name.
    fn resolve_parent<'a>(&self, path: &'a str) -> Result<(u64, &'a str), Errno> {
        if !path.starts_with('/') {
            return Err(Errno::InvalidArgument);
        }
        let path = path.trim_end_matches('/');
        if path.is_empty() {
            return Err(Errno::InvalidArgument); // can't get parent of root
        }
        let Some(pos) = path.rfind('/') else {
            return Err(Errno::InvalidArgument);
        };
        let parent_path = if pos == 0 { "/" } else { &path[..pos] };
        let name = &path[pos + 1..];
        if name.is_empty() {
            return Err(Errno::InvalidArgument);
        }
        let parent_ino = self.resolve_path(parent_path)?;
        Ok((parent_ino, name))
    }

    /// Create an empty file or directory inside `parent_ino` and return its
    /// inode number.
    fn create_child(
        &mut self,
        parent_ino: u64,
        name: &str,
        file_type: FileType,
    ) -> Result<u64, Errno> {
        if name.len() > NAME_MAX {
            return Err(Errno::NameTooLong);
        }
        if self.inodes[parent_ino as usize].file_type != FileType::Directory {
            return Err(Errno::NotADirectory);
        }
        let ino = self.inodes.len() as u64;
        self.inodes.push(Inode {
            file_type,
            data: Vec::new(),
            children: BTreeMap::new(),
        });
        let _ = self.inodes[parent_ino as usize]
            .children
            .insert(String::from(name), ino);
        Ok(ino)
    }
}

pub struct RamFs {
    inner: IrqSpinlock<RamFsInner>,
}

impl RamFs {
    pub fn new() -> Self {
        let root = Inode {
            file_type: FileType::Directory,
            data: Vec::new(),
            children: BTreeMap::new(),
        };
        Self {
            inner: IrqSpinlock::new(RamFsInner {
                inodes: vec![root],
                open_files: BTreeMap::new(),
                next_handle: 1,
            }),
        }
    }
}

impl FileSystem for RamFs {
    fn name(&self) -> &'static str {
        "ramfs"
    }

    fn open(&self, path: &str, flags: OpenFlags) -> Result<FileHandle, Errno> {
        let mut inner = self.inner.lock();

        let ino = match inner.resolve_path(path) {
            Ok(ino) => {
                if flags.contains(OpenFlags::TRUNCATE) {
                    inner.inodes[ino as usize].data.clear();
                }
                ino
            }
            Err(Errno::NotFound) if flags.contains(OpenFlags::CREATE) => {
                let (parent_ino, name) = inner.resolve_parent(path)?;
                inner.create_child(parent_ino, name, FileType::Regular)?
            }
            Err(e) => return Err(e),
        };

        let handle_id = inner.next_handle;
        inner.next_handle += 1;
        let cursor = if flags.contains(OpenFlags::APPEND) {
            inner.inodes[ino as usize].data.len()
        } else {
            0
        };
        let _ = inner
            .open_files
            .insert(handle_id, OpenFile { ino, cursor, flags });
        Ok(FileHandle(handle_id))
    }

    fn read(&self, handle: FileHandle, buf: &mut [u8]) -> Result<usize, Errno> {
        let mut inner = self.inner.lock();
        let file = inner.open_files.get(&handle.0).ok_or(Errno::NotFound)?;
        if !file.flags.is_readable() {
            return Err(Errno::PermissionDenied);
        }
        let ino = file.ino as usize;
        let cursor = file.cursor;

        let inode = &inner.inodes[ino];
        if inode.file_type == FileType::Directory {
            return Err(Errno::IsADirectory);
        }
        // The cursor is past the end if the file was truncated since.
        let available = inode.data.get(cursor..).unwrap_or_default();
        let to_read = buf.len().min(available.len());
        buf[..to_read].copy_from_slice(&available[..to_read]);

        // Update cursor (immutable borrow of inodes is done).
        // Cursor update: entry was already validated above, so absence is unreachable.
        #[allow(clippy::unwrap_used)]
        {
            inner.open_files.get_mut(&handle.0).unwrap().cursor += to_read;
        }
        Ok(to_read)
    }

    fn write(&self, handle: FileHandle, buf: &[u8]) -> Result<usize, Errno> {
        let mut inner = self.inner.lock();
        let file = inner.open_files.get(&handle.0).ok_or(Errno::NotFound)?;
        if !file.flags.is_writable() {
            return Err(Errno::PermissionDenied);
        }
        let ino = file.ino as usize;
        let cursor = file.cursor;

        let inode = &mut inner.inodes[ino];
        if inode.file_type == FileType::Directory {
            return Err(Errno::IsADirectory);
        }
        let new_end = cursor + buf.len();
        if new_end > inode.data.len() {
            inode.data.resize(new_end, 0);
        }
        inode.data[cursor..new_end].copy_from_slice(buf);

        // Cursor update: entry was already validated above, so absence is unreachable.
        #[allow(clippy::unwrap_used)]
        {
            inner.open_files.get_mut(&handle.0).unwrap().cursor = new_end;
        }
        Ok(buf.len())
    }

    fn close(&self, handle: FileHandle) -> Result<(), Errno> {
        let mut inner = self.inner.lock();
        let _ = inner.open_files.remove(&handle.0).ok_or(Errno::NotFound)?;
        Ok(())
    }

    fn dup(&self, handle: FileHandle) -> Result<FileHandle, Errno> {
        let mut inner = self.inner.lock();
        let file = inner.open_files.get(&handle.0).ok_or(Errno::NotFound)?;
        let new_file = OpenFile {
            ino: file.ino,
            cursor: file.cursor,
            flags: file.flags,
        };
        let new_id = inner.next_handle;
        inner.next_handle += 1;
        let _ = inner.open_files.insert(new_id, new_file);
        Ok(FileHandle(new_id))
    }

    fn stat(&self, path: &str) -> Result<Stat, Errno> {
        let inner = self.inner.lock();
        let ino = inner.resolve_path(path)?;
        let inode = &inner.inodes[ino as usize];
        Ok(Stat::new(ino, inode.data.len() as u64, inode.file_type))
    }

    fn readdir(&self, path: &str) -> Result<Vec<DirEntry>, Errno> {
        let inner = self.inner.lock();
        let ino = inner.resolve_path(path)?;
        let inode = &inner.inodes[ino as usize];
        if inode.file_type != FileType::Directory {
            return Err(Errno::NotADirectory);
        }
        inode
            .children
            .iter()
            .map(|(name, &child_ino)| {
                let file_type = inner.inodes[child_ino as usize].file_type;
                DirEntry::new(child_ino, file_type, name).ok_or(Errno::NameTooLong)
            })
            .collect()
    }

    fn mkdir(&self, path: &str) -> Result<(), Errno> {
        let mut inner = self.inner.lock();
        let (parent_ino, name) = inner.resolve_parent(path)?;

        if inner.inodes[parent_ino as usize]
            .children
            .contains_key(name)
        {
            return Err(Errno::AlreadyExists);
        }
        let _ = inner.create_child(parent_ino, name, FileType::Directory)?;
        Ok(())
    }

    fn unlink(&self, path: &str) -> Result<(), Errno> {
        let mut inner = self.inner.lock();
        let (parent_ino, name) = inner.resolve_parent(path)?;

        let child_ino = {
            let parent = &inner.inodes[parent_ino as usize];
            if parent.file_type != FileType::Directory {
                return Err(Errno::NotADirectory);
            }
            *parent.children.get(name).ok_or(Errno::NotFound)?
        };

        if inner.inodes[child_ino as usize].file_type == FileType::Directory {
            return Err(Errno::IsADirectory);
        }

        let _ = inner.inodes[parent_ino as usize].children.remove(name);
        Ok(())
    }
}
