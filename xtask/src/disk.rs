//! The disks with the files of eithne.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use abi::Errno;
use kernel_core::block_device::{BLOCK_SIZE, Block, BlockDevice, BlockIndex};
use kernel_core::ext2::{Ext2, MountError};
use kernel_core::file_system::{NodeId, NodeKind, WriteStart};

use crate::error::TaskError;
use crate::{run, status_of, workspace};

const DISK_BYTES: u64 = 64 * 1024 * 1024;

/// Where eithne looks for programs.
const PROGRAM_DIRECTORY: &str = "bin";
/// The other directories that every disk has.
const DIRECTORIES: [&str; 5] = ["dev", "etc", "home", "tmp", "var"];

/// A program that belongs on the disk.
pub struct Program {
    pub name: &'static str,
    /// Where it is on this computer.
    pub file: PathBuf,
}

/// The disk that keeps its files from one boot to the next. While this exists,
/// no other task can use it.
#[derive(Debug)]
pub struct KeptDisk {
    path: PathBuf,
    /// Locked until it is closed.
    _image: File,
}

impl KeptDisk {
    /// Finds the disk, or creates it if there is none, and puts `programs` on it
    /// in place of older ones.
    pub(crate) fn prepare(programs: &[Program]) -> Result<Self, TaskError> {
        // Not in the build directory, which people delete without a thought.
        let path = workspace().join("disk.img");
        let image = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| cannot("open", &path, source))?;
        lock(&image, &path)?;
        if is_blank(&image).map_err(|source| cannot("read", &path, source))? {
            make_file_system(&image, &path)?;
        }
        let _ = check_disk(&path)?;
        install(&path, programs)?;
        Ok(Self {
            path,
            _image: image,
        })
    }

    /// Where the disk is on this computer.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn lock(image: &File, path: &Path) -> Result<(), TaskError> {
    image.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => TaskError::DiskInUse {
            path: path.to_owned(),
        },
        TryLockError::Error(source) => cannot("lock", path, source),
    })
}

fn is_blank(mut image: &File) -> io::Result<bool> {
    let mut chunk = [0; 4096];
    loop {
        let length = image.read(&mut chunk)?;
        if length == 0 {
            return Ok(true);
        }
        if chunk[..length].iter().any(|&byte| byte != 0) {
            return Ok(false);
        }
    }
}

/// Creates a disk with `programs` on it, in place of any older one at `path`.
pub fn create_disk(path: &Path, programs: &[Program]) -> Result<(), TaskError> {
    let unfinished = path.with_extension("new");
    let image =
        File::create(&unfinished).map_err(|source| cannot("create", &unfinished, source))?;
    make_file_system(&image, &unfinished)?;
    install(&unfinished, programs)?;
    // Machines that use the older disk go on with it.
    fs::rename(&unfinished, path).map_err(|source| cannot("replace", path, source))
}

/// Makes an empty file system on `image`, which is at `path`.
fn make_file_system(image: &File, path: &Path) -> Result<(), TaskError> {
    image
        .set_len(DISK_BYTES)
        .map_err(|source| cannot("enlarge", path, source))?;
    run(Command::new("mke2fs")
        .args(["-q", "-t", "ext2", "-b", "4096", "-m", "0"])
        .args(["-E", "root_owner=0:0"])
        .arg(path))
}

/// What a check found out about a disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskState {
    /// Nothing was wrong with it.
    Intact,
    /// Something was left unfinished, and now is in order.
    Repaired,
}

/// Checks the file system on the disk at `path`, and repairs what a machine left
/// unfinished that stopped without `poweroff`.
///
/// # Errors
///
/// Fails if there is no file system, or a repair could lose files.
pub fn check_disk(path: &Path) -> Result<DiskState, TaskError> {
    let status = status_of(Command::new("e2fsck").args(["-f", "-p"]).arg(path))?;
    match status.code() {
        Some(0) => Ok(DiskState::Intact),
        Some(1) => Ok(DiskState::Repaired),
        _ => Err(TaskError::DamagedDisk {
            path: path.to_owned(),
        }),
    }
}

/// Puts `programs` on the disk at `path`, in place of older ones.
fn install(path: &Path, programs: &[Program]) -> Result<(), TaskError> {
    let image = DiskImage::open(path).map_err(|source| cannot("open", path, source))?;
    let failed = |reason| TaskError::Disk {
        attempt: format!("use {}", path.display()),
        reason,
    };
    let mut files = Ext2::mount(&image).map_err(failed)?;
    for name in DIRECTORIES {
        let _ = find_or_create_directory(&mut files, name)
            .map_err(|errno| cannot_create(name, errno))?;
    }
    let directory = find_or_create_directory(&mut files, PROGRAM_DIRECTORY)
        .map_err(|errno| cannot_create(PROGRAM_DIRECTORY, errno))?;
    for program in programs {
        let contents =
            fs::read(&program.file).map_err(|source| cannot("read", &program.file, source))?;
        replace_file(&mut files, directory, program.name, &contents)
            .map_err(|errno| cannot_create(program.name, errno))?;
    }
    files.unmount().map_err(|errno| failed(errno.into()))
}

fn find_or_create_directory(files: &mut Ext2<'_>, name: &str) -> Result<NodeId, Errno> {
    match files.lookup(files.root(), name) {
        Err(Errno::NotFound) => files.create(files.root(), name, NodeKind::Directory),
        found => found,
    }
}

fn replace_file(
    files: &mut Ext2<'_>,
    directory: NodeId,
    name: &str,
    contents: &[u8],
) -> Result<(), Errno> {
    match files.unlink(directory, name) {
        Ok(()) | Err(Errno::NotFound) => {}
        Err(errno) => return Err(errno),
    }
    let file = files.create(directory, name, NodeKind::File)?;
    let (_, length) = files.write(file, WriteStart::Offset(0), contents)?;
    if length < contents.len() {
        return Err(Errno::NoSpace);
    }
    Ok(())
}

fn cannot(verb: &str, path: &Path, source: io::Error) -> TaskError {
    TaskError::host(format!("{verb} {}", path.display()), source)
}

fn cannot_create(name: &str, errno: Errno) -> TaskError {
    TaskError::Disk {
        attempt: format!("create {name} on the disk"),
        reason: MountError::from(errno),
    }
}

/// A file on this computer that holds what is on a disk.
struct DiskImage {
    file: File,
    block_count: u64,
}

impl DiskImage {
    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let block_count = file.metadata()?.len() / BLOCK_SIZE as u64;
        Ok(Self { file, block_count })
    }
}

impl BlockDevice for DiskImage {
    fn block_count(&self) -> u64 {
        self.block_count
    }

    fn read_blocks(&self, first: BlockIndex, blocks: &mut [Block]) -> Result<(), Errno> {
        self.file
            .read_exact_at(blocks.as_flattened_mut(), first.0 * BLOCK_SIZE as u64)
            .map_err(|_| Errno::Io)
    }

    fn write_blocks(&self, first: BlockIndex, blocks: &[Block]) -> Result<(), Errno> {
        self.file
            .write_all_at(blocks.as_flattened(), first.0 * BLOCK_SIZE as u64)
            .map_err(|_| Errno::Io)
    }
}
