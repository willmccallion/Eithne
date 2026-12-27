//! Replacing the program of a process.

use alloc::vec;
use alloc::vec::Vec;

use abi::{Errno, OpenFlags};
use kernel_core::arguments::ArgumentBlock;

use super::loader::{self, LoadedProgram};
use crate::arch::paging::load_page_tables;
use crate::arch::trap_frame::TrapFrame;
use crate::fs::vfs;
use crate::sched;

/// Give the current process the program at `path`. Returns the registers that
/// it starts with. If this fails, the old program can go on.
pub fn exec(path: &str, arguments: &[Vec<u8>]) -> Result<TrapFrame, Errno> {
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

/// Give the current task the memory of a new program.
fn switch_program(program: LoadedProgram) -> Result<(), Errno> {
    sched::with_current_task(|task| {
        // SAFETY: the task owns the tables from here on, and they map the kernel.
        unsafe { load_page_tables(program.memory.cr3()) };
        task.aspace = Some(program.memory);
        task.heap = Some(program.heap);
        if let Some(signals) = task.signals.as_mut() {
            signals.forget_handlers();
        }
        Ok(())
    })
}

/// The contents of the file at `path`.
fn read_file(path: &str) -> Result<Vec<u8>, Errno> {
    let size = vfs::stat(path)?.size as usize;
    let mut contents = vec![0; size];
    let file = vfs::open(path, OpenFlags::READ_ONLY)?;
    let outcome = vfs::read(file, &mut contents);
    vfs::close(file)?;
    contents.truncate(outcome?);
    Ok(contents)
}
