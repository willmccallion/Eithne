//! Memory that the screen shows as pixels.

use core::ops::Range;

use crate::mm::addr::{PhysAddr, phys_to_virt};

/// Which color has the lowest byte of a pixel.
#[derive(Debug, Clone, Copy)]
pub enum ChannelOrder {
    RedFirst,
    BlueFirst,
}

/// How the firmware set up the screen.
#[derive(Debug)]
pub struct FramebufferInfo {
    pub start: PhysAddr,
    pub size_bytes: usize,
    pub width: usize,
    pub height: usize,
    /// How many pixels one row is from the next.
    pub stride: usize,
    pub channel_order: ChannelOrder,
}

impl FramebufferInfo {
    /// The first address past the framebuffer.
    pub const fn end(&self) -> PhysAddr {
        self.start.offset(self.size_bytes as u64)
    }
}

#[derive(Clone, Copy)]
pub struct Color {
    red: u8,
    green: u8,
    blue: u8,
}

impl Color {
    /// The color with a number like `0xRRGGBB`.
    pub const fn from_hex(rgb: u32) -> Self {
        let [_, red, green, blue] = rgb.to_be_bytes();
        Self { red, green, blue }
    }
}

pub struct Framebuffer {
    pixels: *mut u32,
    width: usize,
    height: usize,
    stride: usize,
    channel_order: ChannelOrder,
}

// SAFETY: nothing else uses the memory, whichever task draws.
unsafe impl Send for Framebuffer {}

impl Framebuffer {
    /// # Safety
    /// `info` must describe a framebuffer that the direct map covers, and only
    /// this may use it.
    pub unsafe fn new(info: &FramebufferInfo) -> Self {
        Self {
            pixels: phys_to_virt(info.start).as_mut_ptr(),
            width: info.width,
            height: info.height,
            stride: info.stride,
            channel_order: info.channel_order,
        }
    }

    const fn encode(&self, color: Color) -> u32 {
        let Color { red, green, blue } = color;
        match self.channel_order {
            ChannelOrder::RedFirst => u32::from_le_bytes([red, green, blue, 0]),
            ChannelOrder::BlueFirst => u32::from_le_bytes([blue, green, red, 0]),
        }
    }

    /// Set a pixel, unless it is outside of the screen.
    fn set_pixel(&mut self, x: usize, y: usize, pixel: u32) {
        if x < self.width && y < self.height {
            // SAFETY: the framebuffer has this pixel.
            let place = unsafe { self.row(y).add(x) };
            // SAFETY: as above, and only this uses the framebuffer.
            unsafe { place.write_volatile(pixel) };
        }
    }

    /// Where a row starts, which may be the one after the last.
    const fn row(&self, y: usize) -> *mut u32 {
        // SAFETY: every row up to there lies within the framebuffer.
        unsafe { self.pixels.add(y * self.stride) }
    }

    fn fill_rows(&mut self, rows: Range<usize>, color: Color) {
        let pixel = self.encode(color);
        for y in rows {
            for x in 0..self.width {
                self.set_pixel(x, y, pixel);
            }
        }
    }

    pub fn clear(&mut self, color: Color) {
        self.fill_rows(0..self.height, color);
    }

    /// Move everything up by `distance` rows, and fill the rows below it.
    pub fn scroll_up(&mut self, distance: usize, color: Color) {
        let distance = distance.min(self.height);
        let kept = self.height - distance;
        // SAFETY: the framebuffer has both the rows that are read and the ones
        // that are written, which may be the same.
        unsafe {
            self.pixels
                .copy_from(self.row(distance), kept * self.stride);
        }
        self.fill_rows(kept..self.height, color);
    }

    /// Draw a picture that has a byte for each row, with its top left corner at
    /// this pixel. Bits that are 1 get the first color.
    pub fn draw_bitmap(&mut self, (left, top): (usize, usize), rows: &[u8], colors: [Color; 2]) {
        let [set, unset] = colors.map(|color| self.encode(color));
        for (y, &row) in rows.iter().enumerate() {
            for x in 0..u8::BITS {
                let is_set = row & (0x80 >> x) != 0;
                let pixel = if is_set { set } else { unset };
                self.set_pixel(left + x as usize, top + y, pixel);
            }
        }
    }
}
