//! Tests with file systems that `mke2fs` made, checked with `e2fsck`.

use std::boxed::Box;
use std::collections::BTreeMap;
use std::format;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;
use std::string::{String, ToString};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::vec;
use std::vec::Vec;
use std::{env, fs, process};

use abi::{Errno, FileType, NAME_MAX};

use super::{Ext2, MountError};
use crate::block_device::{BLOCK_SIZE, Block, BlockDevice, BlockIndex};
use crate::file_system::{NodeId, NodeKind, WriteStart};

const KIB: usize = 1024;
const BLOCK_SIZES: [usize; 3] = [1024, 2048, 4096];

/// A disk in memory. It ignores all writes after a number of them, as if the
/// machine had lost power.
struct MemoryDisk {
    bytes: Mutex<Vec<u8>>,
    writes_left: AtomicUsize,
}

impl MemoryDisk {
    fn new(bytes: Vec<u8>) -> Self {
        Self::losing_power_after(usize::MAX, bytes)
    }

    fn losing_power_after(writes: usize, bytes: Vec<u8>) -> Self {
        Self {
            bytes: Mutex::new(bytes),
            writes_left: AtomicUsize::new(writes),
        }
    }

    fn contents(&self) -> Vec<u8> {
        self.bytes.lock().unwrap().clone()
    }
}

impl BlockDevice for MemoryDisk {
    fn block_count(&self) -> u64 {
        (self.bytes.lock().unwrap().len() / BLOCK_SIZE) as u64
    }

    fn read_blocks(&self, first: BlockIndex, blocks: &mut [Block]) -> Result<(), Errno> {
        let start = first.0 as usize * BLOCK_SIZE;
        let target = blocks.as_flattened_mut();
        target.copy_from_slice(&self.bytes.lock().unwrap()[start..start + target.len()]);
        Ok(())
    }

    /// The power can fail between any two blocks.
    fn write_blocks(&self, first: BlockIndex, blocks: &[Block]) -> Result<(), Errno> {
        let start = first.0 as usize * BLOCK_SIZE;
        let left = self.writes_left.load(Ordering::Relaxed);
        let stored = &blocks[..blocks.len().min(left)];
        self.writes_left
            .store(left - stored.len(), Ordering::Relaxed);
        let stored = stored.as_flattened();
        self.bytes.lock().unwrap()[start..start + stored.len()].copy_from_slice(stored);
        Ok(())
    }
}

/// A path that no other test uses. What is there is deleted at the end.
struct TemporaryPath(PathBuf);

impl TemporaryPath {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("eithne-ext2-{}-{number}", process::id());
        Self(env::temp_dir().join(name))
    }
}

impl Drop for TemporaryPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs a program on a disk. Returns its exit code, what it printed, and the
/// disk afterwards.
fn run_on_disk(bytes: &[u8], program: &str, arguments: &[&str]) -> (i32, String, Vec<u8>) {
    let image = TemporaryPath::new();
    fs::write(&image.0, bytes).unwrap();
    let output = Command::new(program)
        .args(arguments)
        .arg(&image.0)
        .output()
        .unwrap_or_else(|error| panic!("cannot start {program} from the dev shell: {error}"));
    let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
    printed.push_str(&String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().unwrap(),
        printed,
        fs::read(&image.0).unwrap(),
    )
}

/// Makes a file system of `kib` KiB. `options` are for `mke2fs`.
fn make_disk(block_size: usize, kib: usize, options: &[&str]) -> Vec<u8> {
    let block_size = block_size.to_string();
    let arguments = ["-q", "-t", "ext2", "-m", "0", "-b", &block_size];
    let (code, printed, bytes) = run_on_disk(
        &vec![0; kib * KIB],
        "mke2fs",
        &[&arguments, options].concat(),
    );
    assert_eq!(code, 0, "{printed}");
    bytes
}

/// Fails unless `e2fsck` finds the file system in order.
fn expect_in_order(bytes: &[u8]) {
    let (code, printed, _) = run_on_disk(bytes, "e2fsck", &["-f", "-n"]);
    assert_eq!(code, 0, "{printed}");
}

fn mount(disk: &MemoryDisk) -> Ext2<'_> {
    Ext2::mount(disk).unwrap()
}

/// Runs `action` on a disk, and returns the disk, which has to be in order.
fn change(bytes: Vec<u8>, action: impl FnOnce(&mut Ext2<'_>)) -> Vec<u8> {
    let disk = MemoryDisk::new(bytes);
    let mut files = mount(&disk);
    action(&mut files);
    files.unmount().unwrap();
    let bytes = disk.contents();
    expect_in_order(&bytes);
    bytes
}

fn create_file(files: &mut Ext2<'_>, name: &str, contents: &[u8]) -> NodeId {
    let node = files.create(files.root(), name, NodeKind::File).unwrap();
    write_all(files, node, contents);
    node
}

/// Writes in pieces like programs do.
fn write_all(files: &mut Ext2<'_>, node: NodeId, contents: &[u8]) {
    for piece in contents.chunks(3000) {
        let (_, length) = files.write(node, WriteStart::End, piece).unwrap();
        assert_eq!(length, piece.len());
    }
}

fn read_all(files: &Ext2<'_>, node: NodeId) -> Vec<u8> {
    let mut contents = vec![0; files.stat(node).unwrap().size as usize];
    let length = files.read_at(node, 0, &mut contents).unwrap();
    assert_eq!(length, contents.len());
    contents
}

fn names(files: &Ext2<'_>, directory: NodeId) -> Vec<String> {
    let entries = files.read_directory(directory).unwrap();
    let mut names: Vec<_> = entries
        .iter()
        .map(|entry| String::from_utf8(entry.name().to_vec()).unwrap())
        .collect();
    names.sort();
    names
}

/// Bytes that differ from the ones around them and from other seeds.
fn pattern(seed: usize, length: usize) -> Vec<u8> {
    (0..length)
        .map(|at| (at * 7 + at / 251 + seed) as u8)
        .collect()
}

/// A generator of numbers that look random but are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

#[test]
fn files_are_still_there_after_the_next_mount() {
    for block_size in BLOCK_SIZES {
        let contents = pattern(1, 10_000);
        let bytes = change(make_disk(block_size, 2048, &[]), |files| {
            let _ = create_file(files, "kept", &contents);
        });
        let disk = MemoryDisk::new(bytes);
        let files = mount(&disk);
        assert!(files.was_clean());
        let node = files.lookup(files.root(), "kept").unwrap();
        assert_eq!(read_all(&files, node), contents);
    }
}

#[test]
fn other_systems_read_the_same_contents() {
    let contents = pattern(2, 400_000);
    let bytes = change(make_disk(1024, 2048, &[]), |files| {
        let _ = create_file(files, "shared", &contents);
    });
    let copy = TemporaryPath::new();
    let request = format!("dump /shared {}", copy.0.display());
    let (_, printed, _) = run_on_disk(&bytes, "debugfs", &["-R", &request]);
    assert!(fs::read(&copy.0).unwrap() == contents, "{printed}");
}

#[test]
fn files_of_other_systems_are_read() {
    let source = TemporaryPath::new();
    let large = pattern(3, 70_000 * KIB);
    fs::create_dir_all(source.0.join("directory")).unwrap();
    fs::write(source.0.join("directory/large"), &large).unwrap();
    fs::write(source.0.join("empty"), b"").unwrap();
    let options = ["-d", source.0.to_str().unwrap()];
    let disk = MemoryDisk::new(make_disk(1024, 80_000, &options));
    let files = mount(&disk);

    assert_eq!(
        names(&files, files.root()),
        ["directory", "empty", "lost+found"]
    );
    let directory = files.lookup(files.root(), "directory").unwrap();
    let node = files.lookup(directory, "large").unwrap();
    // Three levels of pointers lead to the end of this file.
    assert!(read_all(&files, node) == large);
}

#[test]
fn a_file_can_need_every_level_of_pointers() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let node = files.create(files.root(), "far", NodeKind::File).unwrap();
        let offsets = [0, 12, 12 + 256, 12 + 256 + 256 * 256].map(|block| block * 1024);
        for offset in offsets {
            let written = files.write(node, WriteStart::Offset(offset), b"here");
            assert_eq!(written, Ok((offset, 4)));
        }
        for offset in offsets {
            let mut around = [1; 6];
            let start = offset.saturating_sub(1);
            let _ = files.read_at(node, start, &mut around).unwrap();
            let found = &around[(offset - start) as usize..][..4];
            assert_eq!(found, b"here", "at {offset}");
        }
    });
}

#[test]
fn parts_that_were_never_written_are_zeros() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let node = create_file(files, "sparse", b"start");
        let _ = files.write(node, WriteStart::Offset(5000), b"end").unwrap();
        let mut expected = b"start".to_vec();
        expected.resize(5000, 0);
        expected.extend(b"end");
        assert_eq!(read_all(files, node), expected);
    });
}

#[test]
fn files_can_be_changed_in_the_middle() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let mut expected = pattern(4, 5000);
        let node = create_file(files, "file", &expected);
        let _ = files.write(node, WriteStart::Offset(1000), &[9; 100]);
        expected[1000..1100].fill(9);
        assert_eq!(read_all(files, node), expected);
    });
}

#[test]
fn deleted_files_give_all_their_space_back() {
    let disk = MemoryDisk::new(make_disk(1024, 2048, &[]));
    let mut files = mount(&disk);
    let free = (files.groups.free_blocks(), files.groups.free_inodes());
    for name in ["one", "two"] {
        let node = create_file(&mut files, name, &pattern(5, 400_000));
        files.truncate(node).unwrap();
        assert_eq!(files.stat(node).unwrap().size, 0);
        write_all(&mut files, node, &pattern(6, 300_000));
        files.unlink(files.root(), name).unwrap();
        assert_eq!(files.lookup(files.root(), name), Err(Errno::NotFound));
    }
    assert_eq!(
        (files.groups.free_blocks(), files.groups.free_inodes()),
        free
    );
    files.unmount().unwrap();
    expect_in_order(&disk.contents());
}

#[test]
fn a_held_file_outlives_its_name() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let node = create_file(files, "open", b"contents");
        files.hold(node).unwrap();
        files.hold(node).unwrap();
        files.unlink(files.root(), "open").unwrap();
        files.release(node).unwrap();
        assert_eq!(read_all(files, node), b"contents");
        files.release(node).unwrap();
        assert_eq!(files.stat(node), Err(Errno::NotFound));
    });
}

#[test]
fn files_that_are_only_held_are_deleted_at_the_end() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let node = create_file(files, "open", &pattern(7, 20_000));
        files.hold(node).unwrap();
        files.unlink(files.root(), "open").unwrap();
    });
}

#[test]
fn a_new_file_never_gets_an_old_number() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let old = create_file(files, "old", b"old");
        files.unlink(files.root(), "old").unwrap();
        let new = create_file(files, "new", b"new");
        assert_eq!(
            files.stat(new).unwrap().inode,
            old.0 & u64::from(u32::MAX),
            "the inode is used again"
        );
        assert_eq!(files.stat(old), Err(Errno::NotFound));
    });
}

#[test]
fn a_file_with_two_names_is_deleted_with_the_last() {
    let source = TemporaryPath::new();
    fs::create_dir_all(&source.0).unwrap();
    fs::write(source.0.join("one"), b"contents").unwrap();
    fs::hard_link(source.0.join("one"), source.0.join("two")).unwrap();
    let options = ["-d", source.0.to_str().unwrap()];
    let _ = change(make_disk(1024, 2048, &options), |files| {
        files.unlink(files.root(), "one").unwrap();
        let node = files.lookup(files.root(), "two").unwrap();
        assert_eq!(read_all(files, node), b"contents");
        files.unlink(files.root(), "two").unwrap();
        assert_eq!(files.stat(node), Err(Errno::NotFound));
    });
}

#[test]
fn symbolic_links_are_listed_and_deleted_but_not_used() {
    let source = TemporaryPath::new();
    fs::create_dir_all(&source.0).unwrap();
    for (name, target) in [("short", "target"), ("long", &*"t".repeat(100))] {
        symlink(target, source.0.join(name)).unwrap();
    }
    let options = ["-d", source.0.to_str().unwrap()];
    let _ = change(make_disk(1024, 2048, &options), |files| {
        for name in ["short", "long"] {
            let node = files.lookup(files.root(), name).unwrap();
            assert_eq!(files.stat(node).unwrap().file_type, FileType::Symlink);
            let read = files.read_at(node, 0, &mut [0; 1]);
            assert_eq!(read, Err(Errno::PermissionDenied));
            files.unlink(files.root(), name).unwrap();
        }
        assert_eq!(names(files, files.root()), ["lost+found"]);
    });
}

#[test]
fn directories_hold_many_names() {
    for block_size in BLOCK_SIZES {
        let _ = change(make_disk(block_size, 4096, &["-N", "1024"]), |files| {
            let directory = files.create(files.root(), "many", NodeKind::Directory);
            let directory = directory.unwrap();
            let long_name = |number: usize| format!("{number:03}-{}", "n".repeat(number % 200));
            for number in 0..500 {
                let name = long_name(number);
                let _ = files.create(directory, &name, NodeKind::File).unwrap();
            }
            for number in (0..500).filter(|number| number % 3 != 0) {
                files.unlink(directory, &long_name(number)).unwrap();
            }
            for number in (0..500).filter(|number| number % 3 == 1) {
                let name = long_name(number);
                let _ = files.create(directory, &name, NodeKind::File).unwrap();
            }
            let expected: Vec<_> = (0..500)
                .filter(|number| number % 3 != 2)
                .map(long_name)
                .collect();
            assert_eq!(names(files, directory), expected);
        });
    }
}

#[test]
fn directories_with_a_search_tree_can_be_changed() {
    let source = TemporaryPath::new();
    fs::create_dir_all(source.0.join("indexed")).unwrap();
    for number in 0..200 {
        fs::write(source.0.join(format!("indexed/file-{number}")), b"").unwrap();
    }
    let options = ["-O", "dir_index", "-d", source.0.to_str().unwrap()];
    let bytes = make_disk(1024, 2048, &options);
    let (_, _, bytes) = run_on_disk(&bytes, "e2fsck", &["-f", "-y", "-D"]);
    let (_, flags, _) = run_on_disk(&bytes, "debugfs", &["-R", "stat /indexed"]);
    assert!(flags.contains("Flags: 0x1000"), "{flags}");

    let bytes = change(bytes, |files| {
        let directory = files.lookup(files.root(), "indexed").unwrap();
        files.unlink(directory, "file-7").unwrap();
        let _ = files.create(directory, "new", NodeKind::File).unwrap();
        assert_eq!(names(files, directory).len(), 200);
    });
    let (_, listing, _) = run_on_disk(&bytes, "debugfs", &["-R", "ls /indexed"]);
    assert!(listing.contains("new") && !listing.contains("file-7 "));
}

#[test]
fn wrong_uses_are_refused() {
    let _ = change(make_disk(1024, 2048, &[]), |files| {
        let root = files.root();
        let file = create_file(files, "file", b"");
        let taken = files.create(root, "file", NodeKind::Directory);
        assert_eq!(taken, Err(Errno::AlreadyExists));
        let name = "n".repeat(NAME_MAX + 1);
        let too_long = files.create(root, &name, NodeKind::File);
        assert_eq!(too_long, Err(Errno::NameTooLong));
        assert_eq!(files.lookup(file, "file"), Err(Errno::NotADirectory));
        assert_eq!(files.unlink(root, "lost+found"), Err(Errno::IsADirectory));
        assert_eq!(files.truncate(root), Err(Errno::IsADirectory));
        assert_eq!(
            files.write(root, WriteStart::End, b"x"),
            Err(Errno::IsADirectory)
        );
        assert_eq!(
            files.write(file, WriteStart::Offset(u64::MAX), b"x"),
            Err(Errno::NoSpace)
        );
    });
}

#[test]
fn a_full_disk_refuses_more_but_stays_in_order() {
    for block_size in BLOCK_SIZES {
        let bytes = change(make_disk(block_size, 1024, &[]), |files| {
            let node = create_file(files, "filler", b"");
            let page = pattern(8, 4096);
            let refused = loop {
                match files.write(node, WriteStart::End, &page) {
                    Ok(_) => {}
                    Err(errno) => break errno,
                }
            };
            assert_eq!(refused, Errno::NoSpace);
            assert_eq!(files.groups.free_blocks(), 0);
            let directory = files.create(files.root(), "directory", NodeKind::Directory);
            assert_eq!(directory, Err(Errno::NoSpace));
            files.unlink(files.root(), "filler").unwrap();
            let _ = create_file(files, "small", &page);
        });
        let disk = MemoryDisk::new(bytes);
        let files = mount(&disk);
        assert_eq!(names(&files, files.root()), ["lost+found", "small"]);
    }
}

#[test]
fn a_disk_without_free_inodes_refuses_files() {
    let _ = change(make_disk(1024, 1024, &["-N", "16"]), |files| {
        let mut created = 0;
        let refused = loop {
            match files.create(files.root(), &created.to_string(), NodeKind::File) {
                Ok(_) => created += 1,
                Err(errno) => break errno,
            }
        };
        assert_eq!(refused, Errno::NoSpace);
        assert_eq!(files.groups.free_inodes(), 0);
    });
}

/// What random changes should have led to.
type Expected = BTreeMap<String, Vec<u8>>;

/// Makes one random change to the files and to what is expected of them.
fn change_randomly(numbers: &mut Numbers, files: &mut Ext2<'_>, expected: &mut Expected) {
    let root = files.root();
    let name = format!("file-{}", numbers.below(12));
    let Ok(node) = files.lookup(root, &name) else {
        assert!(!expected.contains_key(&name));
        let _ = files.create(root, &name, NodeKind::File).unwrap();
        let _ = expected.insert(name, Vec::new());
        return;
    };
    let contents = expected.get_mut(&name).unwrap();
    match numbers.below(8) {
        0 => {
            files.unlink(root, &name).unwrap();
            let _ = expected.remove(&name);
        }
        1 => {
            files.truncate(node).unwrap();
            contents.clear();
        }
        _ => {
            let offset = numbers.below(contents.len() + 5000);
            let more = pattern(numbers.below(256), 1 + numbers.below(9000));
            let written = files.write(node, WriteStart::Offset(offset as u64), &more);
            assert_eq!(written, Ok((offset as u64, more.len())));
            contents.resize(contents.len().max(offset + more.len()), 0);
            contents[offset..offset + more.len()].copy_from_slice(&more);
        }
    }
}

#[test]
fn random_changes_have_the_expected_outcome() {
    for (seed, block_size) in (1..).zip(BLOCK_SIZES) {
        let mut numbers = Numbers(seed);
        let mut expected = Expected::new();
        let mut bytes = make_disk(block_size, 8192, &[]);
        for _ in 0..5 {
            bytes = change(bytes, |files| {
                for _ in 0..200 {
                    change_randomly(&mut numbers, files, &mut expected);
                }
                for (name, contents) in &expected {
                    let node = files.lookup(files.root(), name).unwrap();
                    assert!(read_all(files, node) == *contents, "{name}");
                }
            });
        }
    }
}

/// Uses every operation that writes, next to a file that stays as it is.
fn use_everything(files: &mut Ext2<'_>) -> Result<(), Errno> {
    let root = files.root();
    let directory = files.create(root, "directory", NodeKind::Directory)?;
    let file = files.create(directory, "file", NodeKind::File)?;
    for _ in 0..5 {
        let _ = files.write(file, WriteStart::End, &pattern(10, 4096))?;
    }
    files.truncate(file)?;
    let _ = files.write(file, WriteStart::Offset(300_000), b"far away")?;
    for name in ["one", "two", "three"] {
        let _ = files.create(directory, name, NodeKind::File)?;
    }
    files.unlink(directory, "two")?;
    files.unlink(directory, "file")
}

#[test]
fn losing_power_costs_nothing_but_free_space() {
    for block_size in [1024, 4096] {
        lose_power_after_each_write(block_size);
    }
}

fn lose_power_after_each_write(block_size: usize) {
    let kept = pattern(9, 20_000);
    let bytes = change(make_disk(block_size, 1024, &[]), |files| {
        let _ = create_file(files, "kept", &kept);
    });
    let mut writes = 0;
    loop {
        let disk = MemoryDisk::losing_power_after(writes, bytes.clone());
        let mut files = mount(&disk);
        // Later reads can find that writes are missing, and fail.
        let _ = use_everything(&mut files);
        let has_finished = disk.writes_left.load(Ordering::Relaxed) > 0;
        expect_repairable(&disk.contents(), &kept, writes);
        if has_finished {
            assert!(writes > 100, "the test wrote only {writes} blocks");
            return;
        }
        writes += 1;
    }
}

/// Fails unless `e2fsck` repairs the disk without a question, and the file is
/// there after that.
fn expect_repairable(bytes: &[u8], kept: &[u8], writes: usize) {
    let (code, printed, repaired) = run_on_disk(bytes, "e2fsck", &["-f", "-p"]);
    assert!(code <= 1, "after {writes} writes: {printed}");
    let disk = MemoryDisk::new(repaired);
    let files = mount(&disk);
    let node = files.lookup(files.root(), "kept").unwrap();
    assert!(read_all(&files, node) == kept, "after {writes} writes");
}

#[test]
fn a_disk_in_use_is_not_clean() {
    let disk = MemoryDisk::new(make_disk(1024, 1024, &[]));
    assert!(mount(&disk).was_clean());
    let mut files = mount(&disk);
    assert!(!files.was_clean(), "it was not unmounted");
    files.unmount().unwrap();
    assert!(!mount(&disk).was_clean(), "it was not checked since");
}

#[test]
fn damaged_disks_cause_errors_at_most() {
    let bytes = change(make_disk(1024, 1024, &[]), |files| {
        use_everything(files).unwrap();
        let _ = create_file(files, "file", &pattern(11, 400_000));
    });
    let mut numbers = Numbers(1);
    for _ in 0..2000 {
        let mut bytes = bytes.clone();
        for _ in 0..=numbers.below(20) {
            // The structures are at the start of the disk.
            let position = 1024 + numbers.below(200 * KIB);
            bytes[position] = [0, 1, 0xFF, numbers.below(256) as u8][numbers.below(4)];
        }
        let disk = MemoryDisk::new(bytes);
        let Ok(mut files) = Ext2::mount(&disk) else {
            continue;
        };
        let _ = files.read_directory(files.root());
        let _ = use_everything(&mut files);
        if let Ok(node) = files.lookup(files.root(), "file") {
            let _ = files.read_at(node, 0, &mut vec![0; 400_000]);
            let _ = files.unlink(files.root(), "file");
        }
        let _ = files.unmount();
    }
}

#[test]
fn unsuitable_disks_are_refused() {
    let refusal = |bytes: Vec<u8>| Ext2::mount(Box::leak(Box::new(MemoryDisk::new(bytes)))).err();
    assert_eq!(refusal(vec![0; 64 * KIB]), Some(MountError::NotExt2));
    assert_eq!(refusal(Vec::new()), Some(MountError::Failed(Errno::Io)));
    let journal = make_disk(1024, 4096, &["-O", "extents"]);
    assert_eq!(refusal(journal), Some(MountError::Unsupported));
    let mut cut_off = make_disk(1024, 2048, &[]);
    cut_off.truncate(KIB * KIB);
    assert_eq!(refusal(cut_off), Some(MountError::Damaged));
}
