//! Text on the screen.

mod font;
mod framebuffer;

use kernel_core::terminal::{Change, PaletteColor, Terminal};

use crate::sync::{IrqSpinlock, Once};
use font::{FONT_HEIGHT, FONT_WIDTH, glyph};
use framebuffer::{Color, Framebuffer};

pub use framebuffer::{ChannelOrder, FramebufferInfo};

/// The colors of a terminal, in the order of the ANSI standard.
const PALETTE: [Color; 16] = [
    Color::new(0x00, 0x00, 0x00),
    Color::new(0xCC, 0x33, 0x33),
    Color::new(0x33, 0xCC, 0x66),
    Color::new(0xCC, 0xCC, 0x33),
    Color::new(0x33, 0x66, 0xCC),
    Color::new(0xCC, 0x33, 0xCC),
    Color::new(0x33, 0xCC, 0xCC),
    Color::new(0xCC, 0xCC, 0xCC),
    Color::new(0x55, 0x55, 0x55),
    Color::new(0xFF, 0x66, 0x66),
    Color::new(0x66, 0xFF, 0x99),
    Color::new(0xFF, 0xFF, 0x66),
    Color::new(0x66, 0x99, 0xFF),
    Color::new(0xFF, 0x66, 0xFF),
    Color::new(0x66, 0xFF, 0xFF),
    Color::new(0xFF, 0xFF, 0xFF),
];

struct Screen {
    framebuffer: Framebuffer,
    terminal: Terminal,
}

static SCREEN: Once<IrqSpinlock<Screen>> = Once::new();

/// Show text on the screen from here on, unless it is too small for that.
///
/// # Safety
/// `info` must describe a framebuffer that the direct map covers, and nothing
/// else may use it.
pub unsafe fn init(info: &FramebufferInfo) {
    let Some(terminal) = Terminal::new(info.height / FONT_HEIGHT, info.width / FONT_WIDTH) else {
        return;
    };
    // SAFETY: the caller guarantees the same.
    let mut framebuffer = unsafe { Framebuffer::new(info) };
    framebuffer.clear(color(PaletteColor::BLACK));
    let _ = SCREEN.set(IrqSpinlock::new(Screen {
        framebuffer,
        terminal,
    }));
}

/// Write text to the screen, one character for each byte.
pub fn write(text: &[u8]) {
    let Some(screen) = SCREEN.get() else {
        return;
    };
    let Screen {
        framebuffer,
        terminal,
    } = &mut *screen.lock();
    for &byte in text {
        terminal.write(byte, |change| show(framebuffer, change));
    }
}

fn show(framebuffer: &mut Framebuffer, change: Change) {
    match change {
        Change::Character(cell, character, style) => framebuffer.draw_bitmap(
            (cell.column * FONT_WIDTH, cell.row * FONT_HEIGHT),
            glyph(character),
            [color(style.foreground), color(style.background)],
        ),
        Change::ScrollUp(background) => framebuffer.scroll_up(FONT_HEIGHT, color(background)),
        Change::Clear(background) => framebuffer.clear(color(background)),
    }
}

const fn color(color: PaletteColor) -> Color {
    PALETTE[color.index()]
}
