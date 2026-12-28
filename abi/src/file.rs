//! File metadata and open flags.

use core::fmt;
use core::ops::BitOr;

/// Longest file name, in bytes.
pub const NAME_MAX: usize = 255;

/// How to open a file: one access mode combined with any modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct OpenFlags(u32);

impl OpenFlags {
    /// Open for reading only.
    pub const READ_ONLY: Self = Self(0);
    /// Open for writing only.
    pub const WRITE_ONLY: Self = Self(1);
    /// Open for reading and writing.
    pub const READ_WRITE: Self = Self(2);
    /// Create the file if it does not exist.
    pub const CREATE: Self = Self(0x40);
    /// Cut the file to zero length on open.
    pub const TRUNCATE: Self = Self(0x200);
    /// Write at the end of the file.
    pub const APPEND: Self = Self(0x400);

    const ACCESS_MASK: u32 = 0x3;

    /// Flags from the raw system call argument.
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// The raw system call argument.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every modifier in `modifiers` is set.
    #[must_use]
    pub const fn contains(self, modifiers: Self) -> bool {
        self.0 & modifiers.0 == modifiers.0
    }

    /// Whether the access mode allows reading.
    #[must_use]
    pub const fn is_readable(self) -> bool {
        matches!(self.access(), Self::READ_ONLY | Self::READ_WRITE)
    }

    /// Whether the access mode allows writing.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        matches!(self.access(), Self::WRITE_ONLY | Self::READ_WRITE)
    }

    const fn access(self) -> Self {
        Self(self.0 & Self::ACCESS_MASK)
    }
}

impl BitOr for OpenFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

numbered_enum! {
    /// What a directory entry refers to.
    FileType: u8 {
        /// A pipe.
        Pipe = 1,
        /// A character device.
        CharDevice = 2,
        /// A directory.
        Directory = 4,
        /// A block device.
        BlockDevice = 6,
        /// A regular file.
        Regular = 8,
        /// A symbolic link. The kernel does not follow it.
        Symlink = 10,
        /// A socket.
        Socket = 12,
    }
}

/// File metadata returned by the `stat` system call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Stat {
    /// Number that identifies the file within its filesystem.
    pub inode: u64,
    /// Length in bytes.
    pub size: u64,
    /// What kind of file this is.
    pub file_type: FileType,
    reserved: [u8; 7],
}

impl Stat {
    /// Metadata for one file.
    #[must_use]
    pub const fn new(inode: u64, size: u64, file_type: FileType) -> Self {
        Self {
            inode,
            size,
            file_type,
            reserved: [0; 7],
        }
    }
}

/// One directory entry returned by the `readdir` system call.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct DirEntry {
    /// Number that identifies the file within its filesystem.
    pub inode: u64,
    /// What kind of file this is.
    pub file_type: FileType,
    name_len: u8,
    name: [u8; NAME_MAX],
    reserved: [u8; 7],
}

const _: () = assert!(size_of::<DirEntry>() == 8 + 1 + 1 + NAME_MAX + 7);
const _: () = assert!(size_of::<Stat>() == 24);

impl DirEntry {
    /// An entry called `name`, or `None` if the name is longer than [`NAME_MAX`].
    #[must_use]
    pub fn new(inode: u64, file_type: FileType, name: &[u8]) -> Option<Self> {
        let mut name_bytes = [0; NAME_MAX];
        name_bytes.get_mut(..name.len())?.copy_from_slice(name);
        Some(Self {
            inode,
            file_type,
            name_len: u8::try_from(name.len()).ok()?,
            name: name_bytes,
            reserved: [0; 7],
        })
    }

    /// The file name, without any directory part.
    #[must_use]
    pub fn name(&self) -> &[u8] {
        &self.name[..usize::from(self.name_len)]
    }
}

impl fmt::Debug for DirEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirEntry")
            .field("inode", &self.inode)
            .field("file_type", &self.file_type)
            .field("name", &self.name().escape_ascii())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::{DirEntry, FileType, NAME_MAX, OpenFlags};

    #[test]
    fn access_mode_decides_what_is_allowed() {
        let cases = [
            (OpenFlags::READ_ONLY, true, false),
            (OpenFlags::WRITE_ONLY, false, true),
            (OpenFlags::READ_WRITE, true, true),
        ];
        for (flags, readable, writable) in cases {
            let flags = flags | OpenFlags::CREATE;
            assert_eq!(
                (flags.is_readable(), flags.is_writable()),
                (readable, writable)
            );
        }
    }

    #[test]
    fn access_mode_three_allows_nothing() {
        let flags = OpenFlags::from_bits(3);
        assert!(!flags.is_readable() && !flags.is_writable());
    }

    #[test]
    fn modifiers_are_found_only_when_set() {
        let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE;
        assert!(flags.contains(OpenFlags::CREATE));
        assert!(!flags.contains(OpenFlags::TRUNCATE));
    }

    #[test]
    fn entry_keeps_the_longest_allowed_name() {
        let name = [b'n'; NAME_MAX];
        let entry = DirEntry::new(1, FileType::Regular, &name).unwrap();
        assert_eq!(entry.name(), name);
    }

    #[test]
    fn entry_rejects_a_name_that_is_too_long() {
        let name = [b'n'; NAME_MAX + 1];
        assert!(DirEntry::new(1, FileType::Regular, &name).is_none());
    }
}
