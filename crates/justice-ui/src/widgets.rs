//! Small, reusable building blocks: buttons, knobs, faders, readouts.
//!
//! Widgets take the [`Theme`] explicitly so they never reach for globals while painting.
//! Dense, repeated controls (knobs, faders) are one painted element each, not a tree of
//! `div`s: every element costs layout, prepaint and paint on each frame it is drawn
//! (`docs/gpui.md`).

use crate::{
    icons,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, App, Bounds, Div, ElementId, Font, PaintQuad, Pixels, Rgba, SharedString, Stateful,
    TextRun, TransformationMatrix, Window, canvas, div, fill, point, prelude::*, px, size,
};

/// A small latched chip such as mute or solo.
pub fn chip(
    id: impl Into<ElementId>,
    t: &Theme,
    label: &'static str,
    active: bool,
    color: Rgba,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(theme::RADIUS)
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(gpui::FontWeight::BOLD)
        .bg(if active { color } else { t.control })
        .text_color(if active { t.on_accent } else { t.text_muted })
        .when(!active, |chip| {
            let (bg, fg) = (mix_over(t.control, t.text, 0.08), t.text);
            chip.hover(move |style| style.bg(bg).text_color(fg))
        })
        .child(label)
}

/// Width of a knob or selector slot.
pub const KNOB_WIDTH: f32 = 52.0;
/// Height of a knob: label, ring and value.
pub const KNOB_HEIGHT: f32 = 62.0;
/// Knob ring diameter; `assets/icons/knob-track.svg` is drawn for this size's ring geometry.
const KNOB_SIZE: f32 = 32.0;

/// A rotary parameter: label, ring and value, as one element (`docs/gpui.md`).
///
/// `normalized` is 0..=1. Bipolar knobs draw their value arc from the centre.
pub fn knob(
    t: &Theme,
    label: impl Into<SharedString>,
    value: String,
    normalized: f32,
    bipolar: bool,
) -> AnyElement {
    knob_named(t, label.into(), value, normalized, bipolar, false)
}

/// A [`knob`] with its name between the ring and the value: the side panels' knobs.
pub(crate) fn knob_over_name(
    t: &Theme,
    label: impl Into<SharedString>,
    value: String,
    normalized: f32,
) -> AnyElement {
    knob_named(t, label.into(), value, normalized, false, true)
}

/// [`knob_over_name`] for a value that goes both ways from the middle: its arc starts at
/// the top.
pub(crate) fn knob_over_name_bipolar(
    t: &Theme,
    label: impl Into<SharedString>,
    value: String,
    normalized: f32,
) -> AnyElement {
    knob_named(t, label.into(), value, normalized, true, true)
}

fn knob_named(
    t: &Theme,
    label: SharedString,
    value: String,
    normalized: f32,
    bipolar: bool,
    name_under: bool,
) -> AnyElement {
    let normalized = normalized.clamp(0.0, 1.0);
    let arc = icons::knob_arc(normalized, bipolar);
    let needle = icons::knob_pointer(normalized);
    let value = SharedString::from(value);
    let (label_color, value_color) = (t.text_muted, t.text);
    // Knobs sit on device cards.
    let groove = t.knob_track(t.elevated);
    let (fill, pointer, tick) = (t.accent, t.text, t.text_muted);

    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            let center_x = bounds.center().x;
            let ui = window.text_style().font();
            let mono = Font {
                family: theme::mono_font(),
                ..ui.clone()
            };
            // The value is at the foot either way; the name takes the top, or the line over
            // the value with the ring moved up.
            let top = bounds.origin.y;
            let (name_y, ring_y) = if name_under {
                (top + px(KNOB_SIZE + 3.0), top)
            } else {
                (top, top + px(13.0))
            };
            paint_text(
                window,
                cx,
                &label,
                &ui,
                crate::theme::FONT_SMALL,
                label_color,
                point(center_x, name_y),
                Align::Center,
            );

            let ring = Bounds::new(
                point(center_x - px(KNOB_SIZE / 2.0), ring_y),
                size(px(KNOB_SIZE), px(KNOB_SIZE)),
            );
            let unit = TransformationMatrix::unit();
            window
                .paint_svg(ring, icons::KNOB_TRACK.into(), unit, groove.into(), cx)
                .ok();
            if let Some(arc) = arc.clone() {
                window.paint_svg(ring, arc, unit, fill.into(), cx).ok();
            }

            // A bipolar knob's centre: a tick at 12 o'clock, outside the ring.
            if bipolar {
                window.paint_quad(rect(
                    Bounds::new(
                        point(center_x - px(0.75), ring.top() - px(2.0)),
                        size(px(1.5), px(2.0)),
                    ),
                    0.75,
                    tick,
                ));
            }
            // The pointer: a tick on the inside of the ring, the centre empty.
            paint_pointer(window, cx, ring.center(), KNOB_POINTER, &needle, pointer);

            paint_text(
                window,
                cx,
                &value,
                &mono,
                crate::theme::FONT_SMALL,
                value_color,
                point(center_x, top + px(13.0 + KNOB_SIZE + 3.0)),
                Align::Center,
            );
        },
    )
    .flex_none()
    .w(px(KNOB_WIDTH))
    .h(px(KNOB_HEIGHT))
    .into_any_element()
}

/// Radius of the box a knob's pointer is drawn in: its tick reaches 95% of it.
const KNOB_POINTER: f32 = 11.0;
/// The same for a small (pan, send) knob.
const SMALL_POINTER: f32 = 7.5;

/// A knob's pointer: a tick from the ring's inside towards the centre (`icons::knob_pointer`).
fn paint_pointer(
    window: &mut Window,
    cx: &mut App,
    center: gpui::Point<Pixels>,
    radius: f32,
    needle: &SharedString,
    pointer: Rgba,
) {
    let bounds = Bounds::new(
        point(center.x - px(radius), center.y - px(radius)),
        size(px(radius * 2.0), px(radius * 2.0)),
    );
    window
        .paint_svg(
            bounds,
            needle.clone(),
            TransformationMatrix::unit(),
            pointer.into(),
            cx,
        )
        .ok();
}

/// Size of the mixer's pan knob.
pub const PAN_KNOB_SIZE: f32 = 22.0;

/// How a small knob looks at a value.
#[derive(Clone)]
pub(crate) struct SmallKnob {
    arc: Option<SharedString>,
    needle: SharedString,
    groove: Rgba,
    fill: Rgba,
    pointer: Rgba,
}

impl SmallKnob {
    /// A pan: its arc grows from the top towards the side the sound leans to, in one colour
    /// for left and another for right. `pan` is -1 (left) to 1.
    pub fn pan(t: &Theme, pan: f32) -> Self {
        let pan = pan.clamp(-1.0, 1.0);
        let normalized = (pan + 1.0) / 2.0;
        Self {
            arc: icons::knob_arc(normalized, true),
            needle: icons::knob_pointer(normalized),
            groove: knob_ground(t),
            // Left takes the accent, right the meters' amber: both read on every theme.
            fill: if pan < 0.0 { t.accent } else { t.meter_warn },
            pointer: if pan.abs() < 0.005 {
                t.text_muted
            } else {
                t.text
            },
        }
    }

    /// A level: its arc fills from off. Off, only the groove shows.
    pub fn level(t: &Theme, normalized: f32, fill: Rgba) -> Self {
        let normalized = normalized.clamp(0.0, 1.0);
        let on = normalized > 0.0;
        Self {
            arc: on.then(|| icons::knob_arc(normalized, false)).flatten(),
            needle: icons::knob_pointer(normalized),
            groove: knob_ground(t),
            fill,
            pointer: if on { t.text } else { t.text_disabled },
        }
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let unit = TransformationMatrix::unit();
        window
            .paint_svg(
                bounds,
                icons::KNOB_TRACK.into(),
                unit,
                self.groove.into(),
                cx,
            )
            .ok();
        if let Some(arc) = self.arc.clone() {
            window
                .paint_svg(bounds, arc, unit, self.fill.into(), cx)
                .ok();
        }
        paint_pointer(
            window,
            cx,
            bounds.center(),
            SMALL_POINTER,
            &self.needle,
            self.pointer,
        );
    }

    fn element(self) -> AnyElement {
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| self.paint(bounds, window, cx),
        )
        .flex_none()
        .size(px(PAN_KNOB_SIZE))
        .into_any_element()
    }
}

/// The mixer's pan knob.
pub fn pan_knob(t: &Theme, pan: f32) -> AnyElement {
    SmallKnob::pan(t, pan).element()
}

/// A track header's volume knob, the size of the pan knob.
pub(crate) fn volume_knob(t: &Theme, normalized: f32) -> AnyElement {
    SmallKnob::level(t, normalized, t.accent).element()
}

/// The ring of a small knob: a grey that reaches 3:1 even on a selected strip's `control`.
fn knob_ground(t: &Theme) -> Rgba {
    t.knob_track(t.control)
}

/// A send's knob, the size of the pan knob: amber when the send is taken before the fader,
/// the accent after it.
pub fn send_knob(t: &Theme, normalized: f32, pre_fader: bool) -> AnyElement {
    let fill = if pre_fader { t.meter_warn } else { t.accent };
    SmallKnob::level(t, normalized, fill).element()
}

/// A labelled discrete value (waveform, filter type) styled like a knob slot.
pub fn selector(t: &Theme, label: &'static str, value: &'static str) -> Div {
    labelled(
        t,
        label,
        div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .w(px(46.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(t.control)
            .border_1()
            .border_color(t.border)
            .text_size(crate::theme::FONT_SMALL)
            .text_color(t.text)
            .child(value),
    )
}

/// A control under its name, as tall as a knob so that the names in a row line up.
pub(crate) fn labelled(t: &Theme, label: &'static str, control: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.0))
        .min_w(px(KNOB_WIDTH))
        .h(px(KNOB_HEIGHT))
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(label),
        )
        .child(control)
}

/// A button with the shape of a wave, in the accent while it is the chosen one.
pub(crate) fn wave_button(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    shape: crate::icons::WaveShape,
    chosen: bool,
) -> gpui::Stateful<Div> {
    let hover = mix_over(t.control, t.text, 0.08);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.0))
        .rounded(theme::RADIUS_SMALL)
        .border_1()
        .border_color(if chosen { t.accent } else { t.border })
        .bg(if chosen { menu_open(t) } else { t.control })
        .when(!chosen, |button| button.hover(move |style| style.bg(hover)))
        .child(
            gpui::svg()
                .path(shape.path())
                .size(px(18.0))
                .text_color(if chosen { t.accent } else { t.text_muted }),
        )
}

/// A line of text that reads upwards, `length` px tall from its foot, cut short with "…"
/// when it is longer.
pub(crate) fn sideways(text: SharedString, length: f32, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            let mut font = window.text_style().font();
            font.weight = gpui::FontWeight::SEMIBOLD;
            let fits = |text: &str| {
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(text.to_owned()),
                    px(icons::SIDEWAYS_TEXT),
                    &[run],
                    None,
                );
                line.width <= px(length)
            };
            let text = shortened(&text.replace('\n', " "), fits);
            window
                .paint_svg(
                    bounds,
                    icons::sideways(&text, length as u32),
                    TransformationMatrix::unit(),
                    color.into(),
                    cx,
                )
                .ok();
        },
    )
    .flex_none()
    .w(px(icons::SIDEWAYS_WIDTH))
    .h(px(length))
}

/// `text`, or as much of its start as `fits` with "…" after it.
fn shortened(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_owned();
    }
    let mut letters: Vec<char> = text.chars().collect();
    while letters.pop().is_some() {
        let cut = format!("{}…", letters.iter().collect::<String>().trim_end());
        if fits(&cut) {
            return cut;
        }
    }
    String::new()
}

/// What scrolls in a sheet. Its content is one child that keeps its full height: straight in
/// the scrolling column, wrapped texts are squeezed to fewer lines than they have and the
/// scrolling stops before the foot.
pub(crate) fn scroller(id: &'static str, content: gpui::Div) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, px};
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .overflow_y_scroll()
        .child(content.flex_none())
}

/// One line of text in the room it gets, in the style around it, ending in "…" when it is
/// longer. (GPUI's own ellipsis needs a fixed width; in a row that stretches it cuts the
/// text in the middle of a letter.)
pub(crate) fn line(text: impl Into<SharedString>) -> gpui::Canvas<()> {
    use gpui::Styled;
    let text = text.into();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            let shape = |text: &str, window: &Window| {
                let run = style.to_run(text.len());
                window
                    .text_system()
                    .shape_line(text.to_owned().into(), size, &[run], None)
            };
            let room = bounds.size.width;
            let shown = shortened(&text, |text| shape(text, window).width <= room);
            let height = size * 1.4;
            let at = point(
                bounds.left(),
                bounds.top() + (bounds.size.height - height) / 2.0,
            );
            shape(&shown, window).paint(at, height, window, cx).ok();
        },
    )
    .flex_1()
    .min_w(px(0.0))
    .h_full()
}

/// A filled circle as a quad: corner radii make it round, and GPUI antialiases its edge.
pub(crate) fn disc(center: gpui::Point<Pixels>, radius: f32, color: Rgba) -> PaintQuad {
    rect(
        Bounds::new(
            point(center.x - px(radius), center.y - px(radius)),
            size(px(radius * 2.0), px(radius * 2.0)),
        ),
        radius,
        color,
    )
}

/// A filled rounded rectangle.
fn rect(bounds: Bounds<Pixels>, radius: f32, color: Rgba) -> PaintQuad {
    gpui::quad(
        bounds,
        px(radius),
        color,
        px(0.0),
        gpui::transparent_black(),
        gpui::BorderStyle::default(),
    )
}

/// Where a painted line of text sits relative to its anchor point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// The anchor is the left edge.
    Left,
    /// The anchor is the centre.
    Center,
}

/// Paints one line of text with its top at `anchor.y`.
///
/// GPUI caches shaped lines between frames, so painting text in a canvas costs a lookup.
#[allow(clippy::too_many_arguments)]
pub fn paint_text(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    font: &Font,
    font_size: Pixels,
    color: Rgba,
    anchor: gpui::Point<Pixels>,
    align: Align,
) {
    let text = SharedString::from(text.to_owned());
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, font_size, &[run], None);
    let x = match align {
        Align::Left => anchor.x,
        Align::Center => anchor.x - line.width / 2.0,
    };
    let _ = line.paint(point(x, anchor.y), font_size * 1.25, window, cx);
}

/// Width of a fader: its dB scale on the left, then the track that holds the meters, then
/// room for the level's handle on the right.
const FADER_WIDTH: f32 = FADER_TRACK_X + FADER_TRACK_WIDTH + FADER_HANDLE_WIDTH + 2.0;
/// Where the track starts, right of the scale, and its width: both meter wells and their
/// margins.
const FADER_TRACK_X: f32 = 22.0;
const FADER_TRACK_WIDTH: f32 = 2.0 * METER_WELL_WIDTH + (METER_WELL_STEP - METER_WELL_WIDTH) + 6.0;
/// The level's handle at the track's right edge.
const FADER_HANDLE_WIDTH: f32 = 6.0;
/// The gains marked beside a fader, each with a tick, down to silence at the foot. A
/// number goes with its tick where it has room; these come first, so 0, the foot and the
/// round steps keep theirs on a short fader.
const FADER_TICKS: [f32; 7] = [6.0, 0.0, -6.0, -12.0, -24.0, -48.0, f32::NEG_INFINITY];
const NUMBER_ORDER: [f32; 7] = [0.0, f32::NEG_INFINITY, -12.0, -24.0, -48.0, 6.0, -6.0];
/// The least height between two numbers' centres, and between two ticks.
const NUMBER_ROOM: f32 = 12.0;
const TICK_ROOM: f32 = 4.0;

/// Left edge of a fader's two meter wells, inside its track, their width and the distance
/// between them. The wells are painted empty here; `meters::overlay` fills them.
pub const METER_WELLS_X: f32 = FADER_TRACK_X + 3.0;
pub const METER_WELL_WIDTH: f32 = 5.0;
pub const METER_WELL_STEP: f32 = 7.0;

/// Height of a fader's handle; the handle travels the track minus this.
pub const FADER_CAP_HEIGHT: f32 = 12.0;

/// Shortest a fader gets when its strip is squeezed.
pub const FADER_MIN_HEIGHT: f32 = 48.0;

/// A vertical fader: one track holding the two meters, the level as a line across it with a
/// handle on the right, and the dB scale on the left, as one element. It fills the height
/// its parent gives it; `on_layout` receives that height each frame.
pub fn fader(t: &Theme, volume_db: f32, on_layout: impl Fn(f32) + 'static) -> AnyElement {
    let normalized = fader_position(volume_db);
    let cap_height = FADER_CAP_HEIGHT;
    let track = t.canvas;
    let well_color = mix_over(t.canvas, t.text, 0.06);
    let mark = t.text_muted;
    let line = t.text;
    let font = gpui::font(theme::mono_font());

    canvas(
        move |bounds, _, _| on_layout(f32::from(bounds.size.height)),
        move |bounds, (), window, cx| {
            let well = f32::from(bounds.size.height);
            let half = cap_height / 2.0;
            let travel = well - cap_height;
            let at = |x: f32, y: f32, w: f32, h: f32| {
                Bounds::new(
                    point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
                    size(px(w), px(h)),
                )
            };
            // The scale, for the level and the meters alike: a tick at each mark, and numbers
            // where they fit. A very short fader has no room for it.
            let y_of = |db: f32| (1.0 - fader_position(db)) * travel + half;
            if travel >= 60.0 {
                // A tick that would come too close to the last one drawn is left out: low
                // on a short fader the steps bunch together.
                let mut last = f32::NEG_INFINITY;
                for db in FADER_TICKS {
                    let y = y_of(db);
                    if y - last < TICK_ROOM {
                        continue;
                    }
                    last = y;
                    window.paint_quad(rect(at(FADER_TRACK_X - 6.0, y, 4.0, 1.0), 0.5, mark));
                }
                let mut shown: Vec<f32> = Vec::new();
                for db in NUMBER_ORDER {
                    let y = y_of(db);
                    if shown.iter().any(|other| (other - y).abs() < NUMBER_ROOM) {
                        continue;
                    }
                    shown.push(y);
                    paint_text(
                        window,
                        cx,
                        &fader_mark(db),
                        &font,
                        crate::theme::FONT_SMALL,
                        mark,
                        point(bounds.origin.x + px(8.0), bounds.origin.y + px(y - 6.0)),
                        Align::Center,
                    );
                }
            }
            // The track, with the two meter wells inside, as long as the handle's travel:
            // one scale reads both.
            window.paint_quad(rect(
                at(FADER_TRACK_X, half - 3.0, FADER_TRACK_WIDTH, travel + 6.0),
                4.0,
                track,
            ));
            for x in [METER_WELLS_X, METER_WELLS_X + METER_WELL_STEP] {
                window.paint_quad(rect(at(x, half, METER_WELL_WIDTH, travel), 1.0, well_color));
            }
            // The level: a line across the track and a handle on its right.
            let y = (1.0 - normalized) * travel + half;
            window.paint_quad(rect(
                at(FADER_TRACK_X - 2.0, y - 1.0, FADER_TRACK_WIDTH + 4.0, 2.0),
                1.0,
                line,
            ));
            window
                .paint_svg(
                    at(
                        FADER_TRACK_X + FADER_TRACK_WIDTH + 1.0,
                        y - half,
                        FADER_HANDLE_WIDTH,
                        cap_height,
                    ),
                    icons::FADER_HANDLE.into(),
                    TransformationMatrix::unit(),
                    line.into(),
                    cx,
                )
                .ok();
        },
    )
    .flex_none()
    .w(px(FADER_WIDTH))
    .h_full()
    .min_h(px(FADER_MIN_HEIGHT))
    .into_any_element()
}

/// The fader's scale: (dB, travel) points, joined by straight lines. Around 0 dB, where
/// a mix is set, it is finest (6 dB is a sixth of the travel); further down it is coarser.
/// Faders, the meters beside them and dragging them all use it; the saved volume is
/// still in dB, so this changes only how the travel reads.
const FADER_TAPER: [(f32, f32); 8] = [
    (-60.0, 0.0),
    (-48.0, 0.08),
    (-36.0, 0.18),
    (-24.0, 0.32),
    (-12.0, 0.52),
    (-6.0, 0.66),
    (0.0, 0.82),
    (6.0, 1.0),
];

/// A fader scale mark, without its sign: there is no room, and 0 tells above from below.
fn fader_mark(db: f32) -> String {
    if db == f32::NEG_INFINITY {
        return "∞".into();
    }
    format!("{:.0}", db.abs())
}

/// A send knob's scale, as [`FADER_TAPER`]: off at the bottom, about -24 dB one pixel up
/// (of `controls::SEND_TRAVEL`), the usable -12 to 0 dB in the next third of the travel, finest around 0 dB.
const SEND_TAPER: [(f32, f32); 6] = [
    (-60.0, 0.0),
    (-24.0, 0.008),
    (-12.0, 0.16),
    (-6.0, 0.33),
    (0.0, 0.8),
    (6.0, 1.0),
];

/// Fader travel for a gain, 0 at -60 dB and below, 1 at +6 dB.
#[must_use]
pub fn fader_position(volume_db: f32) -> f32 {
    taper(&FADER_TAPER, volume_db, |(db, _)| db, |(_, at)| at)
}

/// The gain at a fader travel: the inverse of [`fader_position`].
#[must_use]
pub fn fader_db(position: f32) -> f32 {
    taper(&FADER_TAPER, position, |(_, at)| at, |(db, _)| db)
}

/// A send knob's travel for a level in dB, 0 at off.
#[must_use]
pub fn send_position(level_db: f32) -> f32 {
    taper(&SEND_TAPER, level_db, |(db, _)| db, |(_, at)| at)
}

/// The send level at a knob travel: the inverse of [`send_position`].
#[must_use]
pub fn send_db(position: f32) -> f32 {
    taper(&SEND_TAPER, position, |(_, at)| at, |(db, _)| db)
}

/// Reads a (dB, travel) table from one column to the other, between its points.
fn taper(
    table: &[(f32, f32)],
    x: f32,
    from: impl Fn((f32, f32)) -> f32,
    to: impl Fn((f32, f32)) -> f32,
) -> f32 {
    let first = table[0];
    let last = table[table.len() - 1];
    if x <= from(first) {
        return to(first);
    }
    if x >= from(last) {
        return to(last);
    }
    let pair = table
        .windows(2)
        .find(|pair| x <= from(pair[1]))
        .unwrap_or(&table[table.len() - 2..]);
    let (a, b) = (pair[0], pair[1]);
    let t = (x - from(a)) / (from(b) - from(a));
    to(a) + t * (to(b) - to(a))
}

/// Blends `over` on top of `base` at the given strength, for hover and pressed states.
#[must_use]
pub fn mix_over(base: Rgba, over: Rgba, amount: f32) -> Rgba {
    let amount = amount * over.a;
    Rgba {
        r: base.r + (over.r - base.r) * amount,
        g: base.g + (over.g - base.g) * amount,
        b: base.b + (over.b - base.b) * amount,
        a: base.a,
    }
}

/// The playhead: a line under a rounded pointer, its tip at `top` + the pointer's height.
/// The pointer is an SVG (`DESIGN.md` §9: a fixed drawn shape), the line a quad.
pub fn paint_playhead(
    window: &mut Window,
    cx: &mut App,
    x: Pixels,
    top: Pixels,
    height: Pixels,
    color: Rgba,
) {
    let (w, h) = crate::icons::PLAYHEAD_SIZE;
    window.paint_quad(fill(
        Bounds::new(
            point(x - px(0.5), top + px(h - 2.0)),
            size(px(2.0), height - px(h - 2.0)),
        ),
        color,
    ));
    let head = Bounds::new(point(x + px(0.5) - px(w / 2.0), top), size(px(w), px(h)));
    window
        .paint_svg(
            head,
            crate::icons::PLAYHEAD.into(),
            gpui::TransformationMatrix::unit(),
            color.into(),
            cx,
        )
        .ok();
}

/// A colour's grey of the same lightness: theme colours tinted by the desktop theme (a warm
/// foreground, say) read as neutral where a neutral is meant, like piano keys.
#[must_use]
pub fn neutral(color: Rgba) -> Rgba {
    let luma = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    Rgba {
        r: luma,
        g: luma,
        b: luma,
        a: color.a,
    }
}

/// Text being edited in a one-line field: highlighted while it is all selected (the first key
/// typed replaces it), otherwise with a caret `caret` pixels tall where typing goes.
pub(crate) fn edited_text(
    t: &Theme,
    typed: &crate::text_input::Typed,
    caret: f32,
) -> gpui::AnyElement {
    use gpui::{IntoElement, ParentElement, Styled, div, px};
    if typed.selected {
        div()
            .px(px(1.0))
            .rounded(px(2.0))
            .bg(mix_over(t.canvas, t.accent, 0.45))
            .text_color(t.text)
            .child(typed.text.clone())
            .into_any_element()
    } else {
        let (before, after) = typed.text.split_at(typed.cursor);
        div()
            .flex()
            .items_center()
            .child(SharedString::from(before.to_owned()))
            // No width of its own, so the text does not shift as the caret passes.
            .child(
                div().relative().flex_none().w(px(0.0)).h(px(caret)).child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .w(px(1.0))
                        .h_full()
                        .bg(t.accent),
                ),
            )
            .child(SharedString::from(after.to_owned()))
            .into_any_element()
    }
}

/// What a button does, and its shortcut, shown when the pointer rests on it: for an element's
/// `tooltip`.
pub(crate) fn tip(
    text: impl Into<SharedString>,
    command: Option<crate::palette::Command>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    use gpui::AppContext;
    let text = text.into();
    let keys = command.and_then(crate::app::shortcut_for);
    move |_, cx| {
        let text = text.clone();
        let from = TIPS_FROM.load(std::sync::atomic::Ordering::Relaxed);
        cx.new(|_| Tip { text, keys, from }).into()
    }
}

/// Set while a menu or list is open: a tooltip would lie over it.
pub(crate) static NO_TIPS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Counts the layout moving under a pointer at rest: a tip from before does not show.
static TIPS_FROM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Takes down the tip that shows: its button is about to move away from it.
pub(crate) fn drop_tip() {
    TIPS_FROM.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

struct Tip {
    text: SharedString,
    keys: Option<&'static str>,
    from: u32,
}

impl gpui::Render for Tip {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut gpui::Context<'_, Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled, div, px};
        if NO_TIPS.load(std::sync::atomic::Ordering::Relaxed)
            || self.from != TIPS_FROM.load(std::sync::atomic::Ordering::Relaxed)
        {
            return div();
        }
        let t = theme::active(cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text)
            .child(self.text.clone())
            .children(
                self.keys
                    .map(|keys| div().text_color(t.text_muted).child(keys)),
            )
    }
}

/// The background of a button whose menu is open: the accent, softly.
pub(crate) fn menu_open(t: &Theme) -> gpui::Rgba {
    mix_over(t.panel, t.accent, 0.24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_cut_with_an_ellipsis() {
        let fits = |text: &str| text.chars().count() <= 8;
        assert_eq!(shortened("Reverb", fits), "Reverb");
        assert_eq!(shortened("Surge XT Effects", fits), "Surge X…");
        assert_eq!(
            shortened("Surge  Xtra", |t| t.chars().count() <= 7),
            "Surge…"
        );
    }

    #[test]
    fn a_send_from_off_reaches_a_usable_level_soon() {
        // The knob's travel is 120 px (controls::SEND_TRAVEL).
        let px = |db: f32| send_position(db) * 120.0;
        // The first pixel up from off can already be heard, and the next ones go on from there.
        assert!((send_db(1.0 / 120.0) - -24.0).abs() < 1.0);
        assert!((send_db(4.0 / 120.0) - -22.0).abs() < 1.5);
        // -12 dB within 40 px, and 0 dB is still finer than the rest.
        assert!(px(-12.0) < 40.0);
        assert!(px(-6.0) <= 40.0);
        assert!((px(0.0) - px(-6.0)) / 6.0 > (px(-12.0) - px(-24.0)) / 12.0);
        // Down past the end is off again, and each way round holds.
        assert_eq!(send_db(0.0), -60.0);
        for db in [-60.0, -30.0, -12.0, -3.0, 0.0, 6.0] {
            assert!((send_db(send_position(db)) - db).abs() < 1e-3, "{db}");
        }
    }

    #[test]
    fn fader_marks_are_short_and_6_and_0_stand_apart() {
        assert_eq!(fader_mark(6.0), "6");
        assert_eq!(fader_mark(0.0), "0");
        assert_eq!(fader_mark(-12.0), "12");
        assert_eq!(fader_mark(f32::NEG_INFINITY), "∞");
        // On the shortest fader with every mark (110 px of travel), 6 and 0 are more than
        // a line of 8 px text apart.
        let gap = (fader_position(6.0) - fader_position(0.0)) * 110.0;
        assert!(gap > 12.0, "{gap}");
    }

    #[test]
    fn fader_maps_unity_near_the_top_and_is_finest_there() {
        assert_eq!(fader_position(-96.0), 0.0);
        assert_eq!(fader_position(6.0), 1.0);
        assert!((fader_position(0.0) - 0.82).abs() < 1e-6);
        // Each way round, and in order.
        for db in [-60.0, -50.0, -30.0, -12.0, -3.0, 0.0, 2.5, 6.0] {
            assert!((fader_db(fader_position(db)) - db).abs() < 1e-3, "{db}");
        }
        // -6 to +6 dB takes a third of the travel: on a 150 px fader, 40 px is about
        // 9 dB, not the 17 of a straight scale.
        let span = fader_position(6.0) - fader_position(-6.0);
        assert!((span - 0.34).abs() < 1e-6);
        let per_px = 12.0 / (span * 150.0);
        assert!(per_px * 40.0 < 10.0);
    }
}
