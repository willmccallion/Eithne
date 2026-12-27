//! What programs have in common from their start to their exit code.

use core::ffi::{CStr, c_char};

use abi::Errno;

use crate::io::report;
use crate::process::{EXIT_FAILURE, EXIT_SUCCESS};

/// The arguments that come after a program's name.
#[derive(Debug, Clone)]
pub struct Arguments {
    next: *const *const c_char,
}

impl Arguments {
    /// # Safety
    ///
    /// `start` must lead to pointers to C strings that end with a null pointer
    /// and never change.
    #[doc(hidden)]
    #[must_use]
    pub unsafe fn after_name(start: *const *const c_char) -> Self {
        let mut arguments = Self { next: start };
        let _name = arguments.next();
        arguments
    }

    /// Whether there are none left.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.peek().is_null()
    }

    const fn peek(&self) -> *const c_char {
        // SAFETY: this is at most at the null pointer that ends the list.
        unsafe { *self.next }
    }
}

impl Iterator for Arguments {
    type Item = &'static CStr;

    fn next(&mut self) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }
        // SAFETY: every pointer before the null pointer leads to a C string.
        let argument = unsafe { CStr::from_ptr(self.peek()) };
        // SAFETY: as this argument is not the end, another pointer follows.
        self.next = unsafe { self.next.add(1) };
        Some(argument)
    }
}

/// Makes a program start with `$main`, which takes the [`Arguments`] and
/// returns the exit code.
#[macro_export]
macro_rules! entry_point {
    ($main:ident) => {
        #[unsafe(no_mangle)]
        extern "C" fn main(_count: usize, arguments: *const *const ::core::ffi::c_char) -> ! {
            // SAFETY: this is what the kernel starts every program with.
            let arguments = unsafe { $crate::program::Arguments::after_name(arguments) };
            $crate::process::sys_exit($main(arguments))
        }
    };
}

/// Calls `action` with each path, reports the ones where it fails, and returns
/// the exit code.
pub fn run_on_paths(
    program: &str,
    paths: impl IntoIterator<Item = &'static CStr>,
    action: impl Fn(&CStr) -> Result<(), Errno>,
) -> u8 {
    let mut exit_code = EXIT_SUCCESS;
    for path in paths {
        if let Err(errno) = action(path) {
            report(program, path, errno);
            exit_code = EXIT_FAILURE;
        }
    }
    exit_code
}
