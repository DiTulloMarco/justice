//! The synth card's graphs: its two envelopes and its filter's response, shaped by their
//! dots, with the values under each to drag, type, automate or map.
//!
//! A press takes the nearest dot and a drag moves it from where it is, Shift finely; one
//! drag is one undo step. A double-click gives the dot's values back their defaults.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    controls, curve, eq, format,
    region::WorkspaceHandle,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    Bounds, Context, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    Rgba, Stateful, canvas, div, fill, point, prelude::*, px, size,
};
use justice_core::{
    Coalesce, EnvelopeSettings, FilterKind, FilterSettings, Param, Project, SynthParam, TrackId,
};
use justice_i18n::{msg, tr};

/// The graphs' widths, and their least height: they grow with the dock.
const ENVELOPE_WIDTH: f32 = 216.0;
const FILTER_WIDTH: f32 = 230.0;
const LEAST_HEIGHT: f32 = 64.0;
/// The part of an envelope's width each of its times spans at its longest; the held level
/// between decay and release has the rest.
const TIME_SHARE: f32 = 0.3;
/// Where an envelope's full level and silence are, as fractions of the height.
const TOP: f32 = 0.1;
const FOOT: f32 = 0.94;
/// How steeply a decay or release falls.
const FALL: f32 = 5.0;
/// The gains at the top and foot of the filter's graph.
const TOP_DB: f32 = 24.0;
const FOOT_DB: f32 = -36.0;
/// Shift divides the speed of a drag by this, as for knobs.
const FINE: f32 = 10.0;

/// One of the synth's envelopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Envelope {
    Amp,
    Filter,
}

impl Envelope {
    /// Its attack, decay, sustain and release.
    const fn params(self) -> [SynthParam; 4] {
        match self {
            Self::Amp => [
                SynthParam::AmpAttack,
                SynthParam::AmpDecay,
                SynthParam::AmpSustain,
                SynthParam::AmpRelease,
            ],
            Self::Filter => [
                SynthParam::FilterAttack,
                SynthParam::FilterDecay,
                SynthParam::FilterSustain,
                SynthParam::FilterRelease,
            ],
        }
    }
}

/// A dot of a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    /// The envelope's peak: how long the attack takes.
    Attack(Envelope),
    /// Where the decay ends: its time across, the sustain level up and down.
    Decay(Envelope),
    /// Where the sound has gone: how long the release takes.
    Release(Envelope),
    /// The filter's cutoff across, its resonance up and down.
    Filter,
}

impl Handle {
    /// The parameter it moves across, and the one up and down.
    const fn params(self) -> (SynthParam, Option<SynthParam>) {
        match self {
            Self::Attack(envelope) => (envelope.params()[0], None),
            Self::Decay(envelope) => (envelope.params()[1], Some(envelope.params()[2])),
            Self::Release(envelope) => (envelope.params()[3], None),
            Self::Filter => (SynthParam::Cutoff, Some(SynthParam::Resonance)),
        }
    }

    /// How much of the graph, across and up, the two span from end to end.
    fn spans(self) -> (f32, f32) {
        match self {
            Self::Filter => (1.0, 40.0 / (TOP_DB - FOOT_DB)),
            _ => (TIME_SHARE, FOOT - TOP),
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Attack(Envelope::Amp)
            | Self::Decay(Envelope::Amp)
            | Self::Release(Envelope::Amp) => msg("Set Amp Envelope"),
            Self::Attack(Envelope::Filter)
            | Self::Decay(Envelope::Filter)
            | Self::Release(Envelope::Filter) => msg("Set Filter Envelope"),
            Self::Filter => msg("Set Filter"),
        }
    }
}

/// A dot being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphDrag {
    track: TrackId,
    handle: Handle,
    /// The graph's size when the drag began.
    size: (f32, f32),
    /// Where the drag has brought the two parameters, in control travel; may be past their
    /// ranges, so they come back only when the pointer does.
    at: (f64, f64),
    pointer: Point<Pixels>,
    /// Whether an edit has been committed during this drag.
    committed: bool,
}

fn travel(track: TrackId, param: SynthParam, value: f32) -> f32 {
    Param::Synth(track, param)
        .spec()
        .to_normalized(f64::from(value)) as f32
}

/// An envelope's corners: where each part ends, as fractions of the width, and the
/// sustain level.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Corners {
    attack: f32,
    decay: f32,
    hold: f32,
    release: f32,
    sustain: f32,
}

impl Corners {
    fn of(track: TrackId, envelope: Envelope, settings: &EnvelopeSettings) -> Self {
        let [a, d, _, r] = envelope.params();
        let long = |param, ms| TIME_SHARE * travel(track, param, ms);
        let attack = long(a, settings.attack_ms);
        let decay = attack + long(d, settings.decay_ms);
        let hold = decay + 1.0 - 3.0 * TIME_SHARE;
        Self {
            attack,
            decay,
            hold,
            release: hold + long(r, settings.release_ms),
            sustain: settings.sustain.clamp(0.0, 1.0),
        }
    }

    /// The level at `x`, a fraction of the width.
    fn level(&self, x: f32) -> f32 {
        let fall = |from: f32, to: f32, start: f32, end: f32| {
            let left = (-FALL * (x - start) / (end - start).max(f32::EPSILON)).exp();
            let last = (-FALL).exp();
            to + (from - to) * (left - last) / (1.0 - last)
        };
        if x < self.attack {
            x / self.attack
        } else if x < self.decay {
            fall(1.0, self.sustain, self.attack, self.decay)
        } else if x < self.hold {
            self.sustain
        } else if x < self.release {
            fall(self.sustain, 0.0, self.hold, self.release)
        } else {
            0.0
        }
    }

    /// Its dots, as fractions of the graph.
    fn dots(&self, envelope: Envelope) -> [(Handle, (f32, f32)); 3] {
        [
            (Handle::Attack(envelope), (self.attack, level_y(1.0))),
            (Handle::Decay(envelope), (self.decay, level_y(self.sustain))),
            (Handle::Release(envelope), (self.release, level_y(0.0))),
        ]
    }
}

fn level_y(level: f32) -> f32 {
    FOOT - (FOOT - TOP) * level
}

fn gain_y(db: f32) -> f32 {
    (TOP_DB - db) / (TOP_DB - FOOT_DB)
}

/// The filter's gain in decibels at `ratio` times its cutoff.
fn response_db(filter: &FilterSettings, ratio: f32) -> f32 {
    let through = match filter.kind {
        FilterKind::LowPass => 1.0,
        FilterKind::BandPass => ratio,
        FilterKind::HighPass => ratio * ratio,
    };
    let left = (1.0 - ratio * ratio).hypot(ratio / filter.resonance.max(0.01));
    20.0 * (through / left.max(1e-6)).max(1e-6).log10()
}

/// The filter's dot, on its curve: at the cutoff the gain is the resonance.
fn filter_dot(filter: &FilterSettings) -> (f32, f32) {
    (
        eq::x_of(filter.cutoff_hz),
        gain_y(response_db(filter, 1.0)).clamp(0.0, 1.0),
    )
}

/// The dot nearest to a press, both as fractions of a graph of this size.
fn nearest(dots: &[(Handle, (f32, f32))], at: (f32, f32), size: (f32, f32)) -> Option<Handle> {
    let far = |dot: (f32, f32)| ((dot.0 - at.0) * size.0).hypot((dot.1 - at.1) * size.1);
    dots.iter()
        .min_by(|a, b| far(a.1).total_cmp(&far(b.1)))
        .map(|(handle, _)| *handle)
}

/// A graph's box: the curve `height_at` filled to `base`, and `dots`, of which a press takes
/// the nearest. `lines` marks 100 Hz, 1 kHz and 10 kHz.
#[allow(clippy::too_many_arguments)]
fn graph(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: &'static str,
    track: TrackId,
    dots: Vec<(Handle, (f32, f32))>,
    height_at: impl Fn(f32) -> f32 + 'static,
    base: f32,
    lines: bool,
) -> Stateful<Div> {
    let cell = BoundsCell::default();
    let painted = cell.0.clone();
    let theme = t.clone();
    let shown = dots.clone();
    let ink = widgets::mix_over(t.accent, t.text, 0.2);
    div()
        .id(id)
        .relative()
        .flex_1()
        .min_h(px(LEAST_HEIGHT))
        .w_full()
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .bg(t.canvas)
        .border_1()
        .border_color(t.border)
        .cursor_pointer()
        .child(
            canvas(
                move |bounds, _, _| painted.set(Some(bounds)),
                move |bounds, (), window, _| {
                    if lines {
                        for hz in [100.0, 1_000.0, 10_000.0] {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(
                                        bounds.left() + bounds.size.width * eq::x_of(hz),
                                        bounds.top(),
                                    ),
                                    size(px(1.0), bounds.size.height),
                                ),
                                Rgba {
                                    a: 0.5,
                                    ..theme.border
                                },
                            ));
                        }
                    }
                    let ys = curve::sample(window, bounds, &height_at);
                    curve::fill_to(window, bounds, &ys, base, Rgba { a: 0.18, ..ink });
                    curve::line(window, bounds, &ys, 2.0, ink);
                    for (_, at) in &shown {
                        let look = eq::Dot {
                            color: theme.accent,
                            on: true,
                            picked: false,
                        };
                        eq::paint_dot(window, &theme, bounds, *at, &look);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if let Some(bounds) = cell.0.get() {
                    this.press_synth_graph(track, &dots, bounds, event, cx);
                }
            }),
        )
}

/// A value under a graph: its name (red with automation, accent with a MIDI control) and
/// the value, to drag or type.
fn field(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    label: &'static str,
    text: fn(f64) -> String,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .text_color(controls::marker(t, project, param).unwrap_or(t.text_muted))
                .child(label),
        )
        .child(controls::value_text(ws, project, param, text).text_color(t.text))
}

/// A section of the card holding a graph over its values.
fn section(
    t: &Theme,
    label: &'static str,
    beside: Option<gpui::AnyElement>,
    width: f32,
    graph: Stateful<Div>,
    row: Vec<Div>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(4.0))
        .w(px(width))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(px(16.0))
                .child(
                    div()
                        .text_size(theme::FONT_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child(label),
                )
                .children(beside),
        )
        .child(graph)
        .child(
            div()
                .flex()
                .flex_none()
                .justify_between()
                .text_size(theme::FONT_SMALL)
                .children(row),
        )
}

fn millis(value: f64) -> String {
    format::millis(value as f32)
}

fn percent(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

/// The filter's types, in the order of its parameter's values, with what each lets through.
const FILTERS: [(&str, &str); 3] = [
    (msg("LP"), msg("Low-pass: lets the lows through")),
    (
        msg("BP"),
        msg("Band-pass: lets a band around the cutoff through"),
    ),
    (msg("HP"), msg("High-pass: lets the highs through")),
];

/// An envelope: its shape with a dot at each corner, and its four values.
pub(crate) fn envelope(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    which: Envelope,
    settings: &EnvelopeSettings,
) -> Div {
    let corners = Corners::of(track, which, settings);
    let (id, label) = match which {
        Envelope::Amp => ("amp-envelope", tr("AMP ENV")),
        Envelope::Filter => ("filter-envelope", tr("FILTER ENV")),
    };
    let shape = graph(
        t,
        ws,
        id,
        track,
        corners.dots(which).to_vec(),
        move |x| level_y(corners.level(x)),
        FOOT,
        false,
    )
    .help(tr(
        "Envelope: the dots are the attack, the decay and sustain, and the release [Drag] move \
         a dot [Shift] fine [Double-click] reset it",
    ));
    let [a, d, s, r] = which.params();
    let value = |param, label, text| field(t, ws, project, Param::Synth(track, param), label, text);
    section(
        t,
        label,
        None,
        ENVELOPE_WIDTH,
        shape,
        vec![
            value(a, "A", millis),
            value(d, "D", millis),
            value(s, "S", percent),
            value(r, "R", millis),
        ],
    )
}

/// The filter: its response with a dot at the cutoff, and its values.
pub(crate) fn filter(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    settings: &FilterSettings,
) -> Div {
    let shown = *settings;
    let shape = graph(
        t,
        ws,
        "filter-response",
        track,
        vec![(Handle::Filter, filter_dot(settings))],
        move |x| gain_y(response_db(&shown, eq::hz_at(x) / shown.cutoff_hz.max(1.0))),
        1.0,
        true,
    )
    .help(tr(
        "Filter: across is the cutoff, up the resonance [Drag] move the dot [Shift] fine \
         [Double-click] reset",
    ));
    let value = |param, label, text| field(t, ws, project, Param::Synth(track, param), label, text);
    section(
        t,
        tr("FILTER"),
        Some(crate::controls::chip_picker(
            t,
            ws,
            project,
            Param::Synth(track, SynthParam::FilterKind),
            &FILTERS,
        )),
        FILTER_WIDTH,
        shape,
        vec![
            value(SynthParam::Cutoff, tr("Cutoff"), |v| {
                format::hertz(v as f32)
            }),
            value(SynthParam::Resonance, tr("Res"), |v| format!("{v:.2}")),
            value(SynthParam::EnvAmount, tr("Env"), |v| {
                format!("{:+.0}%", v * 100.0)
            }),
        ],
    )
}

impl Workspace {
    /// A press on a graph takes its nearest dot; a double-click resets it.
    fn press_synth_graph(
        &mut self,
        track: TrackId,
        dots: &[(Handle, (f32, f32))],
        bounds: Bounds<Pixels>,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let Some(handle) =
            eq::fractions(bounds, event.position).and_then(|at| nearest(dots, at, size))
        else {
            return;
        };
        let (across, up) = handle.params();
        if event.click_count >= 2 {
            self.drag = None;
            let values: Vec<(Param, f64)> = std::iter::once(across)
                .chain(up)
                .map(|param| Param::Synth(track, param))
                .map(|param| (param, param.spec().default))
                .collect();
            self.set_params(&values, handle.label(), Coalesce::No, cx);
            return;
        }
        let at = |param| {
            let param = Param::Synth(track, param);
            param
                .get(&self.project)
                .map_or(0.0, |value| param.spec().to_normalized(value))
        };
        self.drag = Some(Drag::SynthGraph(GraphDrag {
            track,
            handle,
            size,
            at: (at(across), up.map_or(0.0, at)),
            pointer: event.position,
            committed: false,
        }));
    }

    /// Follows a dot's drag, as one undo step.
    pub(crate) fn drag_synth_graph(
        &mut self,
        mut drag: GraphDrag,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let speed = if event.modifiers.shift { FINE } else { 1.0 };
        let moved = event.position - drag.pointer;
        drag.pointer = event.position;
        let spans = drag.handle.spans();
        drag.at.0 += f64::from(f32::from(moved.x) / speed / (drag.size.0 * spans.0).max(1.0));
        drag.at.1 -= f64::from(f32::from(moved.y) / speed / (drag.size.1 * spans.1).max(1.0));
        let (across, up) = drag.handle.params();
        let values: Vec<(Param, f64)> = std::iter::once((across, drag.at.0))
            .chain(up.map(|param| (param, drag.at.1)))
            .map(|(param, at)| {
                let param = Param::Synth(drag.track, param);
                (param, param.spec().from_normalized(at))
            })
            .collect();
        let coalesce = if drag.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        drag.committed |= self.set_params(&values, drag.handle.label(), coalesce, cx);
        self.drag = Some(Drag::SynthGraph(drag));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: TrackId = TrackId::new(1);

    fn shape(attack_ms: f32, decay_ms: f32, sustain: f32, release_ms: f32) -> Corners {
        let settings = EnvelopeSettings {
            attack_ms,
            decay_ms,
            sustain,
            release_ms,
        };
        Corners::of(TRACK, Envelope::Amp, &settings)
    }

    #[test]
    fn an_envelope_rises_falls_holds_and_goes_inside_its_graph() {
        let env = shape(100.0, 300.0, 0.5, 500.0);
        assert!(env.level(env.attack) > 0.99);
        assert!((env.level(env.decay) - 0.5).abs() < 1e-3);
        assert!((env.level(env.hold) - 0.5).abs() < 1e-3);
        assert!(env.level(env.release) < 1e-3);
        // At its longest it ends at the right edge; at its shortest it has no slopes.
        let long = shape(1e9, 1e9, 1.0, 1e9);
        assert!((long.release - 1.0).abs() < 1e-3);
        let short = shape(0.0, 0.0, 0.7, 0.0);
        assert!((short.level(0.0) - 0.7).abs() < 1e-3);
        assert!((0..=100).all(|x| (0.0..=1.0).contains(&short.level(x as f32 / 100.0))));
    }

    #[test]
    fn the_filters_dot_is_on_its_curve() {
        for kind in [
            FilterKind::LowPass,
            FilterKind::BandPass,
            FilterKind::HighPass,
        ] {
            for resonance in [0.1, 0.707, 10.0] {
                let filter = FilterSettings {
                    kind,
                    resonance,
                    ..FilterSettings::default()
                };
                let db = response_db(&filter, 1.0);
                assert!((db - 20.0 * resonance.log10()).abs() < 1e-3);
                assert!((0.0..=1.0).contains(&gain_y(db)));
            }
        }
        let low = FilterSettings {
            kind: FilterKind::LowPass,
            ..FilterSettings::default()
        };
        assert!(response_db(&low, 0.01).abs() < 0.1);
        assert!(response_db(&low, 100.0) < -70.0);
    }

    #[test]
    fn a_press_takes_the_nearest_dot() {
        let env = shape(100.0, 300.0, 0.5, 500.0);
        let dots = env.dots(Envelope::Amp);
        for (handle, at) in dots {
            assert_eq!(nearest(&dots, at, (216.0, 90.0)), Some(handle));
        }
        assert_eq!(
            nearest(&dots, (1.0, 1.0), (216.0, 90.0)),
            Some(Handle::Release(Envelope::Amp))
        );
    }
}
