//! The screen that the firmware set up.

use uefi::boot::{get_handle_for_protocol, open_protocol_exclusive};
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};

use crate::drivers::fb::{ChannelOrder, FramebufferInfo};
use crate::mm::addr::PhysAddr;
use crate::println;

/// Ask the firmware how it set up the screen. This stays true once the firmware
/// is gone.
pub fn find_framebuffer() -> Option<FramebufferInfo> {
    let handle = get_handle_for_protocol::<GraphicsOutput>().ok()?;
    let mut graphics = open_protocol_exclusive::<GraphicsOutput>(handle).ok()?;

    let mode = graphics.current_mode_info();
    let (width, height) = mode.resolution();
    let channel_order = match mode.pixel_format() {
        PixelFormat::Rgb => ChannelOrder::RedFirst,
        PixelFormat::Bgr => ChannelOrder::BlueFirst,
        other => {
            println!("[boot] no text on the screen, whose pixel format is {other:?}");
            return None;
        }
    };
    let mut memory = graphics.frame_buffer();
    Some(FramebufferInfo {
        start: PhysAddr::new(memory.as_mut_ptr().expose_provenance() as u64),
        size_bytes: memory.size(),
        width,
        height,
        stride: mode.stride(),
        channel_order,
    })
}
