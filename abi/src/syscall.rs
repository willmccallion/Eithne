//! System call numbers.

numbered_enum! {
    /// A system call. Arguments are listed in register order.
    Syscall: usize {
        /// `read(fd, buffer, length)` returns the bytes read.
        Read = 0,
        /// `write(fd, buffer, length)` returns the bytes written.
        Write = 1,
        /// `open(path, flags)` returns a file descriptor.
        Open = 2,
        /// `close(fd)`.
        Close = 3,
        /// `stat(path, stat)` fills in a [`Stat`](crate::Stat).
        Stat = 4,
        /// `brk(address)` returns the end of the heap; 0 only queries it.
        Brk = 12,
        /// `sigaction(signal, new_action, old_action)`.
        SigAction = 13,
        /// `sigprocmask(how, new_mask, old_mask)`.
        SigProcMask = 14,
        /// `sigreturn()` resumes the code a signal handler interrupted.
        SigReturn = 15,
        /// `setforeground(group)` chooses the process group that Ctrl+C
        /// interrupts. With 0, it interrupts the next program that reads the
        /// console. Linux does this with `ioctl`.
        SetForeground = 16,
        /// `pipe(fds)` fills in the read end, then the write end.
        Pipe = 22,
        /// `dup2(old_fd, new_fd)` returns `new_fd`.
        Dup2 = 33,
        /// `getpid()`.
        GetPid = 39,
        /// `fork()` returns the child's process ID, and 0 in the child.
        Fork = 57,
        /// `execve(path, argv)` returns only on failure.
        Execve = 59,
        /// `exit(code)` does not return.
        Exit = 60,
        /// `wait4(pid, status)` returns the process ID of the child that ended.
        Wait4 = 61,
        /// `kill(pid, signal)`. The first process cannot be sent signals.
        Kill = 62,
        /// `getcwd(buffer, length)` returns the bytes written, including the NUL.
        GetCwd = 79,
        /// `chdir(path)`.
        ChDir = 80,
        /// `mkdir(path)`.
        MkDir = 83,
        /// `unlink(path)`.
        Unlink = 87,
        /// `setpgid(pid, group)` moves the caller or a child of it to a process
        /// group, which has the ID of one of its processes.
        SetPgid = 109,
        /// `getppid()` returns 0 if the process has no parent.
        GetPpid = 110,
        /// `poweroff()` turns the machine off and does not return.
        PowerOff = 169,
        /// `readdir(path, entries, length)` fills in
        /// [`DirEntry`](crate::DirEntry) values and returns the bytes written.
        ReadDir = 217,
    }
}

#[cfg(test)]
mod tests {
    use super::Syscall;

    #[test]
    fn numbers_convert_back_to_the_same_call() {
        for call in [Syscall::Read, Syscall::Fork, Syscall::ReadDir] {
            assert_eq!(Syscall::from_number(call.number()), Some(call));
        }
    }

    #[test]
    fn unassigned_numbers_are_rejected() {
        assert_eq!(Syscall::from_number(5), None);
        assert_eq!(Syscall::from_number(usize::MAX), None);
    }
}
