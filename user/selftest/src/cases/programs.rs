//! What exec does with programs and their arguments.

use core::ptr;

use libsys::syscall::{sys_chdir, sys_close, sys_exec, sys_open, sys_sbrk, sys_write};
use libsys::{Errno, OpenFlags, Syscall, WaitStatus};

use super::{Case, cases};
use crate::check::{Failure, expect, failed_with, succeeds};
use crate::child::run_in_child;

pub const CASES: &[Case] = cases![
    smallest_program_runs,
    text_is_not_a_program,
    malformed_programs_are_refused,
    a_program_without_space_in_memory_is_refused,
    program_is_found_from_the_working_directory,
    many_arguments_arrive,
    too_many_arguments_are_refused,
];

const PROGRAM_PATH: &str = "/tmp/program";

const FILE_HEADER_SIZE: usize = 64;
const SEGMENT_HEADER_SIZE: usize = 56;
const CODE_START: usize = FILE_HEADER_SIZE + SEGMENT_HEADER_SIZE;
const PROGRAM_SIZE: usize = CODE_START + 7;

// Where a program's file has the fields that these cases change.
const ENTRY_POINT: usize = 24;
const SEGMENT_TABLE: usize = 32;
const SEGMENT_COUNT: usize = 56;
const SEGMENT_FILE_OFFSET: usize = FILE_HEADER_SIZE + 8;
const SEGMENT_ADDRESS: usize = FILE_HEADER_SIZE + 16;
const SEGMENT_FILE_SIZE: usize = FILE_HEADER_SIZE + 32;
const SEGMENT_MEMORY_SIZE: usize = FILE_HEADER_SIZE + 40;

/// The file of a program that exits with the number of its arguments.
struct ProgramFile([u8; PROGRAM_SIZE]);

impl ProgramFile {
    fn new() -> Self {
        const PROGRAM_64_BIT_LITTLE_ENDIAN: &[u8] = b"\x7FELF\x02\x01\x01";
        const POSITION_INDEPENDENT: u8 = 3;
        const X86_64: u8 = 62;
        const LOADED: u8 = 1;
        const READABLE_AND_EXECUTABLE: u8 = 5;
        /// `mov eax, <number>`, then `syscall`. The first argument of `exit`
        /// is in the register where a program finds its argument count.
        const EXIT: [u8; 7] = [0xB8, Syscall::Exit.number() as u8, 0, 0, 0, 0x0F, 0x05];

        Self([0; PROGRAM_SIZE])
            .with(0, PROGRAM_64_BIT_LITTLE_ENDIAN)
            .with(16, &[POSITION_INDEPENDENT])
            .with(18, &[X86_64])
            .with_number(ENTRY_POINT, CODE_START as u64)
            .with_number(SEGMENT_TABLE, FILE_HEADER_SIZE as u64)
            .with(54, &[SEGMENT_HEADER_SIZE as u8])
            .with(SEGMENT_COUNT, &[1])
            .with(FILE_HEADER_SIZE, &[LOADED])
            .with(FILE_HEADER_SIZE + 4, &[READABLE_AND_EXECUTABLE])
            .with_number(SEGMENT_FILE_SIZE, PROGRAM_SIZE as u64)
            .with_number(SEGMENT_MEMORY_SIZE, PROGRAM_SIZE as u64)
            .with(CODE_START, &EXIT)
    }

    fn with(mut self, offset: usize, bytes: &[u8]) -> Self {
        self.0[offset..offset + bytes.len()].copy_from_slice(bytes);
        self
    }

    fn with_number(self, offset: usize, number: u64) -> Self {
        self.with(offset, &number.to_le_bytes())
    }

    fn save(&self) -> Result<(), Failure> {
        save_program(&self.0)
    }
}

fn save_program(contents: &[u8]) -> Result<(), Failure> {
    let flags = OpenFlags::WRITE_ONLY | OpenFlags::CREATE | OpenFlags::TRUNCATE;
    let fd = succeeds("open", sys_open(PROGRAM_PATH, flags))?;
    let written = succeeds("write", sys_write(fd, contents))?;
    let _ = succeeds("close", sys_close(fd))?;
    expect(written == contents.len(), "write takes every byte")
}

fn expect_refusal() -> Result<(), Failure> {
    expect(
        failed_with(sys_exec(PROGRAM_PATH, ptr::null()), Errno::NotExecutable),
        "exec reports that the file is not a program",
    )
}

/// Runs the program at `path` in a child process.
fn run(path: &str, argv: *const *const u8) -> Result<WaitStatus, Failure> {
    run_in_child(|| {
        let _ = sys_exec(path, argv);
        u8::MAX
    })
}

fn smallest_program_runs() -> Result<(), Failure> {
    ProgramFile::new().save()?;
    let status = run(PROGRAM_PATH, ptr::null())?;
    expect(status == WaitStatus::Exited(0), "the program runs")
}

fn text_is_not_a_program() -> Result<(), Failure> {
    save_program(b"not a program")?;
    expect_refusal()
}

fn malformed_programs_are_refused() -> Result<(), Failure> {
    /// Beyond the memory that a program gets, but not beyond what the CPU
    /// lets programs use.
    const FAR_AWAY: u64 = 1 << 40;
    /// Where the stack lies, in the last page below 2 GiB - 64 KiB.
    const IN_THE_STACK: u64 = 0x7FFE_F000;

    let changes = [
        (ENTRY_POINT, FAR_AWAY),
        (ENTRY_POINT, u64::MAX),
        (SEGMENT_TABLE, PROGRAM_SIZE as u64),
        (SEGMENT_TABLE, u64::MAX - 8),
        (SEGMENT_FILE_OFFSET, 1),
        (SEGMENT_FILE_OFFSET, u64::MAX - 8),
        (SEGMENT_ADDRESS, IN_THE_STACK),
        (SEGMENT_ADDRESS, FAR_AWAY),
        (SEGMENT_ADDRESS, u64::MAX - 8),
        (SEGMENT_FILE_SIZE, u64::MAX),
        (SEGMENT_MEMORY_SIZE, 1),
        (SEGMENT_MEMORY_SIZE, FAR_AWAY),
        (SEGMENT_MEMORY_SIZE, u64::MAX),
    ];
    for (field, number) in changes {
        ProgramFile::new().with_number(field, number).save()?;
        expect_refusal()?;
    }
    Ok(())
}

fn a_program_without_space_in_memory_is_refused() -> Result<(), Failure> {
    const PIECE: [u8; 4096] = [0; 4096];
    const PIECE_COUNT: usize = 64;
    /// Less than the program needs, so it still has no space without it.
    const SPARE_MEMORY: isize = 64 * 1024;

    save_program(&PIECE)?;
    let append = OpenFlags::WRITE_ONLY | OpenFlags::APPEND;
    let fd = succeeds("open", sys_open(PROGRAM_PATH, append))?;
    for _ in 1..PIECE_COUNT {
        let _ = succeeds("write", sys_write(fd, &PIECE))?;
    }
    while !sys_sbrk(SPARE_MEMORY).is_null() {}
    expect(!sys_sbrk(-SPARE_MEMORY).is_null(), "the heap shrinks")?;

    expect(
        failed_with(sys_exec(PROGRAM_PATH, ptr::null()), Errno::NoMemory),
        "exec reports that there is no memory left",
    )
}

fn program_is_found_from_the_working_directory() -> Result<(), Failure> {
    ProgramFile::new().save()?;
    let _ = succeeds("chdir", sys_chdir("/tmp"))?;
    let status = run("program", ptr::null())?;
    expect(status == WaitStatus::Exited(0), "the program runs")
}

fn many_arguments_arrive() -> Result<(), Failure> {
    const COUNT: usize = 200;
    let mut argv = [c"argument".as_ptr().cast(); COUNT + 1];
    argv[COUNT] = ptr::null();
    ProgramFile::new().save()?;
    let status = run(PROGRAM_PATH, argv.as_ptr())?;
    expect(
        status == WaitStatus::Exited(COUNT as u8),
        "the program counts every argument",
    )
}

/// These are longer than a program's whole stack.
fn too_many_arguments_are_refused() -> Result<(), Failure> {
    let mut text = [b'x'; 4000];
    text[3999] = 0;
    let mut argv = [text.as_ptr(); 33];
    argv[32] = ptr::null();
    ProgramFile::new().save()?;
    expect(
        failed_with(
            sys_exec(PROGRAM_PATH, argv.as_ptr()),
            Errno::ArgumentsTooLong,
        ),
        "exec reports that the arguments are too long",
    )
}
