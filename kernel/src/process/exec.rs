//! Replacing the program of a process.

use alloc::vec::Vec;

use abi::{Errno, FileType, OpenFlags};
use kernel_core::arguments::ArgumentBlock;
use kernel_core::path::AbsolutePath;

use super::loader::{self, LoadedProgram};
use super::with_current_process;
use crate::arch::paging::load_page_tables;
use crate::arch::trap_frame::TrapFrame;
use crate::fs::NodeFile;

/// Give the current process the program at `path`. Returns the registers that
/// it starts with. If this fails, the old program can go on.
pub fn exec(path: &AbsolutePath, arguments: &[Vec<u8>]) -> Result<TrapFrame, Errno> {
    let mut program = loader::load(&read_file(path)?)?;
    let block = ArgumentBlock::new(arguments, program.stack_top);
    program.memory.write(block.start, &block.bytes)?;

    let first_frame = TrapFrame {
        rdi: arguments.len() as u64,
        rsi: block.start.as_u64(),
        ..TrapFrame::user(program.entry_point, block.start)
    };
    switch_program(program)?;
    Ok(first_frame)
}

/// Give the current process the memory of a new program.
fn switch_program(program: LoadedProgram) -> Result<(), Errno> {
    with_current_process(|process| {
        // SAFETY: the process owns the tables from here on, and they map the
        // kernel.
        unsafe { load_page_tables(program.memory.cr3()) };
        process.memory = program.memory;
        process.heap = program.heap;
        process.signals.forget_handlers();
        Ok(())
    })
}

/// The contents of the file at `path`.
fn read_file(path: &AbsolutePath) -> Result<Vec<u8>, Errno> {
    let file = NodeFile::open(path, OpenFlags::READ_ONLY)?;
    let stat = file.stat()?;
    if stat.file_type != FileType::Regular {
        return Err(Errno::NotExecutable);
    }
    let size = stat.size as usize;
    let mut contents = Vec::new();
    contents
        .try_reserve_exact(size)
        .map_err(|_| Errno::NoMemory)?;
    contents.resize(size, 0);
    let length = file.read(&mut contents)?;
    contents.truncate(length);
    Ok(contents)
}
