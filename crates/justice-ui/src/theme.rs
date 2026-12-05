//! Visual tokens shared by the Justice interface.
//!
//! Keeping colours, spacing and type sizes here makes it possible to introduce themes later
//! without touching every view.

use gpui::{Pixels, Rgba, px, rgb};

/// Base application background.
pub fn background() -> Rgba {
    rgb(0x0e1014)
}

/// Panel background.
pub fn panel() -> Rgba {
    rgb(0x161a22)
}

/// Slightly lighter panel, used for alternating rows and controls.
pub fn panel_alt() -> Rgba {
    rgb(0x1c2230)
}

/// Hairline borders and separators.
pub fn border() -> Rgba {
    rgb(0x2a3242)
}

/// Primary text.
pub fn text() -> Rgba {
    rgb(0xe6e9f0)
}

/// Secondary, muted text.
pub fn text_muted() -> Rgba {
    rgb(0x8b95a7)
}

/// Primary accent, used for selection and the playhead.
pub fn accent() -> Rgba {
    rgb(0x5b8cff)
}

/// Record accent.
pub fn record() -> Rgba {
    rgb(0xff5d5d)
}

/// A track clip colour, cycled by track index.
pub fn clip_color(index: usize) -> Rgba {
    const COLORS: [u32; 4] = [0x4f7cff, 0x35c08a, 0xe0a24a, 0xb07cff];
    rgb(COLORS[index % COLORS.len()])
}

/// Standard horizontal gap.
pub const GAP: Pixels = px(8.0);
/// Standard panel padding.
pub const PADDING: Pixels = px(12.0);
/// Height of the top bar.
pub const HEADER_HEIGHT: Pixels = px(48.0);
/// Height of the transport bar.
pub const TRANSPORT_HEIGHT: Pixels = px(56.0);
/// Width of the track header column.
pub const TRACK_HEADER_WIDTH: Pixels = px(220.0);
/// Height of a single track row.
pub const TRACK_ROW_HEIGHT: Pixels = px(64.0);
