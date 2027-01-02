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
    /// The cursor with arrows at its sides: the arrangement follows it.
    Follow,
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
    Wave,
    Keyboard,
    Headphones,
    /// Headphones with an "a" between the ear cups: the monitor on auto.
    HeadphonesAuto,
    /// The toolbar's tools: a filled arrow, a clip cut by a dashed line, a clip struck
    /// through, a curve through two points.
    Select,
    Split,
    ClipMute,
    AutomationCurve,
    /// A snowflake: a frozen track.
    Snowflake,
    /// A brush: the piano roll's paint mode.
    Brush,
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
            Self::Follow => "icons/follow.svg",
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
            Self::Wave => "icons/wave.svg",
            Self::Keyboard => "icons/keyboard.svg",
            Self::Headphones => "icons/headphones.svg",
            Self::HeadphonesAuto => "icons/headphones-auto.svg",
            Self::Select => "icons/select.svg",
            Self::Split => "icons/split.svg",
            Self::ClipMute => "icons/clip-mute.svg",
            Self::AutomationCurve => "icons/automation-curve.svg",
            Self::Snowflake => "icons/snowflake.svg",
            Self::Brush => "icons/brush.svg",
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

/// Justice's logo and its J alone, each in two parts: the letters, and the diamond that is
/// in a colour of its own.
pub const LOGO: &str = "icons/logo.svg";
pub const LOGO_DIAMOND: &str = "icons/logo-diamond.svg";
pub const MARK: &str = "icons/mark.svg";
pub const MARK_DIAMOND: &str = "icons/mark-diamond.svg";

/// Diagonal hatching, six times as wide as tall: laid in tiles over a muted clip.
pub const HATCH: &str = "icons/hatch.svg";
/// How many times its height a hatch tile is wide.
pub const HATCH_ASPECT: f32 = 6.0;

/// The playhead's head: a rounded pointer over the ruler, tinted with the record colour.
pub const PLAYHEAD: &str = "icons/playhead.svg";

/// Width and height of the playhead's head, in pixels (the SVG's own size).
pub const PLAYHEAD_SIZE: (f32, f32) = (11.0, 13.0);

/// The groove of a knob: a 270° ring, tinted and drawn under the value arc.
pub const KNOB_TRACK: &str = "icons/knob-track.svg";
/// A fader's handle: a triangle pointing at the level line.
pub const FADER_HANDLE: &str = "icons/fader-handle.svg";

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

/// The shape of an oscillator's wave, one cycle of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveShape {
    Sine,
    Saw,
    /// High for this many percent of the cycle.
    Pulse(u8),
    Triangle,
}

const WAVE_SHAPE_PREFIX: &str = "wave-shape/";

impl WaveShape {
    /// A pulse high for `width` (0..=1) of the cycle, to the nearest 5%: few enough
    /// pictures to keep.
    #[must_use]
    pub fn pulse(width: f32) -> Self {
        Self::Pulse((width.clamp(0.05, 0.95) * 20.0).round() as u8 * 5)
    }

    /// Its generated asset path, drawn and kept as a [`knob_arc`] is.
    #[must_use]
    pub fn path(self) -> SharedString {
        let name: SharedString = match self {
            Self::Sine => "sine".into(),
            Self::Saw => "saw".into(),
            Self::Pulse(percent) => percent.to_string().into(),
            Self::Triangle => "triangle".into(),
        };
        format!("{WAVE_SHAPE_PREFIX}{name}.svg").into()
    }
}

/// The SVG for a [`WaveShape`]'s path, in the icons' style.
fn wave_shape_svg(path: &str) -> Option<String> {
    let name = path.strip_prefix(WAVE_SHAPE_PREFIX)?.strip_suffix(".svg")?;
    let line = match name {
        "sine" => "M3 12C5.5 3 9.5 3 12 12S18.5 21 21 12".to_owned(),
        "saw" => "M3 18L20 6V18".to_owned(),
        "triangle" => "M3 12L7.5 6L16.5 18L21 12".to_owned(),
        percent => {
            let percent: u8 = percent.parse().ok().filter(|percent| *percent <= 100)?;
            let fall = 3.0 + 18.0 * f32::from(percent) / 100.0;
            format!("M3 18V6H{fall:.2}V18H21")
        }
    };
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\">\
         <path d=\"{line}\" fill=\"none\" stroke=\"#000\" stroke-width=\"1.75\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"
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
    // A tick on the inside of the ring, its centre left empty.
    let ((x0, y0), (x1, y1)) = (at(4.5), at(9.5));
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
        "icons/hatch.svg",
        include_bytes!("../assets/icons/hatch.svg"),
    ),
    (
        "icons/headphones.svg",
        include_bytes!("../assets/icons/headphones.svg"),
    ),
    (
        "icons/headphones-auto.svg",
        include_bytes!("../assets/icons/headphones-auto.svg"),
    ),
    (
        "icons/select.svg",
        include_bytes!("../assets/icons/select.svg"),
    ),
    (
        "icons/split.svg",
        include_bytes!("../assets/icons/split.svg"),
    ),
    (
        "icons/clip-mute.svg",
        include_bytes!("../assets/icons/clip-mute.svg"),
    ),
    (
        "icons/automation-curve.svg",
        include_bytes!("../assets/icons/automation-curve.svg"),
    ),
    ("icons/gear.svg", include_bytes!("../assets/icons/gear.svg")),
    (
        "icons/snowflake.svg",
        include_bytes!("../assets/icons/snowflake.svg"),
    ),
    (
        "icons/brush.svg",
        include_bytes!("../assets/icons/brush.svg"),
    ),
    (
        "icons/magnet.svg",
        include_bytes!("../assets/icons/magnet.svg"),
    ),
    ("icons/wave.svg", include_bytes!("../assets/icons/wave.svg")),
    (
        "icons/keyboard.svg",
        include_bytes!("../assets/icons/keyboard.svg"),
    ),
    (KNOB_TRACK, include_bytes!("../assets/icons/knob-track.svg")),
    (
        FADER_HANDLE,
        include_bytes!("../assets/icons/fader-handle.svg"),
    ),
    (PLAYHEAD, include_bytes!("../assets/icons/playhead.svg")),
    (LOGO, include_bytes!("../assets/icons/logo.svg")),
    (
        LOGO_DIAMOND,
        include_bytes!("../assets/icons/logo-diamond.svg"),
    ),
    (MARK, include_bytes!("../assets/icons/mark.svg")),
    (
        MARK_DIAMOND,
        include_bytes!("../assets/icons/mark-diamond.svg"),
    ),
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
        "icons/follow.svg",
        include_bytes!("../assets/icons/follow.svg"),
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
        if let Some(svg) = wave_shape_svg(path) {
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

    const ALL: [Icon; 33] = [
        Icon::Brush,
        Icon::Headphones,
        Icon::HeadphonesAuto,
        Icon::Select,
        Icon::Split,
        Icon::ClipMute,
        Icon::AutomationCurve,
        Icon::Snowflake,
        Icon::Gear,
        Icon::Magnet,
        Icon::Wave,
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
        assert!(up.contains("M10.000 5.500L10.000 0.500"), "{up}");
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
    fn a_pulse_is_drawn_as_wide_as_it_is() {
        let svg = |shape: WaveShape| wave_shape_svg(&shape.path()).unwrap();
        assert!(svg(WaveShape::pulse(0.5)).contains("M3 18V6H12.00V18H21"));
        assert!(svg(WaveShape::pulse(0.05)).contains("H3.90V18"));
        // Near widths share a picture.
        assert_eq!(WaveShape::pulse(0.51), WaveShape::pulse(0.49));
        for shape in [WaveShape::Sine, WaveShape::Saw, WaveShape::Triangle] {
            assert!(Assets.load(&shape.path()).unwrap().is_some());
        }
        assert!(wave_shape_svg("wave-shape/noise.svg").is_none());
        assert!(wave_shape_svg("wave-shape/101.svg").is_none());
    }

    #[test]
    fn unknown_assets_are_missing_not_errors() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
