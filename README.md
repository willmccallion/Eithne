# Eithne

A small operating system for x86_64, written in Rust. It boots from UEFI firmware into a
shell, and runs each program in its own address space.

```
[boot] eithne
[disk] 00:03.0 has 131072 blocks
[boot] 31115 pages of memory are free

eithne:/$ ls /bin | cat
cat
ls
mkdir
...
```

The kernel is under 113 KiB. The boot tests run on a machine with 48 MiB of memory, of
which 41 MiB are free once the shell starts.

## Running it

The dev shell has everything that is needed: the Rust toolchain, QEMU and its firmware, and
e2fsprogs to make and check disks.

```bash
direnv allow                      # or `nix develop`
cargo run --release               # boot with the console in this terminal
cargo run --release -- window     # boot with a window for the screen
cargo run --release -- check      # check formatting, lints, host tests and the kernel's size
cargo run --release -- boot-test  # boot, run the self-test and type into the shell
```

`poweroff` turns the machine off, which ends QEMU. To quit QEMU from the outside, press
Ctrl-B, let go, then press X. In tmux with its default prefix, press Ctrl-B twice, then X.

Your files are on `disk.img`, which the first boot creates. Every boot checks it and puts the
new programs in its `/bin`; all else on it stays as you left it. To start over, delete it.
It holds an ordinary ext2 file system, so while eithne is off, Linux can use it too:

```bash
debugfs -R 'ls -l /home' disk.img  # look inside
sudo mount -o loop disk.img /mnt   # or mount it
```

## What it does

- **Processes:** `fork`, `execve`, `wait4`, signals with handlers, and a scheduler that
  gives each task a turn. Tasks can be interrupted at any time outside the kernel's locks.
- **Files:** an ext2 filesystem on a virtio disk at `/`, one in memory at `/tmp`, and devices
  at `/dev`: `console` is the keyboard, serial port and screen, and `disk` is the whole disk,
  which programs can only read. Pipes and open files are shared between processes the way
  Unix does it.
- **Memory:** each process has its own page tables, a heap that grows with `brk`, and a
  stack that takes up memory as it is used. After a `fork`, both processes share their
  memory until one writes to it. A fault in a program ends that program, not the kernel.
- **Shell:** pipelines, `<`, `>` and `>>`, and tab completion. Ctrl+C ends all commands of
  the running line, also those that never read the keyboard.

System calls have the numbers of their Linux equivalents, but not always the same
arguments; `abi` describes them. There is one CPU, and no network. Files have no owners,
permissions or times. Memory past the first 512 GiB is not used.

## How it is divided

| Folder | What is in it |
|---|---|
| `abi` | What the kernel and programs agree on: system calls, errors, signals, file types |
| `kernel` | The kernel |
| `kernel-core` | The parts of the kernel that do not need the hardware, so their tests run on the host |
| `user/libsys` | What programs call the kernel with |
| `user/heap` | The memory allocator of programs, after Doug Lea's malloc |
| `user/init` | The first program, which starts a new shell when one ends |
| `user/shell`, `user/bin` | The shell and the other programs |
| `user/selftest` | Another first program, which tests the kernel from the outside |
| `boot-tests` | Boots eithne in QEMU, and checks what it prints |
| `xtask` | What `cargo run` runs: builds, boots and checks everything |

In `kernel/src`:

| Folder | What is in it |
|---|---|
| `arch/x86_64` | All assembly, page tables, interrupts, and the way in and out of the kernel |
| `boot` | From the firmware to the first program |
| `mm` | Page frames, the kernel's heap, and checked access to a program's memory |
| `sched` | Tasks, taking turns, and waiting |
| `process` | `fork`, `execve`, exit and signals |
| `fs` | Open files, pipes, and the filesystems at `/`, `/tmp` and `/dev` |
| `drivers` | PCI, the virtio disk, the screen, and input |
| `syscall` | One function for each system call |

## How it works

**Booting.** The firmware loads the kernel, which moves to page tables, a stack and interrupt
tables of its own, so that it can reuse the firmware's memory. Then it starts the devices and
runs `/bin/init` from the disk. Each stage is a type
(`Machine<Firmware>`, `Machine<OwnMemory>`, ...), so a step that comes too early does not
compile. A part of the firmware stays in memory, because it knows how to turn the machine
off.

**Memory.** A buddy allocator hands out blocks of 1 to 1024 pages. The kernel's heap takes
pages from it and divides them into objects of 8 to 2048 bytes; larger allocations get
blocks of their own. All physical memory is also mapped at `0xFFFF_8000_0000_0000`. The
kernel never follows a pointer from a program: it looks up each page and checks its
permissions first.

At the addresses where the kernel runs, its code cannot be written to and its data cannot be
run. Below each of its stacks is a page that is never mapped, so a stack that grows too large
stops the kernel with a message instead of overwriting other memory.

A program's stack and zeroed data start out as promises in its page tables. The first use
of such a page is a page fault, or a lookup by the kernel for a system call, and only then
does the page get memory. The same happens at the first write to a page that processes
share after a `fork`: the writer gets a copy. A program can therefore run out of memory at
any write. The kernel then ends the process that uses the most, and the program goes on
once that has made room. Heap pages get their memory at once, so that `brk` can report that
there is none left. Files in `/tmp` take memory too, but they leave the last MiB free. When
they need more, writes fail with `NoSpace`, and there is still room to start a program that
deletes some.

The kernel itself never relies on an allocation. A system call that needs memory returns
`NoMemory` when there is none, and blocking, waking or ending a task takes no memory at
all. `kernel_core::fallible` has the functions to allocate with; code that uses the ones of
Rust's `alloc` that panic does not link.

**The disk.** Everything is written to the disk right away, so a file is safe once the write
returns. One change takes several writes, and they happen in an order that never leaves a
name without its file or gives a block to two files. If the power fails between them, all that
is lost is some free space, which `e2fsck` finds at the next `cargo run`. The kernel notes on
the disk that it is in use, and `poweroff` takes that back.

A task that needs the disk while another one uses it sleeps until its turn, and the timer can
interrupt the one that has it. Only a single request to the disk, of at most 4 KiB, cannot be
interrupted.

**Tasks.** Every task that does not have the CPU left all its registers on its own kernel
stack, in the same layout whether the timer interrupted it, it made a system call, or it is
new. Resuming one is always the same few instructions. The timer ticks about 18 times a
second, and a task that has run for two ticks lets the next one go on.

```mermaid
stateDiagram-v2
    [*] --> Ready : fork
    Ready --> Running : its turn
    Running --> Ready : time is up
    Running --> Blocked : waits for input, a pipe or a child
    Blocked --> Ready : woken, or a signal arrives
    Running --> Ended : exits, or a signal ends it
    Ended --> [*] : its memory is freed
```

These states are types too. Only a `Task<Ready>` can be given the CPU, and only a
`Task<Blocked>` can be woken.

## Adding a program

1. Copy one of the folders in `user/bin`, and add it to the members in `Cargo.toml` and to
   the packages excluded below them.
2. Add its name to `COMMANDS` in `xtask/src/build.rs`.
