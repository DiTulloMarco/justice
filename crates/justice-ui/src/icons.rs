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
    /// Keys: the piano roll.
    Piano,
    /// A grid of steps: the step sequencer.
    Sequencer,
    /// Wrench: note tools.
    Wrench,
    /// Window with a docked bottom bar: dock this panel.
    Dock,
    /// Window lifted off a base: float this panel.
    Float,
    /// Cross: close.
    Close,
    /// Plus: add.
    Plus,
    /// Magnifier: search.
    Search,
    /// Metronome: the click.
    Metronome,
    /// Two arrows chasing each other: loop.
    Loop,
    /// A dot between brackets: record only inside a range (punch in/out).
    Punch,
    /// Triangle: play.
    Play,
    /// Square: stop.
    Stop,
    /// Disc: record.
    Record,
    /// Chevron down: an unfolded card (click folds it).
    ChevronDown,
    /// Chevron right: a folded card (click unfolds it).
    ChevronRight,
    /// Arrow left: move earlier.
    ArrowLeft,
    /// Arrow right: move later.
    ArrowRight,
    /// Arrows up and down: the same in a list.
    ArrowUp,
    ArrowDown,
    /// Two arrows apart: fill the arrangement; and together: back.
    Fill,
    Unfill,
    /// Power: a device on or off.
    Power,
    Gear,
    Magnet,
    Folder,
    FolderOpen,
    Wave,
    Sparkles,
    Keyboard,
    Pointer,
    Scissors,
    Mute,
    Automation,
}

impl Icon {
    /// Asset path of the icon.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Browser => "icons/browser.svg",
            Self::Devices => "icons/devices.svg",
            Self::Mixer => "icons/mixer.svg",
            Self::Piano => "icons/piano.svg",
            Self::Sequencer => "icons/sequencer.svg",
            Self::Wrench => "icons/wrench.svg",
            Self::Dock => "icons/dock.svg",
            Self::Float => "icons/float.svg",
            Self::Close => "icons/close.svg",
            Self::Plus => "icons/plus.svg",
            Self::Search => "icons/search.svg",
            Self::Metronome => "icons/metronome.svg",
            Self::Loop => "icons/loop.svg",
            Self::Punch => "icons/punch.svg",
            Self::Play => "icons/play.svg",
            Self::Stop => "icons/stop.svg",
            Self::Record => "icons/record.svg",
            Self::ChevronDown => "icons/chevron-down.svg",
            Self::ChevronRight => "icons/chevron-right.svg",
            Self::ArrowLeft => "icons/arrow-left.svg",
            Self::ArrowRight => "icons/arrow-right.svg",
            Self::ArrowUp => "icons/arrow-up.svg",
            Self::Fill => "icons/fill.svg",
            Self::Unfill => "icons/unfill.svg",
            Self::ArrowDown => "icons/arrow-down.svg",
            Self::Power => "icons/power.svg",
            Self::Gear => "icons/gear.svg",
            Self::Magnet => "icons/magnet.svg",
            Self::Folder => "icons/folder.svg",
            Self::FolderOpen => "icons/folder-open.svg",
            Self::Wave => "icons/wave.svg",
            Self::Sparkles => "icons/sparkles.svg",
            Self::Keyboard => "icons/keyboard.svg",
            Self::Pointer => "icons/pointer.svg",
            Self::Scissors => "icons/scissors.svg",
            Self::Mute => "icons/mute.svg",
            Self::Automation => "icons/automation.svg",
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

/// The playhead's head: a rounded pointer over the ruler, tinted with the record colour.
pub const PLAYHEAD: &str = "icons/playhead.svg";

/// Width and height of the playhead's head, in pixels (the SVG's own size).
pub const PLAYHEAD_SIZE: (f32, f32) = (11.0, 13.0);

/// The groove of a knob: a 270° ring, tinted and drawn under the value arc.
pub const KNOB_TRACK: &str = "icons/knob-track.svg";

/// Positions a knob's value arc snaps to: 2.25° apart, under half a pixel at knob size.
pub const KNOB_ARC_STEPS: u32 = 120;
const KNOB_ARC_PREFIX: &str = "knob-arc/";

/// The value arc of a knob at `normalized` (0..=1), as a generated asset path, or `None` when
/// there is no arc to draw (at the start, or at the centre of a bipolar knob).
///
/// Curves are SVG so they are antialiased and rasterised once per position (`docs/gpui.md`):
/// GPUI caches each path and size in its sprite atlas, so a panel of knobs costs a handful of
/// sprites per frame instead of a tessellated path each.
#[must_use]
pub fn knob_arc(normalized: f32, bipolar: bool) -> Option<SharedString> {
    let step = (normalized.clamp(0.0, 1.0) * KNOB_ARC_STEPS as f32).round() as u32;
    let empty = if bipolar {
        step == KNOB_ARC_STEPS / 2
    } else {
        step == 0
    };
    (!empty).then(|| {
        let kind = if bipolar { 'b' } else { 'u' };
        format!("{KNOB_ARC_PREFIX}{kind}/{step}.svg").into()
    })
}

/// The SVG for a `knob-arc/<u|b>/<step>.svg` path, drawn on the groove's geometry.
fn knob_arc_svg(path: &str) -> Option<String> {
    let rest = path.strip_prefix(KNOB_ARC_PREFIX)?.strip_suffix(".svg")?;
    let (kind, step) = rest.split_once('/')?;
    let step: u32 = step.parse().ok()?;
    if step > KNOB_ARC_STEPS {
        return None;
    }
    // Degrees, clockwise from +x in SVG's y-down space: the groove runs 135° to 405°.
    let value = 135.0 + 270.0 * f64::from(step) / f64::from(KNOB_ARC_STEPS);
    let (from, to) = match kind {
        "u" => (135.0, value),
        "b" => (270.0, value),
        _ => return None,
    };
    let sweep = u8::from(to > from);
    let large = u8::from((to - from).abs() > 180.0);
    let point = |degrees: f64| {
        let radians = degrees.to_radians();
        (12.0 + 10.5 * radians.cos(), 12.0 + 10.5 * radians.sin())
    };
    let ((x0, y0), (x1, y1)) = (point(from), point(to));
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">\
         <path d=\"M{x0:.3} {y0:.3}A10.5 10.5 0 {large} {sweep} {x1:.3} {y1:.3}\" fill=\"none\" \
         stroke=\"#000\" stroke-width=\"2.25\" stroke-linecap=\"round\"/></svg>"
    ))
}

const KNOB_POINTER_PREFIX: &str = "knob-pointer/";

/// A knob cap's pointer at `normalized` (0..=1): a line from near the centre to near the
/// cap's edge, as a generated asset path on the value arc's steps, so a panel of knobs
/// costs a cached sprite each (`docs/gpui.md`).
#[must_use]
pub fn knob_pointer(normalized: f32) -> SharedString {
    let step = (normalized.clamp(0.0, 1.0) * KNOB_ARC_STEPS as f32).round() as u32;
    format!("{KNOB_POINTER_PREFIX}{step}.svg").into()
}

/// The SVG for a `knob-pointer/<step>.svg` path: drawn on a 20×20 cap, centred.
fn knob_pointer_svg(path: &str) -> Option<String> {
    let step: u32 = path
        .strip_prefix(KNOB_POINTER_PREFIX)?
        .strip_suffix(".svg")?
        .parse()
        .ok()?;
    if step > KNOB_ARC_STEPS {
        return None;
    }
    let radians = (135.0 + 270.0 * f64::from(step) / f64::from(KNOB_ARC_STEPS)).to_radians();
    let at = |radius: f64| (10.0 + radius * radians.cos(), 10.0 + radius * radians.sin());
    let ((x0, y0), (x1, y1)) = (at(3.0), at(7.6));
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 20\">\
         <path d=\"M{x0:.3} {y0:.3}L{x1:.3} {y1:.3}\" fill=\"none\" stroke=\"#000\" \
         stroke-width=\"2\" stroke-linecap=\"round\"/></svg>"
    ))
}

const SIDEWAYS_PREFIX: &str = "sideways/";
/// How wide a line of [`sideways`] text is, across its letters.
pub const SIDEWAYS_WIDTH: f32 = 14.0;
pub const SIDEWAYS_TEXT: f32 = 11.0;

/// `text` turned to read upwards, `length` pixels tall, as a generated asset path: GPUI
/// draws text only upright, but an SVG's as it is told.
#[must_use]
pub fn sideways(text: &str, length: u32) -> SharedString {
    format!("{SIDEWAYS_PREFIX}{length}/{text}").into()
}

/// The SVG for a [`sideways`] path. The fonts are those GPUI looks through for the
/// interface's own text, in its order.
fn sideways_svg(path: &str) -> Option<String> {
    let (length, text) = path.strip_prefix(SIDEWAYS_PREFIX)?.split_once('/')?;
    let length: u32 = length.parse().ok()?;
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            letter if letter.is_control() => escaped.push(' '),
            letter => escaped.push(letter),
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{SIDEWAYS_WIDTH}\" \
         height=\"{length}\" viewBox=\"0 0 {SIDEWAYS_WIDTH} {length}\">\
         <text transform=\"translate(11 {length}) rotate(-90)\" font-size=\"{SIDEWAYS_TEXT}\" \
         font-weight=\"600\" font-family=\"IBM Plex Sans, Lilex, Helvetica, Segoe UI, Ubuntu, \
         Adwaita Sans, Cantarell, Noto Sans, DejaVu Sans, Arial, sans-serif\" \
         fill=\"#000\">{escaped}</text></svg>"
    ))
}

/// Every embedded asset, by path.
const ASSETS: &[(&str, &[u8])] = &[
    (
        "icons/automation.svg",
        include_bytes!("../assets/icons/automation.svg"),
    ),
    (
        "icons/pointer.svg",
        include_bytes!("../assets/icons/pointer.svg"),
    ),
    (
        "icons/scissors.svg",
        include_bytes!("../assets/icons/scissors.svg"),
    ),
    ("icons/mute.svg", include_bytes!("../assets/icons/mute.svg")),
    ("icons/gear.svg", include_bytes!("../assets/icons/gear.svg")),
    (
        "icons/magnet.svg",
        include_bytes!("../assets/icons/magnet.svg"),
    ),
    (
        "icons/folder.svg",
        include_bytes!("../assets/icons/folder.svg"),
    ),
    (
        "icons/folder-open.svg",
        include_bytes!("../assets/icons/folder-open.svg"),
    ),
    ("icons/wave.svg", include_bytes!("../assets/icons/wave.svg")),
    (
        "icons/sparkles.svg",
        include_bytes!("../assets/icons/sparkles.svg"),
    ),
    (
        "icons/keyboard.svg",
        include_bytes!("../assets/icons/keyboard.svg"),
    ),
    (KNOB_TRACK, include_bytes!("../assets/icons/knob-track.svg")),
    (PLAYHEAD, include_bytes!("../assets/icons/playhead.svg")),
    ("icons/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    (
        "icons/chevron-down.svg",
        include_bytes!("../assets/icons/chevron-down.svg"),
    ),
    (
        "icons/chevron-right.svg",
        include_bytes!("../assets/icons/chevron-right.svg"),
    ),
    (
        "icons/arrow-left.svg",
        include_bytes!("../assets/icons/arrow-left.svg"),
    ),
    (
        "icons/arrow-right.svg",
        include_bytes!("../assets/icons/arrow-right.svg"),
    ),
    (
        "icons/power.svg",
        include_bytes!("../assets/icons/power.svg"),
    ),
    (
        "icons/sequencer.svg",
        include_bytes!("../assets/icons/sequencer.svg"),
    ),
    (
        "icons/wrench.svg",
        include_bytes!("../assets/icons/wrench.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../assets/icons/search.svg"),
    ),
    (
        "icons/metronome.svg",
        include_bytes!("../assets/icons/metronome.svg"),
    ),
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
        "icons/piano.svg",
        include_bytes!("../assets/icons/piano.svg"),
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
    ("icons/loop.svg", include_bytes!("../assets/icons/loop.svg")),
    (
        "icons/punch.svg",
        include_bytes!("../assets/icons/punch.svg"),
    ),
    (
        "icons/arrow-up.svg",
        include_bytes!("../assets/icons/arrow-up.svg"),
    ),
    ("icons/fill.svg", include_bytes!("../assets/icons/fill.svg")),
    (
        "icons/unfill.svg",
        include_bytes!("../assets/icons/unfill.svg"),
    ),
    (
        "icons/arrow-down.svg",
        include_bytes!("../assets/icons/arrow-down.svg"),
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
        if let Some(svg) = knob_arc_svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        if let Some(svg) = knob_pointer_svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        if let Some(svg) = sideways_svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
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

    const ALL: [Icon; 32] = [
        Icon::Automation,
        Icon::Pointer,
        Icon::Scissors,
        Icon::Mute,
        Icon::Gear,
        Icon::Magnet,
        Icon::Folder,
        Icon::FolderOpen,
        Icon::Wave,
        Icon::Sparkles,
        Icon::Keyboard,
        Icon::ChevronDown,
        Icon::ChevronRight,
        Icon::ArrowLeft,
        Icon::ArrowRight,
        Icon::ArrowUp,
        Icon::Fill,
        Icon::Unfill,
        Icon::ArrowDown,
        Icon::Power,
        Icon::Browser,
        Icon::Devices,
        Icon::Mixer,
        Icon::Piano,
        Icon::Dock,
        Icon::Float,
        Icon::Close,
        Icon::Loop,
        Icon::Punch,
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
    fn sideways_names_are_safe_svgs() {
        let bytes = Assets.load(&sideways("Drums & <Bass>/2", 100)).unwrap();
        let svg = String::from_utf8(bytes.expect("generated").into_owned()).unwrap();
        assert!(svg.contains(">Drums &amp; &lt;Bass&gt;/2</text>"), "{svg}");
        assert!(svg.contains("viewBox=\"0 0 14 100\""), "{svg}");
    }

    #[test]
    fn every_asset_is_an_svg() {
        for (path, bytes) in ASSETS {
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
    }

    #[test]
    fn knob_arcs_are_generated_for_every_step() {
        for bipolar in [false, true] {
            for step in 0..=KNOB_ARC_STEPS {
                let Some(path) = knob_arc(step as f32 / KNOB_ARC_STEPS as f32, bipolar) else {
                    continue;
                };
                let bytes = Assets.load(&path).unwrap().expect("generated arc");
                assert!(bytes.starts_with(b"<svg"), "{path}");
            }
        }
    }

    #[test]
    fn knob_pointers_are_generated_for_every_step() {
        for step in 0..=KNOB_ARC_STEPS {
            let path = knob_pointer(step as f32 / KNOB_ARC_STEPS as f32);
            let bytes = Assets.load(&path).unwrap().expect("generated pointer");
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        // Straight up at the middle.
        let up = knob_pointer_svg(&knob_pointer(0.5)).unwrap();
        assert!(up.contains("M10.000 7.000L10.000 2.400"), "{up}");
    }

    #[test]
    fn knob_arcs_start_where_the_value_does() {
        assert_eq!(knob_arc(0.0, false), None);
        assert_eq!(knob_arc(0.5, true), None);
        let full = knob_arc_svg(&knob_arc(1.0, false).unwrap()).unwrap();
        // The full arc is the groove's own path: 270° from bottom left to bottom right.
        assert!(
            full.contains("M4.575 19.425A10.5 10.5 0 1 1 19.425 19.425"),
            "{full}"
        );
        let left = knob_arc_svg(&knob_arc(0.0, true).unwrap()).unwrap();
        assert!(left.contains("A10.5 10.5 0 0 0 4.575 19.425"), "{left}");
        assert!(knob_arc_svg("knob-arc/x/3.svg").is_none());
        assert!(knob_arc_svg("knob-arc/u/999.svg").is_none());
    }

    #[test]
    fn unknown_assets_are_missing_not_errors() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
