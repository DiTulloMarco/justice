//! Interface icons: SVG files in `assets/icons/`, embedded in the binary and tinted with the
//! theme colour when drawn.
//!
//! The set shares one style: a 24 px grid, 1.75 px strokes with round caps and joins, and solid
//! fills only for transport glyphs. GPUI draws an SVG as a mask, so the colours in the files do
//! not matter; `icon` paints it in the colour asked for.

use gpui::{AssetSource, Rgba, SharedString, prelude::*, px, svg};
use std::borrow::Cow;

/// The icons Justice draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// Sidebar: the browser.
    Browser,
    /// Chained blocks: the device chain.
    Devices,
    /// Faders: the mixer.
    Mixer,
    /// Magnifier: the command palette.
    Search,
    /// Window with a docked bottom bar: dock this panel.
    Dock,
    /// Window lifted off a base: float this panel.
    Float,
    /// Cross: close.
    Close,
    /// Triangle: play.
    Play,
    /// Square: stop.
    Stop,
    /// Disc: record.
    Record,
}

impl Icon {
    /// Asset path of the icon.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Browser => "icons/browser.svg",
            Self::Devices => "icons/devices.svg",
            Self::Mixer => "icons/mixer.svg",
            Self::Search => "icons/search.svg",
            Self::Dock => "icons/dock.svg",
            Self::Float => "icons/float.svg",
            Self::Close => "icons/close.svg",
            Self::Play => "icons/play.svg",
            Self::Stop => "icons/stop.svg",
            Self::Record => "icons/record.svg",
        }
    }
}

/// An icon of `size_px` pixels in `color`.
pub fn icon(icon: Icon, size_px: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(icon.path())
        .flex_none()
        .size(px(size_px))
        .text_color(color)
}

/// Every embedded asset, by path.
const ASSETS: &[(&str, &[u8])] = &[
    (
        "icons/browser.svg",
        include_bytes!("../assets/icons/browser.svg"),
    ),
    (
        "icons/devices.svg",
        include_bytes!("../assets/icons/devices.svg"),
    ),
    (
        "icons/mixer.svg",
        include_bytes!("../assets/icons/mixer.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../assets/icons/search.svg"),
    ),
    ("icons/dock.svg", include_bytes!("../assets/icons/dock.svg")),
    (
        "icons/float.svg",
        include_bytes!("../assets/icons/float.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../assets/icons/close.svg"),
    ),
    ("icons/play.svg", include_bytes!("../assets/icons/play.svg")),
    ("icons/stop.svg", include_bytes!("../assets/icons/stop.svg")),
    (
        "icons/record.svg",
        include_bytes!("../assets/icons/record.svg"),
    ),
];

/// The asset source handed to GPUI: files compiled into the binary.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ASSETS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 10] = [
        Icon::Browser,
        Icon::Devices,
        Icon::Mixer,
        Icon::Search,
        Icon::Dock,
        Icon::Float,
        Icon::Close,
        Icon::Play,
        Icon::Stop,
        Icon::Record,
    ];

    #[test]
    fn every_icon_is_embedded_and_is_an_svg() {
        for icon in ALL {
            let bytes = Assets
                .load(icon.path())
                .unwrap()
                .unwrap_or_else(|| panic!("missing {}", icon.path()));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg"), "{}", icon.path());
            assert!(text.contains("viewBox=\"0 0 24 24\""), "{}", icon.path());
        }
    }

    #[test]
    fn unknown_assets_are_missing_not_errors() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
