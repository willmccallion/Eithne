//! The system call interface shared by the kernel and user programs.
//!
//! Numbers follow Linux x86_64 where Linux has an equivalent.

#![no_std]

/// Defines a fieldless enum with fixed numbers and a checked conversion back.
macro_rules! numbered_enum {
    (
        $(#[$enum_meta:meta])*
        $name:ident: $repr:ident {
            $($(#[$variant_meta:meta])* $variant:ident = $number:literal,)+
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr($repr)]
        pub enum $name {
            $($(#[$variant_meta])* $variant = $number,)+
        }

        impl $name {
            /// The number that crosses the system call boundary.
            #[must_use]
            pub const fn number(self) -> $repr {
                self as $repr
            }

            /// The variant with this number, if there is one.
            #[must_use]
            pub const fn from_number(number: $repr) -> Option<Self> {
                match number {
                    $($number => Some(Self::$variant),)+
                    _ => None,
                }
            }

            /// The name of the variant. Unlike `Debug`, this adds no formatting
            /// code to a program.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }
        }
    };
}

mod errno;
mod file;
mod signal;
mod syscall;
mod wait;

pub use errno::{Errno, SyscallResult, decode_result, encode_result};
pub use file::{DirEntry, FileType, NAME_MAX, OpenFlags, Stat};
pub use signal::{MaskChange, Signal, SignalAction, SignalResponse, SignalSet};
pub use syscall::Syscall;
pub use wait::WaitStatus;
