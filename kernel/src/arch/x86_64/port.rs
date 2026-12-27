//! The I/O ports that lead to the older devices of a machine.

use core::arch::asm;

/// An I/O port. The one who creates it answers for how it is used.
#[derive(Clone, Copy)]
pub struct Port(u16);

impl Port {
    /// # Safety
    /// Whoever can use the port must not make the device behind it do anything
    /// that breaks memory safety.
    pub const unsafe fn new(number: u16) -> Self {
        Self(number)
    }

    pub fn read(self) -> u8 {
        let value;
        // SAFETY: whoever made the port guarantees that this does no harm.
        unsafe {
            asm!(
                "in al, dx",
                in("dx") self.0,
                out("al") value,
                options(nomem, nostack, preserves_flags),
            );
        }
        value
    }

    pub fn write(self, value: u8) {
        // SAFETY: whoever made the port guarantees that this does no harm.
        unsafe {
            asm!(
                "out dx, al",
                in("dx") self.0,
                in("al") value,
                options(nomem, nostack, preserves_flags),
            );
        }
    }

    pub fn read_u32(self) -> u32 {
        let value;
        // SAFETY: whoever made the port guarantees that this does no harm.
        unsafe {
            asm!(
                "in eax, dx",
                in("dx") self.0,
                out("eax") value,
                options(nomem, nostack, preserves_flags),
            );
        }
        value
    }

    pub fn write_u32(self, value: u32) {
        // SAFETY: whoever made the port guarantees that this does no harm.
        unsafe {
            asm!(
                "out dx, eax",
                in("dx") self.0,
                in("eax") value,
                options(nomem, nostack, preserves_flags),
            );
        }
    }
}
