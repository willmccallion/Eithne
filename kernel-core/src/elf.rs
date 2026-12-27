//! Reads the files that programs come in: ELF files for x86-64 that work at
//! any address.

use alloc::vec::Vec;

use abi::Errno;

use crate::fallible::try_collect;

/// The start of every ELF file with 64-bit little-endian fields.
const IDENTITY: &[u8] = b"\x7FELF\x02\x01";

/// Where the file header has the fields used here.
mod file_header {
    pub const KIND: usize = 16;
    pub const MACHINE: usize = 18;
    pub const ENTRY_POINT: usize = 24;
    pub const SEGMENT_TABLE: usize = 32;
    pub const SEGMENT_HEADER_SIZE: usize = 54;
    pub const SEGMENT_COUNT: usize = 56;
}

/// Where a segment header has its fields.
mod segment_header {
    pub const KIND: usize = 0;
    pub const FLAGS: usize = 4;
    pub const FILE_OFFSET: usize = 8;
    pub const ADDRESS: usize = 16;
    pub const FILE_SIZE: usize = 32;
    pub const MEMORY_SIZE: usize = 40;
    pub const SIZE: usize = 56;
}

const POSITION_INDEPENDENT: u16 = 3;
const X86_64: u16 = 62;

const SEGMENT_LOADED: u32 = 1;
const SEGMENT_DYNAMIC: u32 = 2;
const FLAG_EXECUTABLE: u32 = 1;
const FLAG_WRITABLE: u32 = 2;

/// Size of an entry in the dynamic segment: a tag and its value.
const DYNAMIC_ENTRY_SIZE: usize = 16;
const TAG_END: u64 = 0;
const TAG_RELOCATIONS: u64 = 7;
const TAG_RELOCATIONS_SIZE: u64 = 8;

/// Size of a relocation: an address, a kind and an addend.
const RELOCATION_SIZE: usize = 24;
/// The only kind that programs without shared libraries need.
const RELOCATION_RELATIVE: u32 = 8;

/// A program, with addresses that count from wherever it is loaded.
#[derive(Debug)]
pub struct Program<'a> {
    /// Where the program starts.
    pub entry_point: u64,
    /// What to load.
    pub segments: Vec<Segment<'a>>,
    /// What to change once it is loaded.
    pub relocations: Vec<Relocation>,
}

/// A part of a program's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment<'a> {
    /// The first address.
    pub address: u64,
    /// The size in memory.
    pub size: u64,
    /// The first bytes. The rest is zero.
    pub contents: &'a [u8],
    /// Whether the program may write to it.
    pub is_writable: bool,
    /// Whether the program may run code in it.
    pub is_executable: bool,
}

/// A place in a program that has to hold a real address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relocation {
    /// The place, 8 bytes long.
    pub address: u64,
    /// What it has to point at.
    pub target: u64,
}

impl<'a> Program<'a> {
    /// Reads a program that uses no addresses from `address_limit` on.
    ///
    /// # Errors
    /// [`Errno::NotExecutable`] if `file` is not such a program, and
    /// [`Errno::NoMemory`].
    pub fn parse(file: &'a [u8], address_limit: u64) -> Result<Self, Errno> {
        let entry_point = read_u64(file, file_header::ENTRY_POINT)
            .filter(|&entry_point| entry_point < address_limit)
            .ok_or(Errno::NotExecutable)?;
        let headers = segment_headers(file).ok_or(Errno::NotExecutable)?;
        let segments = headers
            .chunks_exact(segment_header::SIZE)
            .filter(|header| read_u32(header, segment_header::KIND) == Some(SEGMENT_LOADED))
            .map(|header| Segment::parse(file, header, address_limit).ok_or(Errno::NotExecutable));
        let segments = try_collect(segments)?;
        let relocations = relocation_table(file, headers, &segments)
            .ok_or(Errno::NotExecutable)?
            .chunks_exact(RELOCATION_SIZE)
            .map(|entry| Relocation::parse(entry, address_limit).ok_or(Errno::NotExecutable));
        let relocations = try_collect(relocations)?;
        Ok(Self {
            entry_point,
            segments,
            relocations,
        })
    }

    /// The first address after all segments.
    #[must_use]
    pub fn end(&self) -> u64 {
        self.segments.iter().map(Segment::end).max().unwrap_or(0)
    }
}

impl<'a> Segment<'a> {
    fn parse(file: &'a [u8], header: &[u8], address_limit: u64) -> Option<Self> {
        let address = read_u64(header, segment_header::ADDRESS)?;
        let size = read_u64(header, segment_header::MEMORY_SIZE)?;
        let contents = segment_contents(file, header)?;
        let flags = read_u32(header, segment_header::FLAGS)?;
        let fits = address.checked_add(size)? <= address_limit && contents.len() as u64 <= size;
        fits.then_some(Self {
            address,
            size,
            contents,
            is_writable: flags & FLAG_WRITABLE != 0,
            is_executable: flags & FLAG_EXECUTABLE != 0,
        })
    }

    /// The first address after the segment.
    #[must_use]
    pub const fn end(&self) -> u64 {
        self.address + self.size
    }
}

impl Relocation {
    fn parse(entry: &[u8], address_limit: u64) -> Option<Self> {
        let address = read_u64(entry, 0)?;
        let kind = read_u32(entry, 8)?;
        let target = read_u64(entry, 16)?;
        let fits = address.checked_add(size_of::<u64>() as u64)? <= address_limit;
        (kind == RELOCATION_RELATIVE && fits).then_some(Self { address, target })
    }
}

/// The table of segment headers, if `file` is a program for this machine.
fn segment_headers(file: &[u8]) -> Option<&[u8]> {
    let is_program = file.starts_with(IDENTITY)
        && read_u16(file, file_header::KIND)? == POSITION_INDEPENDENT
        && read_u16(file, file_header::MACHINE)? == X86_64
        && usize::from(read_u16(file, file_header::SEGMENT_HEADER_SIZE)?) == segment_header::SIZE;
    if !is_program {
        return None;
    }
    let count = read_u16(file, file_header::SEGMENT_COUNT)?;
    let size = u64::from(count) * segment_header::SIZE as u64;
    part(file, read_u64(file, file_header::SEGMENT_TABLE)?, size)
}

/// The part of the file that a segment header describes.
fn segment_contents<'a>(file: &'a [u8], header: &[u8]) -> Option<&'a [u8]> {
    let offset = read_u64(header, segment_header::FILE_OFFSET)?;
    let size = read_u64(header, segment_header::FILE_SIZE)?;
    part(file, offset, size)
}

/// The program's relocations, which its dynamic segment leads to. Empty if it
/// has none, and `None` if they are not where that says.
fn relocation_table<'a>(
    file: &'a [u8],
    headers: &[u8],
    segments: &[Segment<'a>],
) -> Option<&'a [u8]> {
    let Some(header) = headers
        .chunks_exact(segment_header::SIZE)
        .find(|header| read_u32(header, segment_header::KIND) == Some(SEGMENT_DYNAMIC))
    else {
        return Some(&[]);
    };
    let dynamic = segment_contents(file, header)?;
    let Some(address) = dynamic_value(dynamic, TAG_RELOCATIONS) else {
        return Some(&[]);
    };
    let size = dynamic_value(dynamic, TAG_RELOCATIONS_SIZE)?;
    segments.iter().find_map(|segment| {
        let offset = address.checked_sub(segment.address)?;
        part(segment.contents, offset, size)
    })
}

/// The value of the first entry with this tag.
fn dynamic_value(dynamic: &[u8], tag: u64) -> Option<u64> {
    dynamic
        .chunks_exact(DYNAMIC_ENTRY_SIZE)
        .take_while(|entry| read_u64(entry, 0) != Some(TAG_END))
        .find(|entry| read_u64(entry, 0) == Some(tag))
        .and_then(|entry| read_u64(entry, 8))
}

fn part(bytes: &[u8], offset: u64, size: u64) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    let end = usize::try_from(offset.checked_add(size)?).ok()?;
    bytes.get(start..end)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let field = bytes.get(offset..)?.first_chunk()?;
    Some(u16::from_le_bytes(*field))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let field = bytes.get(offset..)?.first_chunk()?;
    Some(u32::from_le_bytes(*field))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let field = bytes.get(offset..)?.first_chunk()?;
    Some(u64::from_le_bytes(*field))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    const LIMIT: u64 = 0x1_0000;

    const HEADERS: usize = 64;
    const LOADED: usize = HEADERS;
    const DYNAMIC: usize = HEADERS + segment_header::SIZE;
    const DYNAMIC_ENTRIES: usize = HEADERS + 2 * segment_header::SIZE;
    const RELOCATIONS: usize = DYNAMIC_ENTRIES + 3 * DYNAMIC_ENTRY_SIZE;
    const FILE_SIZE: usize = RELOCATIONS + RELOCATION_SIZE;

    /// Where the file is loaded, so that addresses differ from file offsets.
    const BASE: u64 = 0x2000;
    const MEMORY_SIZE: u64 = 0x1800;
    const RELOCATED: u64 = BASE + 0x1000;
    const TARGET: u64 = BASE + 0x40;

    /// A program with one loaded segment, which holds the whole file, and one
    /// relocation.
    fn program_file() -> Vec<u8> {
        let mut file = vec![0; FILE_SIZE];
        put_file_header(&mut file);
        put_loaded_segment(&mut file[LOADED..]);
        put_dynamic_segment(&mut file[DYNAMIC..]);
        put_dynamic_entries(&mut file[DYNAMIC_ENTRIES..]);
        put_relocation(&mut file[RELOCATIONS..]);
        file
    }

    fn put_file_header(header: &mut [u8]) {
        let kind = POSITION_INDEPENDENT.to_le_bytes();
        put(header, 0, IDENTITY);
        put(header, file_header::KIND, &kind);
        put(header, file_header::MACHINE, &X86_64.to_le_bytes());
        put_u64(header, file_header::ENTRY_POINT, BASE);
        put_u64(header, file_header::SEGMENT_TABLE, HEADERS as u64);
        header[file_header::SEGMENT_HEADER_SIZE] = segment_header::SIZE as u8;
        header[file_header::SEGMENT_COUNT] = 2;
    }

    fn put_loaded_segment(header: &mut [u8]) {
        header[segment_header::KIND] = SEGMENT_LOADED as u8;
        header[segment_header::FLAGS] = FLAG_WRITABLE as u8;
        put_u64(header, segment_header::ADDRESS, BASE);
        put_u64(header, segment_header::FILE_SIZE, FILE_SIZE as u64);
        put_u64(header, segment_header::MEMORY_SIZE, MEMORY_SIZE);
    }

    fn put_dynamic_segment(header: &mut [u8]) {
        let size = 3 * DYNAMIC_ENTRY_SIZE as u64;
        header[segment_header::KIND] = SEGMENT_DYNAMIC as u8;
        put_u64(header, segment_header::FILE_OFFSET, DYNAMIC_ENTRIES as u64);
        put_u64(header, segment_header::FILE_SIZE, size);
    }

    fn put_dynamic_entries(entries: &mut [u8]) {
        put_u64(entries, 0, TAG_RELOCATIONS);
        put_u64(entries, 8, BASE + RELOCATIONS as u64);
        put_u64(entries, 16, TAG_RELOCATIONS_SIZE);
        put_u64(entries, 24, RELOCATION_SIZE as u64);
    }

    fn put_relocation(relocation: &mut [u8]) {
        put_u64(relocation, 0, RELOCATED);
        put_u64(relocation, 8, RELOCATION_RELATIVE.into());
        put_u64(relocation, 16, TARGET);
    }

    fn put(file: &mut [u8], offset: usize, bytes: &[u8]) {
        file[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    fn put_u64(file: &mut [u8], offset: usize, number: u64) {
        put(file, offset, &number.to_le_bytes());
    }

    fn is_refused(file: &[u8], address_limit: u64) -> bool {
        Program::parse(file, address_limit).is_err_and(|errno| errno == Errno::NotExecutable)
    }

    /// Whether a program file is refused once the field at `offset` changes.
    fn is_refused_with(offset: usize, number: u64) -> bool {
        let mut file = program_file();
        put_u64(&mut file, offset, number);
        is_refused(&file, LIMIT)
    }

    #[test]
    fn a_program_is_read_completely() {
        let file = program_file();
        let program = Program::parse(&file, LIMIT).unwrap();
        assert_eq!(program.entry_point, BASE);
        assert_eq!(program.end(), BASE + MEMORY_SIZE);
        assert_eq!(
            program.segments,
            [Segment {
                address: BASE,
                size: MEMORY_SIZE,
                contents: &file,
                is_writable: true,
                is_executable: false,
            }]
        );
        assert_eq!(
            program.relocations,
            [Relocation {
                address: RELOCATED,
                target: TARGET,
            }]
        );
    }

    #[test]
    fn a_program_can_do_without_relocations() {
        let mut file = program_file();
        put_u64(&mut file, DYNAMIC_ENTRIES, TAG_END);
        let program = Program::parse(&file, LIMIT).unwrap();
        assert_eq!(program.relocations, []);
    }

    #[test]
    fn a_program_can_fill_the_whole_space() {
        let file = program_file();
        let end = BASE + MEMORY_SIZE;
        assert!(Program::parse(&file, end).is_ok());
        assert!(is_refused(&file, end - 1));
    }

    #[test]
    fn every_shorter_file_is_refused() {
        let file = program_file();
        for length in 0..file.len() {
            assert!(is_refused(&file[..length], LIMIT), "{length}");
        }
    }

    #[test]
    fn files_of_another_kind_are_refused() {
        for offset in [0, 4, 5, file_header::KIND, file_header::MACHINE] {
            let mut file = program_file();
            file[offset] += 1;
            assert!(is_refused(&file, LIMIT), "{offset}");
        }
    }

    #[test]
    fn addresses_outside_the_space_are_refused() {
        for number in [LIMIT, u64::MAX] {
            assert!(is_refused_with(file_header::ENTRY_POINT, number));
            assert!(is_refused_with(LOADED + segment_header::ADDRESS, number));
            assert!(is_refused_with(
                LOADED + segment_header::MEMORY_SIZE,
                number
            ));
            assert!(is_refused_with(RELOCATIONS, number));
        }
        assert!(is_refused_with(RELOCATIONS, LIMIT - 7));
    }

    #[test]
    fn parts_outside_the_file_are_refused() {
        for number in [FILE_SIZE as u64, u64::MAX] {
            assert!(is_refused_with(file_header::SEGMENT_TABLE, number));
            assert!(is_refused_with(
                LOADED + segment_header::FILE_OFFSET,
                number
            ));
            assert!(is_refused_with(
                DYNAMIC + segment_header::FILE_OFFSET,
                number
            ));
            assert!(is_refused_with(DYNAMIC + segment_header::FILE_SIZE, number));
            assert!(is_refused_with(DYNAMIC_ENTRIES + 8, number));
            assert!(is_refused_with(DYNAMIC_ENTRIES + 24, number));
        }
    }

    #[test]
    fn a_segment_smaller_than_its_contents_is_refused() {
        assert!(is_refused_with(
            LOADED + segment_header::MEMORY_SIZE,
            FILE_SIZE as u64 - 1
        ));
    }

    #[test]
    fn unknown_relocations_are_refused() {
        assert!(is_refused_with(RELOCATIONS + 8, 1));
    }
}
