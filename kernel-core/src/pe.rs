//! Reads the headers of the kernel's own file, a PE image, which UEFI loads
//! together with the rest of it.

use crate::little_endian::{read_u16, read_u32};

/// Where the file says where its image header is.
const IMAGE_HEADER_OFFSET: usize = 0x3C;

/// The start of the image header.
const SIGNATURE: &[u8] = b"PE\0\0";

/// Where the image header has the fields used here.
mod image_header {
    pub const SECTION_COUNT: usize = 6;
    pub const OPTIONAL_HEADER_SIZE: usize = 20;
    /// Its size without the optional header, which the section table follows.
    pub const SIZE: usize = 24;
}

/// Where a section header has the fields used here.
mod section_header {
    pub const MEMORY_SIZE: usize = 8;
    pub const OFFSET: usize = 12;
    pub const FLAGS: usize = 36;
    pub const SIZE: usize = 40;
}

const FLAG_EXECUTABLE: u32 = 1 << 29;
const FLAG_WRITABLE: u32 = 1 << 31;

/// A part of the image in memory, which starts at a page of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    /// How far it is from the start of the image.
    pub offset: u32,
    /// The size in bytes.
    pub size: u32,
    /// Whether the kernel writes to it.
    pub is_writable: bool,
    /// Whether it has code.
    pub is_executable: bool,
}

impl Section {
    fn parse(header: &[u8]) -> Option<Self> {
        let flags = read_u32(header, section_header::FLAGS)?;
        Some(Self {
            offset: read_u32(header, section_header::OFFSET)?,
            size: read_u32(header, section_header::MEMORY_SIZE)?,
            is_writable: flags & FLAG_WRITABLE != 0,
            is_executable: flags & FLAG_EXECUTABLE != 0,
        })
    }
}

/// The sections of an image that starts with `headers`, or `None` if those are
/// not complete.
#[must_use]
pub fn sections(headers: &[u8]) -> Option<impl Iterator<Item = Section>> {
    let start = read_u32(headers, IMAGE_HEADER_OFFSET)? as usize;
    let header = headers.get(start..)?;
    if !header.starts_with(SIGNATURE) {
        return None;
    }
    let count = usize::from(read_u16(header, image_header::SECTION_COUNT)?);
    let optional_size = usize::from(read_u16(header, image_header::OPTIONAL_HEADER_SIZE)?);
    let table = header
        .get(image_header::SIZE + optional_size..)?
        .get(..count * section_header::SIZE)?;
    Some(
        table
            .chunks_exact(section_header::SIZE)
            .filter_map(Section::parse),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    const IMAGE_HEADER: usize = 0x80;
    const OPTIONAL_HEADER_SIZE: u8 = 0xF0;
    const SECTIONS: usize = IMAGE_HEADER + image_header::SIZE + OPTIONAL_HEADER_SIZE as usize;

    const CODE: Section = Section {
        offset: 0x1000,
        size: 0x2345,
        is_writable: false,
        is_executable: true,
    };
    const VARIABLES: Section = Section {
        offset: 0x4000,
        size: 0x10,
        is_writable: true,
        is_executable: false,
    };

    fn headers() -> Vec<u8> {
        let mut headers = vec![0; SECTIONS];
        headers[IMAGE_HEADER_OFFSET] = IMAGE_HEADER as u8;
        headers[IMAGE_HEADER..][..SIGNATURE.len()].copy_from_slice(SIGNATURE);
        headers[IMAGE_HEADER + image_header::SECTION_COUNT] = 2;
        headers[IMAGE_HEADER + image_header::OPTIONAL_HEADER_SIZE] = OPTIONAL_HEADER_SIZE;
        headers.extend(section_header(CODE, FLAG_EXECUTABLE));
        headers.extend(section_header(VARIABLES, FLAG_WRITABLE));
        headers
    }

    fn section_header(section: Section, flags: u32) -> [u8; section_header::SIZE] {
        let mut header = [0; section_header::SIZE];
        for (offset, field) in [
            (section_header::MEMORY_SIZE, section.size),
            (section_header::OFFSET, section.offset),
            (section_header::FLAGS, flags),
        ] {
            header[offset..][..4].copy_from_slice(&field.to_le_bytes());
        }
        header
    }

    #[test]
    fn sections_say_what_they_are_for() {
        let headers = headers();
        let found: Vec<Section> = sections(&headers).unwrap().collect();
        assert_eq!(found, [CODE, VARIABLES]);
    }

    #[test]
    fn incomplete_headers_are_refused() {
        let headers = headers();
        for length in 0..headers.len() {
            assert!(sections(&headers[..length]).is_none(), "{length}");
        }
    }

    #[test]
    fn files_of_another_kind_are_refused() {
        let mut headers = headers();
        headers[IMAGE_HEADER] += 1;
        assert!(sections(&headers).is_none());
    }
}
