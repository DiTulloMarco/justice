//! The EQ: a graph with a dot per band and one row of values for the band picked. Large in
//! the device chain, small in the Channel panel; the same gestures in both.
//!
//! A dot dragged sets its band's frequency and gain, scrolled or dragged with Alt its width;
//! a double-click switches it on or off, and on empty space puts a new band there.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    controls, curve, format,
    icons::{self, Icon},
    region::WorkspaceHandle,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    App, Bounds, ClickEvent, Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, Rgba, ScrollWheelEvent, Stateful, Window, canvas, div, fill, point, prelude::*, px,
    quad, size,
};
use justice_core::{
    Coalesce, Effect, EffectId, EffectKind, EffectParam, EqBand, EqSettings, Param, Project, Track,
    TrackId,
};
use justice_i18n::{msg, tr};

/// The frequencies the curve spans, and the gain at its top (the bands reach ±18 dB).
const LOW_HZ: f32 = 20.0;
const HIGH_HZ: f32 = 20_000.0;
const TOP_DB: f32 = 21.0;
/// The small graph's height, and the large one's size: it grows with the dock.
const SMALL_HEIGHT: f32 = 112.0;
const BIG_WIDTH: f32 = 560.0;
const BIG_LEAST: f32 = 90.0;
/// Shift divides the speed of a drag by this, as for knobs.
const FINE: f32 = 10.0;
/// A dot's radius, and how near a press takes it.
const DOT: f32 = 5.0;
const REACH: f32 = 14.0;
/// Pixels of an Alt drag that double or halve a band's width.
const WIDTH_TRAVEL: f32 = 60.0;
/// Where a cut starts when it is switched on without ever having been moved.
const LOW_CUT_START: f32 = 80.0;
const HIGH_CUT_START: f32 = 12_000.0;

const ALL: [EqBand; 8] = [
    EqBand::LowCut,
    EqBand::Low,
    EqBand::Bell1,
    EqBand::Bell2,
    EqBand::Mid,
    EqBand::Bell3,
    EqBand::High,
    EqBand::HighCut,
];

/// The bells, in the order a new band takes them.
const BELLS: [EqBand; 4] = [EqBand::Bell1, EqBand::Bell2, EqBand::Bell3, EqBand::Mid];

fn name(band: EqBand) -> &'static str {
    match band {
        EqBand::LowCut => tr("Low cut"),
        EqBand::Low => tr("Low shelf"),
        EqBand::Bell1 => tr("Bell 1"),
        EqBand::Bell2 => tr("Bell 2"),
        EqBand::Mid => tr("Mid"),
        EqBand::Bell3 => tr("Bell 3"),
        EqBand::High => tr("High shelf"),
        EqBand::HighCut => tr("High cut"),
    }
}

fn freq(band: EqBand) -> EffectParam {
    match band {
        EqBand::LowCut => EffectParam::EqLowCut,
        EqBand::Low => EffectParam::EqLowFreq,
        EqBand::Bell1 => EffectParam::EqBell1Freq,
        EqBand::Bell2 => EffectParam::EqBell2Freq,
        EqBand::Mid => EffectParam::EqMidFreq,
        EqBand::Bell3 => EffectParam::EqBell3Freq,
        EqBand::High => EffectParam::EqHighFreq,
        EqBand::HighCut => EffectParam::EqHighCut,
    }
}

fn gain(band: EqBand) -> Option<EffectParam> {
    match band {
        EqBand::LowCut | EqBand::HighCut => None,
        EqBand::Low => Some(EffectParam::EqLowGain),
        EqBand::Bell1 => Some(EffectParam::EqBell1Gain),
        EqBand::Bell2 => Some(EffectParam::EqBell2Gain),
        EqBand::Mid => Some(EffectParam::EqMidGain),
        EqBand::Bell3 => Some(EffectParam::EqBell3Gain),
        EqBand::High => Some(EffectParam::EqHighGain),
    }
}

fn width(band: EqBand) -> Option<EffectParam> {
    match band {
        EqBand::Bell1 => Some(EffectParam::EqBell1Q),
        EqBand::Bell2 => Some(EffectParam::EqBell2Q),
        EqBand::Mid => Some(EffectParam::EqMidQ),
        EqBand::Bell3 => Some(EffectParam::EqBell3Q),
        EqBand::LowCut | EqBand::Low | EqBand::High | EqBand::HighCut => None,
    }
}

/// A band's frequency and gain (a cut has none).
fn of(band: EqBand, eq: &EqSettings) -> (f32, f32) {
    match band {
        EqBand::LowCut => (eq.low_cut_hz, 0.0),
        EqBand::Low => (eq.low_hz, eq.low_gain_db),
        EqBand::Bell1 => (eq.bells[0].hz, eq.bells[0].gain_db),
        EqBand::Bell2 => (eq.bells[1].hz, eq.bells[1].gain_db),
        EqBand::Mid => (eq.mid_hz, eq.mid_gain_db),
        EqBand::Bell3 => (eq.bells[2].hz, eq.bells[2].gain_db),
        EqBand::High => (eq.high_hz, eq.high_gain_db),
        EqBand::HighCut => (eq.high_cut_hz, 0.0),
    }
}

/// Where a band's dot is on the graph, as fractions of its width and height.
fn place(band: EqBand, eq: &EqSettings) -> (f32, f32) {
    let (hz, db) = of(band, eq);
    (x_of(hz), y_of(db))
}

/// Whether a band does its work: switched on, and a cut not all the way open.
fn works(band: EqBand, eq: &EqSettings) -> bool {
    eq.is_on(band)
        && match band {
            EqBand::LowCut => eq.low_cut_hz > EqSettings::LOW_CUT_OFF,
            EqBand::HighCut => eq.high_cut_hz < EqSettings::HIGH_CUT_OFF,
            _ => true,
        }
}

/// A bell that is off and flat is spare: it has no dot until a double-click puts it to use.
fn spare(band: EqBand, eq: &EqSettings) -> bool {
    BELLS.contains(&band) && !eq.is_on(band) && of(band, eq).1 == 0.0
}

/// Switches a band; a cut that was never moved starts where it can be heard.
fn switch(eq: &mut EqSettings, band: EqBand, on: bool) {
    if on && eq.low_cut_hz <= EqSettings::LOW_CUT_OFF && band == EqBand::LowCut {
        eq.low_cut_hz = LOW_CUT_START;
    }
    if on && eq.high_cut_hz >= EqSettings::HIGH_CUT_OFF && band == EqBand::HighCut {
        eq.high_cut_hz = HIGH_CUT_START;
    }
    eq.switch(band, on);
}

/// Puts a spare bell at a frequency and gain. `None` when all are in use.
fn add(eq: &mut EqSettings, hz: f32, db: f32) -> Option<EqBand> {
    let band = BELLS.into_iter().find(|band| spare(*band, eq))?;
    let index = match band {
        EqBand::Bell1 => Some(0),
        EqBand::Bell2 => Some(1),
        EqBand::Bell3 => Some(2),
        _ => None,
    };
    // Any track and effect do: the range is the parameter's.
    let clamp = |param: EffectParam, value: f32| {
        let param = Param::Effect(TrackId::new(0), EffectId::new(0), param);
        param.spec().quantize(f64::from(value)) as f32
    };
    let hz = clamp(freq(band), hz);
    let db = clamp(gain(band)?, db);
    if let Some(index) = index {
        eq.bells[index].hz = hz;
        eq.bells[index].gain_db = db;
        eq.bells[index].q = 1.0;
    } else {
        eq.mid_hz = hz;
        eq.mid_gain_db = db;
        eq.mid_q = 1.0;
    }
    eq.switch(band, true);
    Some(band)
}

/// A new EQ: its shelves and one bell ready, the other bells spare.
pub(crate) fn fresh() -> EqSettings {
    EqSettings {
        off: vec![EqBand::Bell1, EqBand::Bell2, EqBand::Bell3],
        ..EqSettings::default()
    }
}

/// A cut's frequency, or that it is off.
pub(crate) fn low_cut(hz: f64) -> String {
    if hz <= f64::from(EqSettings::LOW_CUT_OFF) {
        tr("Off").to_owned()
    } else {
        format::hertz(hz as f32)
    }
}

fn high_cut(hz: f64) -> String {
    if hz >= f64::from(EqSettings::HIGH_CUT_OFF) {
        tr("Off").to_owned()
    } else {
        format::hertz(hz as f32)
    }
}

fn freq_text(band: EqBand) -> fn(f64) -> String {
    match band {
        EqBand::LowCut => low_cut,
        EqBand::HighCut => high_cut,
        _ => |v| format::hertz(v as f32),
    }
}

/// A band being dragged on the graph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandDrag {
    track: TrackId,
    effect: EffectId,
    band: EqBand,
    /// The graph's size when the drag began.
    size: (f32, f32),
    /// Where the drag has brought it, as fractions of the graph; may be past the band's
    /// range, so it comes back only when the pointer does.
    at: (f32, f32),
    /// With Alt: the width it has brought the band to.
    q: Option<f32>,
    pointer: Point<Pixels>,
    /// Whether an edit has been committed during this drag.
    committed: bool,
}

pub(crate) fn x_of(hz: f32) -> f32 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

pub(crate) fn hz_at(x: f32) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(x)
}

fn y_of(db: f32) -> f32 {
    0.5 - db / (2.0 * TOP_DB)
}

fn db_at(y: f32) -> f32 {
    (0.5 - y) * 2.0 * TOP_DB
}

/// The band whose dot is under `at` (fractions) on a graph of `size` pixels.
fn band_under(eq: &EqSettings, at: (f32, f32), (width, height): (f32, f32)) -> Option<EqBand> {
    ALL.into_iter()
        .filter(|band| !spare(*band, eq))
        .map(|band| {
            let (x, y) = place(band, eq);
            let far = ((x - at.0) * width).hypot((y - at.1) * height);
            (band, far)
        })
        .filter(|(_, far)| *far <= REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(band, _)| band)
}

/// The EQ the spectrum is drawn behind: the first in the chain.
pub(crate) fn first_eq(track: &Track) -> Option<(&Effect, &EqSettings)> {
    track.effects.iter().find_map(|effect| match &effect.kind {
        EffectKind::Eq(eq) => Some((effect, eq)),
        _ => None,
    })
}

fn eq_of(project: &Project, track: TrackId, effect: EffectId) -> Option<&EqSettings> {
    let track = project.tracks.iter().find(|t| t.id == track)?;
    match &track.effects.iter().find(|e| e.id == effect)?.kind {
        EffectKind::Eq(eq) => Some(eq),
        _ => None,
    }
}

/// What a graph needs to know besides its settings.
#[derive(Clone, PartialEq)]
pub(crate) struct EqSlot {
    /// The band whose values are shown, and the one under the pointer.
    pub band: EqBand,
    pub hover: Option<(EffectId, EqBand)>,
    /// Where the track's first EQ is painted, for the spectrum over it.
    pub place: BoundsCell,
}

/// The graph's frame, without what is in it.
fn frame(t: &Theme) -> Stateful<Div> {
    div()
        .id("eq-graph")
        .relative()
        .w_full()
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .bg(t.canvas)
        .border_1()
        .border_color(t.border)
}

/// The small graph with nothing on it: a track without an EQ.
pub(crate) fn empty(t: &Theme) -> Stateful<Div> {
    let (grid, ink) = (t.border, t.text_muted);
    frame(t).flex_none().h(px(SMALL_HEIGHT)).child(
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                paint_grid(window, bounds, grid, false);
                paint_labels(window, cx, bounds, &[], ink, false);
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// The graph and, under it, the picked band's values.
#[allow(clippy::too_many_arguments)]
pub(crate) fn editor(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    effect: &Effect,
    eq: &EqSettings,
    slot: &EqSlot,
    big: bool,
) -> Div {
    let first = first_eq(track).is_some_and(|(first, _)| first.id == effect.id);
    let (track, id) = (track.id, effect.id);
    let cell = if first {
        slot.place.clone()
    } else {
        BoundsCell::default()
    };
    let band = slot.band;
    let hover = slot
        .hover
        .filter(|(over, _)| *over == id)
        .map(|(_, band)| band);
    let rate = project.sample_rate.as_f64() as f32;
    let ink = if effect.enabled {
        widgets::mix_over(t.accent, t.text, 0.2)
    } else {
        t.text_disabled
    };
    let theme = t.clone();
    let settings = eq.clone();
    let painted = cell.0.clone();
    let graph = frame(t)
        .cursor_pointer()
        .child(
            canvas(
                move |bounds, _, _| painted.set(Some(bounds)),
                move |bounds, (), window, cx| {
                    let (t, eq) = (&theme, &settings);
                    paint_grid(window, bounds, t.border, big);
                    let ys = paint_curve(window, bounds, eq, rate, ink);
                    paint_labels(
                        window,
                        cx,
                        bounds,
                        &avoided(bounds, eq, &ys),
                        t.text_muted,
                        big,
                    );
                    for (index, each) in ALL.into_iter().enumerate() {
                        if !spare(each, eq) {
                            let look = Dot {
                                color: t.clip_color(index),
                                on: works(each, eq),
                                picked: each == band,
                            };
                            paint_dot(window, t, bounds, place(each, eq), &look);
                        }
                    }
                    if let Some(over) = hover {
                        paint_tip(window, cx, t, bounds, over, eq);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_down(MouseButton::Left, {
            let cell = cell.clone();
            ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if let Some(bounds) = cell.0.get() {
                    this.press_eq(track, id, bounds, event, cx);
                }
            })
        })
        .on_mouse_move({
            let cell = cell.clone();
            ws.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if let Some(bounds) = cell.0.get()
                    && this.drag.is_none()
                {
                    let over = this.eq_band_at(track, id, bounds, event.position);
                    this.hover_eq(over.map(|band| (id, band)), cx);
                }
            })
        })
        .on_hover(ws.listener(|this, hovered: &bool, _, cx| {
            if !hovered && this.drag.is_none() {
                this.hover_eq(None, cx);
            }
        }))
        .on_scroll_wheel(
            ws.listener(move |this, event: &ScrollWheelEvent, window, cx| {
                let over = cell
                    .0
                    .get()
                    .and_then(|bounds| this.eq_band_at(track, id, bounds, event.position));
                if let Some((band, width)) = over.and_then(|band| Some((band, width(band)?))) {
                    let param = Param::Effect(track, id, width);
                    if this.wheel_turns(param, cx) {
                        this.eq_band = band;
                        this.wheel_param(param, event, window, cx);
                    }
                }
            }),
        )
        .help(tr(
            "EQ: drag a dot for its frequency and gain, scroll on it (or Alt+drag) for its width; \
             double-click a dot to switch it on or off, empty space to add a band",
        ));
    let graph = if big {
        graph.flex_1().min_h(px(BIG_LEAST))
    } else {
        graph.flex_none().h(px(SMALL_HEIGHT))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(if big { 6.0 } else { 4.0 }))
        .when(big, |editor| {
            editor.flex_1().min_h(px(0.0)).w(px(BIG_WIDTH)).p(px(6.0))
        })
        .when(!big, Styled::flex_none)
        .child(graph)
        .child(fields(t, ws, project, track, id, eq, band, big))
}

/// The picked band's values, each dragged, scrolled or typed (double-click), and its switch.
#[allow(clippy::too_many_arguments)]
fn fields(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    effect: EffectId,
    eq: &EqSettings,
    band: EqBand,
    big: bool,
) -> Div {
    let on = works(band, eq);
    let color = ALL
        .iter()
        .position(|each| *each == band)
        .map_or(t.accent, |index| t.clip_color(index));
    let value = |label: &'static str, param, format: fn(f64) -> String| {
        let value = controls::value_text(ws, project, Param::Effect(track, effect, param), format);
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .when(big, |field| {
                field
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(theme::RADIUS_SMALL)
                    .bg(t.canvas)
                    .border_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(t.text_muted)
                            .child(label),
                    )
            })
            .child(
                div()
                    .font_family(theme::mono_font())
                    .text_color(if on { t.text } else { t.text_muted })
                    .child(value),
            )
    };
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(if big { 8.0 } else { 6.0 }))
        .text_size(px(if big { 12.0 } else { 10.0 }))
        .when(!big, |row| row.px(px(2.0)).justify_between())
        .child(
            div()
                .id("eq-band-switch")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(if big { 22.0 } else { 16.0 }))
                .rounded(theme::RADIUS_SMALL)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(icons::icon(
                    Icon::Power,
                    if big { 12.0 } else { 10.0 },
                    if on { t.accent } else { t.text_disabled },
                ))
                .help(if on {
                    tr("Switch this band off; its settings stay")
                } else {
                    tr("Switch this band on")
                })
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.switch_eq_band(track, effect, band, cx);
                })),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .when(big, |row| {
                    row.w(px(96.0))
                        .child(div().size(px(8.0)).rounded_full().bg(color))
                })
                .text_color(t.text)
                .child(name(band)),
        )
        .child(value(tr("Freq"), freq(band), freq_text(band)))
        .children(gain(band).map(|gain| value(tr("Gain"), gain, |v| format::decibels(v as f32))))
        .children(width(band).map(|width| {
            let text: fn(f64) -> String = if big {
                |v| format!("{v:.2}")
            } else {
                |v| format!("Q {v:.2}")
            };
            value("Q", width, text)
        }))
}

/// Grid lines: where each is, and its label.
type Lines = &'static [(f32, &'static str)];

/// The lines across and up: frequencies, and gains.
fn lines(big: bool) -> (Lines, Lines) {
    const BIG_HZ: [(f32, &str); 10] = [
        (20.0, "20"),
        (50.0, "50"),
        (100.0, "100"),
        (200.0, "200"),
        (500.0, "500"),
        (1_000.0, "1k"),
        (2_000.0, "2k"),
        (5_000.0, "5k"),
        (10_000.0, "10k"),
        (20_000.0, "20k"),
    ];
    const BIG_DB: [(f32, &str); 7] = [
        (18.0, "+18"),
        (12.0, "+12"),
        (6.0, "+6"),
        (0.0, "0"),
        (-6.0, "\u{2212}6"),
        (-12.0, "\u{2212}12"),
        (-18.0, "\u{2212}18"),
    ];
    const SMALL_HZ: [(f32, &str); 3] = [(100.0, "100"), (1_000.0, "1k"), (10_000.0, "10k")];
    const SMALL_DB: [(f32, &str); 3] = [(12.0, "+12"), (0.0, "0"), (-12.0, "\u{2212}12")];
    if big {
        (&BIG_HZ, &BIG_DB)
    } else {
        (&SMALL_HZ, &SMALL_DB)
    }
}

fn paint_grid(window: &mut Window, bounds: Bounds<Pixels>, color: Rgba, big: bool) {
    let faint = Rgba { a: 0.5, ..color };
    let (across, up) = lines(big);
    for (hz, _) in across {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left() + bounds.size.width * x_of(*hz), bounds.top()),
                size(px(1.0), bounds.size.height),
            ),
            faint,
        ));
    }
    for (db, _) in up {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left(), bounds.top() + bounds.size.height * y_of(*db)),
                size(bounds.size.width, px(1.0)),
            ),
            if *db == 0.0 { color } else { faint },
        ));
    }
}

/// The size of the graph's texts.
fn label_size(big: bool) -> f32 {
    if big { 10.0 } else { 8.0 }
}

/// A grid label's text and its box (left, top, width, height) in pixels from the graph's
/// corner: the frequencies at the foot, right of their lines; the gains at the left edge,
/// over theirs.
fn grid_labels(width: f32, height: f32, big: bool) -> Vec<(&'static str, [f32; 4])> {
    let tall = label_size(big) + 1.0;
    let wide = |text: &str| 0.6 * label_size(big) * text.chars().count() as f32 + 2.0;
    let (across, up) = lines(big);
    let mut labels = Vec::new();
    for (hz, text) in across {
        // The last one ends at the graph's edge.
        let left = (width * x_of(*hz) + 2.0).min(width - wide(text) - 2.0);
        labels.push((*text, [left, height - tall - 1.0, wide(text), tall]));
    }
    for (db, text) in up {
        let top = height * y_of(*db) - tall - 2.0;
        // The top line's has no room over it in a low graph.
        if top >= 0.0 {
            // The low cut's dot rests at the left end of the 0 dB line.
            let left = if *db == 0.0 { 3.0 * DOT + 6.0 } else { 2.0 };
            labels.push((*text, [left, top, wide(text), tall]));
        }
    }
    labels
}

/// Whether a label's box is clear of every point in `avoid` (pixels, each with the room it
/// needs around it).
fn clear_of(rect: [f32; 4], avoid: &[(f32, f32, f32)]) -> bool {
    let [left, top, width, height] = rect;
    avoid.iter().all(|&(x, y, room)| {
        x < left - room || x > left + width + room || y < top - room || y > top + height + room
    })
}

/// What labels keep away from: the dots and the curve, in pixels.
fn avoided(bounds: Bounds<Pixels>, eq: &EqSettings, ys: &[f32]) -> Vec<(f32, f32, f32)> {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let mut avoid: Vec<(f32, f32, f32)> = ALL
        .into_iter()
        .filter(|band| !spare(*band, eq))
        .map(|band| {
            let (x, y) = place(band, eq);
            (x * width, y * height, DOT + 1.0)
        })
        .collect();
    // The curve, a point every few pixels: a flat one along the 0 dB line under its label
    // leaves it, one crossing a label hides it.
    let last = ys.len().saturating_sub(1).max(1) as f32;
    for (column, y) in ys.iter().enumerate().step_by(3) {
        avoid.push((column as f32 / last * width, y * height, 1.0));
    }
    avoid
}

/// The grid's labels, small and muted, each left out where a dot or the curve would be
/// over it.
fn paint_labels(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    avoid: &[(f32, f32, f32)],
    ink: Rgba,
    big: bool,
) {
    let font = gpui::font(theme::mono_font());
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    for (text, rect) in grid_labels(width, height, big) {
        if clear_of(rect, avoid) {
            widgets::paint_text(
                window,
                cx,
                text,
                &font,
                px(label_size(big)),
                ink,
                point(
                    bounds.left() + px(rect[0]),
                    bounds.top() + px(rect[1] - 1.0),
                ),
                widgets::Align::Left,
            );
        }
    }
}

/// The EQ's response: a line with a faint fill to 0 dB. Returns its height at each
/// column (fractions of the graph's box).
fn paint_curve(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    eq: &EqSettings,
    rate: f32,
    ink: Rgba,
) -> Vec<f32> {
    let filters = justice_dsp::eq::filters(&justice_engine::effects::eq_settings(eq), rate);
    let ys = curve::sample(window, bounds, |x| {
        let hz = hz_at(x);
        y_of(filters.iter().map(|filter| filter.gain_db(rate, hz)).sum())
    });
    curve::fill_to(window, bounds, &ys, y_of(0.0), Rgba { a: 0.18, ..ink });
    curve::line(window, bounds, &ys, 2.5, ink);
    ys
}

pub(crate) struct Dot {
    pub color: Rgba,
    pub on: bool,
    pub picked: bool,
}

/// A band's dot at `x`, `y` (fractions of the graph), whole at the graph's edges: filled in
/// its colour, faintly while the band is off, with a light ring around it when picked.
pub(crate) fn paint_dot(
    window: &mut Window,
    t: &Theme,
    bounds: Bounds<Pixels>,
    (x, y): (f32, f32),
    dot: &Dot,
) {
    let room = DOT + 3.0;
    let inside = |at: f32, length: Pixels| {
        let length = f32::from(length);
        (at * length).clamp(room.min(length / 2.0), (length - room).max(length / 2.0))
    };
    let center = point(
        bounds.left() + px(inside(x, bounds.size.width)),
        bounds.top() + px(inside(y, bounds.size.height)),
    );
    let mut circle = |radius: f32, inner: Rgba, width: f32, edge: Rgba| {
        window.paint_quad(quad(
            Bounds::new(
                point(center.x - px(radius), center.y - px(radius)),
                size(px(2.0 * radius), px(2.0 * radius)),
            ),
            px(radius),
            inner,
            px(width),
            edge,
            gpui::BorderStyle::default(),
        ));
    };
    if dot.picked {
        circle(DOT + 3.0, t.canvas, 1.5, t.text);
    }
    if dot.on {
        circle(DOT, dot.color, 0.0, dot.color);
    } else {
        let faint = |share| widgets::mix_over(t.canvas, dot.color, share);
        circle(DOT, faint(0.2), 1.0, faint(0.5));
    }
}

/// Over a dot under the pointer: its band's name and values.
fn paint_tip(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    bounds: Bounds<Pixels>,
    band: EqBand,
    eq: &EqSettings,
) {
    const TALL: f32 = 18.0;
    let (hz, db) = of(band, eq);
    let mut text = format!("{}  {}", name(band), freq_text(band)(f64::from(hz)));
    if gain(band).is_some() {
        text.push_str("  ");
        text.push_str(&format::decibels(db));
    }
    if !works(band, eq) {
        text.push_str("  ");
        text.push_str(tr("off"));
    }
    let wide = 6.1 * text.chars().count() as f32 + 12.0;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (x, y) = place(band, eq);
    let left = (x * width - wide / 2.0).clamp(2.0, (width - wide - 2.0).max(2.0));
    let over = y * height - DOT - TALL - 6.0;
    // Under the dot where there is no room over it.
    let top = if over >= 2.0 {
        over
    } else {
        y * height + DOT + 6.0
    };
    let corner = point(bounds.left() + px(left), bounds.top() + px(top));
    window.paint_quad(quad(
        Bounds::new(corner, size(px(wide), px(TALL))),
        px(4.0),
        t.elevated,
        px(1.0),
        t.border,
        gpui::BorderStyle::default(),
    ));
    widgets::paint_text(
        window,
        cx,
        &text,
        &gpui::font(theme::mono_font()),
        crate::theme::FONT_SMALL,
        t.text,
        point(corner.x + px(6.0), corner.y + px(2.0)),
        widgets::Align::Left,
    );
}

impl Workspace {
    pub(crate) fn eq_slot(&self, place: BoundsCell) -> EqSlot {
        EqSlot {
            band: self.eq_band,
            hover: self.eq_hover,
            place,
        }
    }

    fn eq_band_at(
        &self,
        track: TrackId,
        effect: EffectId,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
    ) -> Option<EqBand> {
        let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let at = fractions(bounds, position)?;
        band_under(eq_of(&self.project, track, effect)?, at, size)
    }

    fn hover_eq(&mut self, over: Option<(EffectId, EqBand)>, cx: &mut Context<'_, Self>) {
        if self.eq_hover != over {
            self.eq_hover = over;
            cx.notify();
        }
    }

    /// Whether the device chain shows the selected track's first EQ.
    pub(crate) fn eq_in_dock(&self) -> bool {
        self.panels.is_visible(crate::panels::PanelId::Devices)
            && self
                .selected_track
                .and_then(|index| self.project.tracks.get(index))
                .is_some_and(|track| {
                    first_eq(track).is_some_and(|(effect, _)| {
                        !self.folded_devices.contains(&(track.id, Some(effect.id)))
                    })
                })
    }

    /// Shows an EQ large, in the device chain.
    pub(crate) fn open_eq(&mut self, track: TrackId, id: EffectId, cx: &mut Context<'_, Self>) {
        if self.folded_devices.contains(&(track, Some(id))) {
            self.toggle_folded((track, Some(id)), cx);
        }
        self.panels.show(crate::panels::PanelId::Devices);
        self.show_new_device(id, cx);
    }

    fn edit_eq(
        &mut self,
        track: TrackId,
        id: EffectId,
        label: &'static str,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut EqSettings),
    ) {
        self.edit_chain(track, label, cx, |effects| {
            if let Some(EffectKind::Eq(eq)) = effects
                .iter_mut()
                .find(|effect| effect.id == id)
                .map(|effect| &mut effect.kind)
            {
                change(eq);
            }
        });
    }

    /// Switches a band on or off.
    fn switch_eq_band(
        &mut self,
        track: TrackId,
        effect: EffectId,
        band: EqBand,
        cx: &mut Context<'_, Self>,
    ) {
        self.edit_eq(track, effect, msg("Switch EQ Band"), cx, |eq| {
            let on = works(band, eq);
            switch(eq, band, !on);
        });
    }

    /// A press on the graph takes the dot under it; a double-click switches that band on or
    /// off, or puts a new one on empty space.
    fn press_eq(
        &mut self,
        track: TrackId,
        effect: EffectId,
        bounds: Bounds<Pixels>,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let project = self.project.clone();
        let (Some(at), Some(eq)) = (
            fractions(bounds, event.position),
            eq_of(&project, track, effect),
        ) else {
            return;
        };
        let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let twice = event.click_count >= 2;
        let Some(band) = band_under(eq, at, size) else {
            if twice {
                let mut after = eq.clone();
                if let Some(band) = add(&mut after, hz_at(at.0), db_at(at.1)) {
                    self.eq_band = band;
                    self.edit_eq(track, effect, msg("Add EQ Band"), cx, |eq| *eq = after);
                } else {
                    self.notify_user(tr("All of this EQ's bands are in use."), cx);
                }
            }
            return;
        };
        self.eq_band = band;
        self.eq_hover = Some((effect, band));
        cx.notify();
        if twice {
            self.drag = None;
            self.switch_eq_band(track, effect, band, cx);
            return;
        }
        let q = width(band)
            .filter(|_| event.modifiers.alt)
            .and_then(|width| Param::Effect(track, effect, width).get(&self.project).ok());
        self.drag = Some(Drag::EqBand(BandDrag {
            track,
            effect,
            band,
            size,
            at: place(band, eq),
            q: q.map(|q| q as f32),
            pointer: event.position,
            committed: false,
        }));
    }

    /// Follows a band's drag, as one undo step: frequency across and gain up and down, or
    /// with Alt its width.
    pub(crate) fn drag_eq_band(
        &mut self,
        mut drag: BandDrag,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let speed = if event.modifiers.shift { FINE } else { 1.0 };
        let moved = event.position - drag.pointer;
        drag.pointer = event.position;
        let (x, y) = (f32::from(moved.x) / speed, f32::from(moved.y) / speed);
        let values: Vec<(EffectParam, f32)> = if let Some(q) = &mut drag.q {
            *q *= (-y / WIDTH_TRAVEL).exp2();
            let q = *q;
            width(drag.band)
                .map(|width| (width, q))
                .into_iter()
                .collect()
        } else {
            drag.at.0 += x / drag.size.0.max(1.0);
            drag.at.1 += y / drag.size.1.max(1.0);
            std::iter::once((freq(drag.band), hz_at(drag.at.0)))
                .chain(gain(drag.band).map(|gain| (gain, db_at(drag.at.1))))
                .collect()
        };
        let values: Vec<(Param, f64)> = values
            .into_iter()
            .map(|(param, value)| {
                (
                    Param::Effect(drag.track, drag.effect, param),
                    f64::from(value),
                )
            })
            .collect();
        let coalesce = if drag.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        drag.committed |= self.set_params(&values, msg("Set EQ Band"), coalesce, cx);
        self.drag = Some(Drag::EqBand(drag));
    }
}

/// A point of the window as fractions of the graph.
pub(crate) fn fractions(bounds: Bounds<Pixels>, position: Point<Pixels>) -> Option<(f32, f32)> {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    (width > 0.0 && height > 0.0).then(|| {
        (
            f32::from(position.x - bounds.left()) / width,
            f32::from(position.y - bounds.top()) / height,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f32, f32) = (222.0, SMALL_HEIGHT);

    #[test]
    fn grid_labels_stay_clear_of_dots_and_the_curve() {
        for (big, width, height) in [(false, 240.0, 112.0), (true, 548.0, 240.0)] {
            for (text, [left, top, wide, tall]) in grid_labels(width, height, big) {
                assert!(left >= 0.0 && top >= 0.0, "{text}");
                assert!(left + wide <= width && top + tall <= height, "{text}");
            }
        }
        let labels = grid_labels(240.0, 112.0, false);
        let texts: Vec<&str> = labels.iter().map(|(text, _)| *text).collect();
        assert_eq!(texts, ["100", "1k", "10k", "+12", "0", "\u{2212}12"]);
        let zero = labels[4].1;
        // Nothing near: shown. The curve starting at 0 dB, on the label: hidden.
        assert!(clear_of(zero, &[(200.0, 10.0, 7.5)]));
        assert!(!clear_of(zero, &[(zero[0] + 2.0, zero[1] + 4.0, 1.0)]));
        // A flat curve on the 0 dB line under the label leaves it.
        assert!(clear_of(zero, &[(zero[0] + 2.0, 112.0 * y_of(0.0), 1.0)]));
    }

    #[test]
    fn the_curve_maps_there_and_back() {
        assert!(x_of(LOW_HZ).abs() < 1e-6 && (x_of(HIGH_HZ) - 1.0).abs() < 1e-6);
        for hz in [30.0, 440.0, 18_000.0] {
            assert!((hz_at(x_of(hz)) / hz - 1.0).abs() < 1e-4);
        }
        for db in [-18.0, 0.0, 7.5] {
            assert!((db_at(y_of(db)) - db).abs() < 1e-4);
        }
        assert!(y_of(6.0) < y_of(0.0), "louder is higher");
    }

    #[test]
    fn a_press_takes_the_dot_under_it_and_nothing_far_from_all() {
        let mut eq = EqSettings::default();
        for band in ALL {
            assert_eq!(band_under(&eq, place(band, &eq), SIZE), Some(band));
        }
        assert_eq!(band_under(&eq, (0.5, 0.05), SIZE), None);
        // Two bands at one frequency: the height tells them apart.
        eq.low_hz = 1_000.0;
        eq.low_gain_db = -12.0;
        eq.mid_gain_db = 12.0;
        let x = x_of(1_000.0);
        assert_eq!(band_under(&eq, (x, y_of(11.0)), SIZE), Some(EqBand::Mid));
        assert_eq!(band_under(&eq, (x, y_of(-11.0)), SIZE), Some(EqBand::Low));
    }

    #[test]
    fn a_new_band_takes_a_spare_bell_until_none_is_left() {
        let mut eq = fresh();
        assert!(spare(EqBand::Bell1, &eq) && !spare(EqBand::Mid, &eq));
        // A spare bell has no dot to press.
        let at = place(EqBand::Bell1, &eq);
        assert_ne!(band_under(&eq, at, SIZE), Some(EqBand::Bell1));
        assert_eq!(add(&mut eq, 300.0, 6.0), Some(EqBand::Bell1));
        assert!((eq.bells[0].hz - 300.0).abs() < 1.0 && (eq.bells[0].gain_db - 6.0).abs() < 0.1);
        assert_eq!(add(&mut eq, 600.0, -40.0), Some(EqBand::Bell2));
        assert!(
            (eq.bells[1].gain_db + 18.0).abs() < 0.01,
            "within its range"
        );
        assert_eq!(add(&mut eq, 900.0, 3.0), Some(EqBand::Bell3));
        let before = eq.clone();
        assert_eq!(add(&mut eq, 900.0, 3.0), None);
        assert_eq!(eq, before);
    }

    #[test]
    fn switching_a_band_off_and_on_keeps_it_and_a_cut_starts_audible() {
        let mut eq = fresh();
        eq.mid_gain_db = 5.0;
        switch(&mut eq, EqBand::Mid, false);
        assert!(!works(EqBand::Mid, &eq) && !spare(EqBand::Mid, &eq));
        switch(&mut eq, EqBand::Mid, true);
        assert!(works(EqBand::Mid, &eq) && (eq.mid_gain_db - 5.0).abs() < f32::EPSILON);
        assert!(!works(EqBand::LowCut, &eq));
        switch(&mut eq, EqBand::LowCut, true);
        assert!(works(EqBand::LowCut, &eq));
        eq.low_cut_hz = 150.0;
        switch(&mut eq, EqBand::LowCut, false);
        switch(&mut eq, EqBand::LowCut, true);
        assert!((eq.low_cut_hz - 150.0).abs() < f32::EPSILON);
    }
}
