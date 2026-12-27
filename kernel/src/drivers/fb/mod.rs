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
    Color::from_hex(0x000000),
    Color::from_hex(0xCC3333),
    Color::from_hex(0x33CC66),
    Color::from_hex(0xCCCC33),
    Color::from_hex(0x3366CC),
    Color::from_hex(0xCC33CC),
    Color::from_hex(0x33CCCC),
    Color::from_hex(0xCCCCCC),
    Color::from_hex(0x555555),
    Color::from_hex(0xFF6666),
    Color::from_hex(0x66FF99),
    Color::from_hex(0xFFFF66),
    Color::from_hex(0x6699FF),
    Color::from_hex(0xFF66FF),
    Color::from_hex(0x66FFFF),
    Color::from_hex(0xFFFFFF),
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
    let _ = SCREEN.call_once(|| {
        IrqSpinlock::new(Screen {
            framebuffer,
            terminal,
        })
    });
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
