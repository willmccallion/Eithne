//! x86_64 SYSCALL/SYSRET fast system call interface.
//!
//! SYSCALL saves RIP → RCX, RFLAGS → R11, then jumps to LSTAR.
//! SYSRET restores RIP ← RCX, RFLAGS ← R11, and returns to ring 3.
//!
//! Calling convention (Linux-compatible):
//!   RAX = syscall number
//!   RDI, RSI, RDX, R10, R8, R9 = arguments 1-6
//!   RAX = return value (negative errno on error)

extern crate alloc;

use core::arch::global_asm;

use abi::{Errno, OpenFlags, Syscall, SyscallResult, encode_result};

use super::gdt::{KERNEL_CS, SYSRET_SELECTOR_BASE, USER_CS, USER_DS};
use crate::ipc::signal::{deliver_pending_signal, do_sigreturn};
use crate::syscall::dispatch::{copy_path_from_user, dispatch};

// MSR addresses
const MSR_STAR: u32 = 0xC000_0081;
const MSR_LSTAR: u32 = 0xC000_0082;
const MSR_SFMASK: u32 = 0xC000_0084;
const MSR_EFER: u32 = 0xC000_0080;

// EFER.SCE bit — enables SYSCALL/SYSRET
const EFER_SCE: u64 = 1 << 0;

// RFLAGS bits to mask on syscall entry (IF=1<<9, DF=1<<10, TF=1<<8)
// We clear IF so we enter the handler with interrupts disabled, then
// re-enable them in the Rust dispatcher after saving state.
const SFMASK: u64 = (1 << 9) | (1 << 10) | (1 << 8);

/// Read a model-specific register.
#[inline]
unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack),
        );
    }
    ((hi as u64) << 32) | lo as u64
}

/// Write a model-specific register.
#[inline]
unsafe fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack),
        );
    }
}

/// Initialize the SYSCALL/SYSRET machinery.
///
/// Must be called after GDT is loaded.
pub fn init() {
    unsafe {
        // Enable SCE in EFER.
        let efer = rdmsr(MSR_EFER);
        wrmsr(MSR_EFER, efer | EFER_SCE);

        // STAR layout (bits):
        //   [63:48] SYSRET CS/SS base  → user CS = this + 16, user SS = this + 8
        //   [47:32] SYSCALL CS/SS base → kernel CS = this, kernel SS = this + 8
        let star = (u64::from(SYSRET_SELECTOR_BASE) << 48) | (u64::from(KERNEL_CS) << 32);
        wrmsr(MSR_STAR, star);

        // LSTAR = address of our syscall entry stub.
        wrmsr(MSR_LSTAR, syscall_entry as *const () as usize as u64);

        // SFMASK: bits set here are cleared in RFLAGS on syscall entry.
        wrmsr(MSR_SFMASK, SFMASK);
    }

    crate::println!(
        "[syscall] SYSCALL/SYSRET enabled, LSTAR={:#x}",
        syscall_entry as *const () as usize
    );
}

//
// On SYSCALL entry the CPU has:
//   RCX = saved user RIP
//   R11 = saved user RFLAGS
//   CS/SS  = kernel selectors (from STAR)
//   RSP    = still the USER stack — we must switch to kernel stack immediately
//   RFLAGS = cleared per SFMASK (IF=0, so we're non-preemptible)
//
// We need a per-CPU kernel stack pointer.  For now (single-CPU) we use a
// static scratch location.  The real implementation will store this in the
// TSS RSP0 or a per-CPU GS-base variable.
//
// Register usage:
//   RAX  = syscall number (in), return value (out)
//   RDI, RSI, RDX, R10, R8, R9 = arguments
//   RCX  = saved RIP (must be preserved for SYSRET)
//   R11  = saved RFLAGS (must be preserved for SYSRET)

global_asm!(
    ".align 16",
    ".globl syscall_entry",
    "syscall_entry:",
    // Save user RSP to a scratch variable without clobbering any GPR.
    // (Using a register like R15 as scratch would corrupt its value —
    //  user code legitimately keeps data in callee-saved registers
    //  across syscalls.)
    "mov qword ptr [rip + {USER_RSP}], rsp",
    // Switch to kernel stack.
    "mov rsp, qword ptr [rip + {KSTACK_TOP}]",
    // Build a syscall frame on the kernel stack:
    //   [ss, user_rsp, rflags, cs, rip] — mirrors iretq frame layout
    //   then error_code + vector slots, then all GPRs
    "push {USER_DS}",
    "push qword ptr [rip + {USER_RSP}]", // user RSP
    "push r11",      // user RFLAGS (saved by CPU)
    "push {USER_CS}",
    "push rcx",      // user RIP (saved by CPU)
    "push 0",        // error_code slot
    "push 0xfe",     // vector = 0xFE (syscall pseudo-vector)
    "push rax",      // rax (syscall number)
    "push rbx",
    "push rcx",      // user RIP copy
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",      // user RFLAGS copy
    "push r12",
    "push r13",
    "push r14",
    "push r15",      // original R15 (preserved)
    // Re-enable interrupts now that we're on the kernel stack.
    "sti",
    // Call the Rust dispatcher: syscall_dispatch(frame: &mut SyscallFrame)
    // MS ABI: first arg in RCX.
    "mov rcx, rsp",
    "sub rsp, 32",
    "call {dispatch}",
    "add rsp, 32",
    // Disable interrupts before touching user state.
    "cli",
    // Restore GPRs from frame (RAX = return value written by dispatcher).
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",    // restore R11 = user RFLAGS for SYSRET
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",    // restore RCX = user RIP for SYSRET
    "pop rbx",
    "pop rax",    // return value
    "add rsp, 16", // skip vector + error_code
    "pop rcx",    // user RIP  → RCX for SYSRET
    "add rsp, 8", // skip CS slot
    "pop r11",    // user RFLAGS → R11 for SYSRET
    "pop rsp",    // restore user RSP
    // SYSRET to 64-bit user code (REX.W prefix).
    "sysretq",
    USER_DS    = const USER_DS,
    USER_CS    = const USER_CS,
    dispatch   = sym syscall_dispatch,
    KSTACK_TOP = sym SYSCALL_KSTACK_TOP,
    USER_RSP   = sym SYSCALL_USER_RSP,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// Scratch storage for the kernel RSP used on syscall entry.
///
/// Set by `set_syscall_stack` after each task switch.  In a multi-CPU kernel
/// this would be per-CPU (GS-relative).
#[unsafe(no_mangle)]
pub static mut SYSCALL_KSTACK_TOP: u64 = 0;

/// Scratch storage for the user RSP during syscall entry.
///
/// The entry stub saves the user RSP here (without clobbering any GPR)
/// before switching to the kernel stack.  In a multi-CPU kernel this
/// would be per-CPU (GS-relative).
#[unsafe(no_mangle)]
static mut SYSCALL_USER_RSP: u64 = 0;

/// Update the kernel stack pointer used by the syscall entry stub and the
/// TSS RSP0 used by hardware interrupts from ring 3.
///
/// Called from the scheduler whenever we switch to a new task, so that
/// both syscalls and interrupts from user mode land on the correct kernel
/// stack.
pub fn set_syscall_stack(rsp_top: u64) {
    unsafe {
        SYSCALL_KSTACK_TOP = rsp_top;
    }
    super::gdt::set_rsp0(rsp_top);
}

/// Register state saved on the kernel stack by `syscall_entry`.
/// Layout must match the push sequence above exactly.
#[repr(C)]
pub struct SyscallFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64, // user RFLAGS
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64, // user RIP
    pub rbx: u64,
    pub rax: u64, // syscall number / return value
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64, // user RIP (for iretq compat)
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64, // user RSP
    pub ss: u64,
}

impl SyscallFrame {
    const fn arguments(&self) -> [usize; 6] {
        [
            self.rdi as usize,
            self.rsi as usize,
            self.rdx as usize,
            self.r10 as usize,
            self.r8 as usize,
            self.r9 as usize,
        ]
    }
}

#[unsafe(no_mangle)]
extern "C" fn syscall_dispatch(frame: &mut SyscallFrame) {
    let result = match Syscall::from_number(frame.rax as usize) {
        None => Err(Errno::InvalidSyscall),
        Some(Syscall::Fork) => fork(frame),
        Some(Syscall::Execve) => exec(frame),
        Some(Syscall::SigReturn) => {
            // This restores every register, so RAX must not be overwritten.
            do_sigreturn(frame);
            return;
        }
        Some(call) => dispatch(call, &frame.arguments()),
    };
    frame.rax = encode_result(result) as u64;
    deliver_pending_signal(frame);
}

/// RFLAGS with interrupts enabled + reserved bit 1.
const USER_RFLAGS: u64 = 0x202;
/// Pseudo-vector number for user tasks created via fork (not a real IRQ).
const USER_TASK_VECTOR: u64 = 0xFD;

fn fork(parent_frame: &SyscallFrame) -> SyscallResult {
    use crate::mm::addr::phys_to_virt;
    use crate::mm::frame;
    use crate::mm::page::PAGE_SIZE;
    use crate::sched::context::{InterruptFrame, TaskStack};
    use crate::sched::process::{Task, TaskState};

    // Gather info from the current (parent) task under the scheduler lock.
    let result = crate::sched::with_scheduler(|guard| {
        let Some(cur) = guard.current_task_mut() else {
            return Err(Errno::NoMemory);
        };

        let parent_id = cur.id;

        // Clone address space.
        let aspace = match cur.aspace.as_ref() {
            Some(a) => match a.clone_user_pages() {
                Ok(child) => child,
                Err(_) => return Err(Errno::NoMemory),
            },
            None => return Err(Errno::InvalidArgument),
        };

        // Clone FD table.
        let fdt = match cur.fd_table.as_ref() {
            Some(f) => f.clone_table(),
            None => crate::sched::fd::FdTable::new_with_stdio(),
        };

        // Clone signal state (inherit dispositions and blocked mask, clear pending).
        let sig_state = cur.signals.as_ref().map(|s| {
            let mut cloned = s.clone();
            cloned.pending = 0; // child starts with no pending signals
            cloned
        });

        // Clone cwd.
        let child_cwd = cur.cwd.clone();

        // Clone program break.
        let child_brk = cur.brk;

        Ok((parent_id, aspace, fdt, sig_state, child_cwd, child_brk))
    });

    let (parent_id, child_aspace, child_fdt, child_signals, child_cwd, child_brk) = match result {
        Some(Ok(v)) => v,
        Some(Err(errno)) => return Err(errno),
        None => return Err(Errno::NoMemory),
    };

    // Allocate child kernel stack.
    let kernel_stack_pages = TaskStack::STACK_PAGES;
    let Some(kstack_phys) = frame::alloc_pages(crate::mm::page::pages_to_order(kernel_stack_pages))
    else {
        return Err(Errno::NoMemory);
    };
    let kstack_base = phys_to_virt(kstack_phys);
    let kstack_top = kstack_base.offset((kernel_stack_pages * PAGE_SIZE) as u64);

    // Copy the parent's SyscallFrame to the top of the child's kernel stack
    // as an InterruptFrame (same layout). Set child's RAX = 0 (fork returns 0 in child).
    let child_frame_ptr = (kstack_top.as_u64() - core::mem::size_of::<InterruptFrame>() as u64)
        as *mut InterruptFrame;
    unsafe {
        child_frame_ptr.write(InterruptFrame {
            r15: parent_frame.r15,
            r14: parent_frame.r14,
            r13: parent_frame.r13,
            r12: parent_frame.r12,
            r11: parent_frame.r11,
            r10: parent_frame.r10,
            r9: parent_frame.r9,
            r8: parent_frame.r8,
            rbp: parent_frame.rbp,
            rdi: parent_frame.rdi,
            rsi: parent_frame.rsi,
            rdx: parent_frame.rdx,
            rcx: parent_frame.rcx,
            rbx: parent_frame.rbx,
            rax: 0, // child gets 0 from fork
            vector: USER_TASK_VECTOR,
            error_code: 0,
            rip: parent_frame.rip,
            cs: USER_CS.into(),
            rflags: USER_RFLAGS,
            rsp: parent_frame.rsp,
            ss: USER_DS.into(),
        });
    }

    // Build child Task and add to scheduler.
    let Some(child_id) = crate::sched::alloc_id() else {
        return Err(Errno::NoMemory);
    };

    let child_task = Task {
        id: child_id,
        state: TaskState::Ready,
        saved_rsp: child_frame_ptr as u64,
        stack: TaskStack::from_raw(kstack_base, kernel_stack_pages),
        name: "forked",
        aspace: Some(child_aspace),
        kstack_top: kstack_top.as_u64(),
        fd_table: Some(child_fdt),
        parent: Some(parent_id),
        exit_code: None,
        signals: child_signals,
        cwd: child_cwd,
        brk: child_brk,
    };

    crate::sched::add_task(child_task);

    Ok(child_id.0 as usize)
}

/// Maximum number of arguments passed to exec.
const ARGV_MAX: usize = 64;
/// Maximum length of a single argument string.
const ARG_LEN_MAX: usize = 4096;

/// Copy a NULL-terminated argv array from user space.
///
/// Each entry is a pointer to a NUL-terminated C string. The array itself
/// is terminated by a NULL pointer. Returns an empty Vec if `argv_ptr` is 0.
fn copy_argv_from_user(argv_ptr: usize) -> Result<alloc::vec::Vec<alloc::string::String>, Errno> {
    use alloc::string::String;
    use alloc::vec::Vec;

    /// Kernel virtual address boundary.
    const KERNEL_SPACE: usize = 0xFFFF_8000_0000_0000;

    if argv_ptr == 0 {
        return Ok(Vec::new());
    }

    if argv_ptr >= KERNEL_SPACE {
        return Err(Errno::InvalidArgument);
    }

    let mut args = Vec::new();
    let array = argv_ptr as *const usize;

    for i in 0..ARGV_MAX {
        let entry_addr = argv_ptr + i * core::mem::size_of::<usize>();
        if entry_addr >= KERNEL_SPACE {
            return Err(Errno::InvalidArgument);
        }
        let str_ptr = unsafe { *((array as usize + i * 8) as *const usize) };
        if str_ptr == 0 {
            break;
        }
        match crate::syscall::dispatch::copy_path_from_user(str_ptr) {
            Ok(s) => {
                if s.len() > ARG_LEN_MAX {
                    return Err(Errno::InvalidArgument);
                }
                args.push(s);
            }
            Err(_) => return Err(Errno::InvalidArgument),
        }
    }

    Ok(args)
}

/// Marshal argv strings onto the user stack and return (new_rsp, argc, argv_ptr).
///
/// Layout (growing downward from stack_top):
///   [string bytes: "prog\0", "arg1\0", ...]
///   [padding to 8-byte alignment]
///   [argv[0] ptr] [argv[1] ptr] ... [NULL ptr]
///   [16-byte alignment padding]  <-- new RSP
fn marshal_argv_on_stack(stack_top: u64, args: &[alloc::string::String]) -> (u64, usize, u64) {
    if args.is_empty() {
        return (stack_top, 0, 0);
    }

    let argc = args.len();
    let mut sp = stack_top;

    // Phase 1: Write string bytes (including NUL terminators) below stack_top.
    let mut string_addrs = [0u64; ARGV_MAX];
    for (i, arg) in args.iter().enumerate() {
        let bytes = arg.as_bytes();
        let len = bytes.len() + 1; // +1 for NUL
        sp -= len as u64;
        let dst = sp as *mut u8;
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            *dst.add(bytes.len()) = 0; // NUL terminator
        }
        string_addrs[i] = sp;
    }

    // Phase 2: Align to 8 bytes.
    sp &= !7;

    // Phase 3: Write the argv pointer array (argc + 1 entries for NULL terminator).
    let ptrs_size = ((argc + 1) * 8) as u64;
    sp -= ptrs_size;
    // Align to 16 bytes (ABI requirement for RSP).
    sp &= !15;

    let argv_ptr = sp;
    let arr = sp as *mut u64;
    for (i, &addr) in string_addrs[..argc].iter().enumerate() {
        unsafe {
            *arr.add(i) = addr;
        }
    }
    unsafe {
        *arr.add(argc) = 0;
    } // NULL terminator

    (sp, argc, argv_ptr)
}

fn exec(frame: &mut SyscallFrame) -> SyscallResult {
    use crate::elf::loader;
    use crate::elf::parser::Elf64Info;

    let path_ptr = frame.rdi as usize;
    let argv_ptr = frame.rsi as usize;

    // The old address space is still active, so its strings are readable.
    let path = copy_path_from_user(path_ptr)?;
    let argv = copy_argv_from_user(argv_ptr)?;

    let file_data = read_file_from_vfs(path.as_str())?;
    let elf = Elf64Info::parse(file_data.as_slice()).map_err(|_| Errno::NotExecutable)?;
    let loaded = loader::load_elf(&elf).map_err(|_| Errno::NoMemory)?;

    // Close close-on-exec FDs and swap address space.
    // Extract cloexec FdKinds under the scheduler lock, then close them
    // outside to avoid lock ordering issues (pipe_close may wake tasks).
    let cloexec_fds = crate::sched::with_current_task(|task| {
        let fds = if let Some(ref mut fdt) = task.fd_table {
            fdt.close_cloexec()
        } else {
            alloc::vec::Vec::new()
        };

        // Replace address space (old one is dropped, freeing pages).
        task.aspace = Some(loaded.aspace);

        // Set the new program break.
        task.brk = loaded.brk;

        // POSIX exec: reset caught signals to SIG_DFL, clear pending.
        // SIG_IGN dispositions are preserved across exec.
        if let Some(ref mut sig) = task.signals {
            for action in &mut sig.actions {
                if let crate::ipc::signal::SigAction::Handler(_) = *action {
                    *action = crate::ipc::signal::SigAction::Default;
                }
            }
            sig.pending = 0;
        }

        Ok(fds)
    })?;
    // Scheduler lock dropped — safe to close pipes/VFS handles.
    for kind in cloexec_fds {
        match kind {
            crate::sched::fd::FdKind::Vfs(h) => {
                let _ = crate::fs::vfs::close(h);
            }
            crate::sched::fd::FdKind::Pipe(h) => {
                crate::ipc::pipe::pipe_close(h);
            }
        }
    }

    // Activate the new address space.
    let new_cr3 = crate::sched::with_current_task(|task| {
        Ok(task.aspace.as_ref().map_or(0, |a| a.cr3().as_u64()))
    })
    .unwrap_or(0);
    if new_cr3 != 0 {
        unsafe {
            core::arch::asm!("mov cr3, {}", in(reg) new_cr3, options(nomem, nostack));
        }
    }

    // Marshal argv onto the new user stack (address space is now active).
    let (new_rsp, argc, argv_user_ptr) = marshal_argv_on_stack(loaded.stack_top, &argv);

    // Update the frame to jump to the new entry point.
    frame.rip = loaded.entry_point;
    frame.rsp = new_rsp;
    frame.rflags = USER_RFLAGS;
    frame.cs = USER_CS.into();
    frame.ss = USER_DS.into();
    frame.rax = 0;
    // Clear all GPRs for a clean environment.
    frame.rbx = 0;
    frame.rcx = loaded.entry_point; // RCX = RIP for sysret path
    frame.rdx = 0;
    frame.rsi = argv_user_ptr;
    frame.rdi = argc as u64;
    frame.rbp = 0;
    frame.r8 = 0;
    frame.r9 = 0;
    frame.r10 = 0;
    frame.r11 = USER_RFLAGS; // R11 = RFLAGS for sysret path
    frame.r12 = 0;
    frame.r13 = 0;
    frame.r14 = 0;
    frame.r15 = 0;
    Ok(0)
}

/// Read an entire file into a Vec<u8> via the VFS.
fn read_file_from_vfs(path: &str) -> Result<alloc::vec::Vec<u8>, Errno> {
    let handle = crate::fs::vfs::open(path, OpenFlags::READ_ONLY)?;

    // Get file size via stat.
    let stat = crate::fs::vfs::stat(path)?;
    let size = stat.size as usize;

    let mut data = alloc::vec![0u8; size];
    let mut offset = 0;
    while offset < size {
        let n = crate::fs::vfs::read(handle, &mut data[offset..])?;
        if n == 0 {
            break;
        }
        offset += n;
    }
    crate::fs::vfs::close(handle)?;

    Ok(data)
}
