//! The editing grid of a view (arrangement or piano roll): which lines are drawn and where
//! the pointer snaps.
//!
//! *Adaptive* follows the zoom, as before: the finest musical step whose lines stay a
//! readable distance apart. A *fixed* division keeps the same step at any zoom; when its lines
//! would crowd together they are drawn at a multiple of it, but snapping still uses it.
//!
//! Under signature changes each signature's stretch of the song ([`Span`]) has its own beat
//! and bar: its lines count from its first bar line, and steps of several bars from bar 1.

use crate::timeline::Timeline;
use justice_core::TICKS_PER_QUARTER;
use justice_i18n::tr;

/// What sets the grid step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridMode {
    /// Follows the zoom.
    #[default]
    Adaptive,
    /// A fixed note value, in ticks (a bar is the project's bar).
    Fixed(Division),
}

/// The fixed divisions offered in the grid menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Division {
    Bar,
    Half,
    Quarter,
    Eighth,
    Sixteenth,
    ThirtySecond,
    QuarterTriplet,
    EighthTriplet,
    SixteenthTriplet,
    DottedQuarter,
    DottedEighth,
    DottedSixteenth,
}

impl Division {
    pub const ALL: [Self; 12] = [
        Self::Bar,
        Self::Half,
        Self::Quarter,
        Self::Eighth,
        Self::Sixteenth,
        Self::ThirtySecond,
        Self::QuarterTriplet,
        Self::EighthTriplet,
        Self::SixteenthTriplet,
        Self::DottedQuarter,
        Self::DottedEighth,
        Self::DottedSixteenth,
    ];

    #[must_use]
    pub fn ticks(self, ticks_per_bar: u64) -> u64 {
        let whole = TICKS_PER_QUARTER * 4;
        match self {
            Self::Bar => ticks_per_bar.max(1),
            Self::Half => whole / 2,
            Self::Quarter => whole / 4,
            Self::Eighth => whole / 8,
            Self::Sixteenth => whole / 16,
            Self::ThirtySecond => whole / 32,
            // Three in the time of two; and half as long again.
            Self::QuarterTriplet => whole / 6,
            Self::EighthTriplet => whole / 12,
            Self::SixteenthTriplet => whole / 24,
            Self::DottedQuarter => whole * 3 / 8,
            Self::DottedEighth => whole * 3 / 16,
            Self::DottedSixteenth => whole * 3 / 32,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Bar => tr("1 bar"),
            Self::Half => "1/2",
            Self::Quarter => "1/4",
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
            Self::QuarterTriplet => tr("1/4 triplet"),
            Self::EighthTriplet => tr("1/8 triplet"),
            Self::SixteenthTriplet => tr("1/16 triplet"),
            Self::DottedQuarter => tr("1/4 dotted"),
            Self::DottedEighth => tr("1/8 dotted"),
            Self::DottedSixteenth => tr("1/16 dotted"),
        }
    }

    /// Whether the menu draws a line above it: the triplets and the dotted ones apart.
    #[must_use]
    pub fn starts_group(self) -> bool {
        matches!(self, Self::QuarterTriplet | Self::DottedQuarter)
    }
}

/// The lines to draw: the grid step, and an optional finer, fainter layer between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub step: u64,
    pub fine: Option<u64>,
}

/// Closest the fine layer's lines may be, in pixels, before it is left out.
const FINE_MIN_PX: f32 = 8.0;
/// Closest a fixed grid's lines may be drawn before they are thinned to a multiple.
const FIXED_MIN_PX: f32 = 8.0;

/// Musical steps from finest to coarsest, for the adaptive grid and the fine layer.
fn ladder(ticks_per_beat: u64, ticks_per_bar: u64) -> [u64; 10] {
    let beat = ticks_per_beat.max(1);
    let bar = ticks_per_bar.max(1);
    [
        beat / 8,
        beat / 4,
        beat / 2,
        beat,
        bar,
        bar * 2,
        bar * 4,
        bar * 8,
        bar * 16,
        bar * 32,
    ]
}

/// The step snapping uses.
#[must_use]
pub fn snap_step(
    mode: GridMode,
    view: &Timeline,
    ticks_per_beat: u64,
    ticks_per_bar: u64,
    min_px: f32,
) -> u64 {
    match mode {
        GridMode::Adaptive => view.grid_step(ticks_per_beat, ticks_per_bar, min_px),
        GridMode::Fixed(division) => division.ticks(ticks_per_bar),
    }
    .max(1)
}

/// The lines a view draws.
#[must_use]
pub fn lines(
    mode: GridMode,
    view: &Timeline,
    ticks_per_beat: u64,
    ticks_per_bar: u64,
    min_px: f32,
) -> Lines {
    let mut step = snap_step(mode, view, ticks_per_beat, ticks_per_bar, min_px);
    if matches!(mode, GridMode::Fixed(_)) {
        // Too dense to draw: double until the lines breathe (bars stay on bar lines).
        while (step as f32) * view.px_per_tick < FIXED_MIN_PX && step < ticks_per_bar * 64 {
            step *= 2;
        }
    }
    let fine = ladder(ticks_per_beat, ticks_per_bar)
        .into_iter()
        .filter(|fine| *fine > 0 && *fine < step && step.is_multiple_of(*fine))
        .max()
        .filter(|fine| *fine as f32 * view.px_per_tick >= FINE_MIN_PX);
    Lines { step, fine }
}

/// One signature's stretch of the song, as the grid measures it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// Its first bar line.
    pub start: u64,
    /// Where the next signature starts; `None` for the last.
    pub end: Option<u64>,
    /// Its first bar, counted from 0 at the song's start.
    pub first_bar: u64,
    pub beat: u64,
    pub bar: u64,
}

impl Span {
    /// Where lines a `step` apart fall in it: from its start, or, for steps of whole bars,
    /// on the bars counted from the song's first (bar 1, 5, 9 for four bars).
    fn anchor(&self, step: u64) -> f64 {
        let bar = self.bar.max(1);
        if step > bar && step.is_multiple_of(bar) {
            let every = step / bar;
            self.start as f64 - ((self.first_bar % every) * bar) as f64
        } else {
            self.start as f64
        }
    }
}

/// The spans from `from` to `to` (ticks), the first the one `from` is in.
#[must_use]
pub fn spans(map: &justice_core::TempoMap, from: f64, to: f64) -> Vec<Span> {
    let all = map.meter_spans(from.max(0.0) as u64, to.max(0.0) as u64);
    let next = map.meter_spans(to.max(0.0) as u64, u64::MAX);
    all.iter()
        .enumerate()
        .map(|(index, &(start, first_bar, signature))| Span {
            start,
            end: all
                .get(index + 1)
                .map(|span| span.0)
                .or_else(|| next.iter().map(|span| span.0).find(|tick| *tick > start)),
            first_bar,
            beat: map.beat_length_at(start).max(1),
            bar: signature.ticks_per_bar().max(1),
        })
        .collect()
}

/// What a grid line marks, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Bar,
    Beat,
    Step,
    Fine,
}

/// The grid's lines from `from` to `to`, each with what it marks: in each signature's span
/// its own [`lines`]. A signature change is a bar line at any zoom.
#[must_use]
pub fn marks(
    mode: GridMode,
    view: &Timeline,
    map: &justice_core::TempoMap,
    min_px: f32,
    (from, to): (f64, f64),
) -> Vec<(u64, Mark)> {
    let mut marks = Vec::new();
    for (index, span) in spans(map, from, to).into_iter().enumerate() {
        let lines = lines(mode, view, span.beat, span.bar, min_px);
        let drawn = lines.fine.unwrap_or(lines.step);
        let (anchor, step_anchor) = (span.anchor(drawn), span.anchor(lines.step));
        let end = span.end.map_or(to, |end| (end as f64).min(to));
        if index > 0 {
            marks.push((span.start, Mark::Bar));
        }
        let mut n = ((from.max(span.start as f64) - anchor) / drawn as f64).floor();
        loop {
            let tick = anchor + n * drawn as f64;
            if tick > end || (span.end.is_some() && tick >= end) {
                break;
            }
            n += 1.0;
            if tick < span.start as f64 || (index > 0 && tick as u64 == span.start) {
                continue;
            }
            let into = tick as u64 - span.start;
            let mark = if into.is_multiple_of(span.bar) {
                Mark::Bar
            } else if into.is_multiple_of(span.beat) {
                Mark::Beat
            } else if ((tick - step_anchor) as u64).is_multiple_of(lines.step) {
                Mark::Step
            } else {
                Mark::Fine
            };
            marks.push((tick as u64, mark));
        }
    }
    marks
}

/// Closest the grid step's and the finer layer's lines are drawn in the arrangement: closer
/// ones are left out of the drawing. Snapping does not change: it still uses the step.
pub const CALM_PX: f32 = 14.0;

/// `marks` as the arrangement draws them: the finer layer, then the grid step, left out
/// while lines would be closer than [`CALM_PX`]; bars and beats always stay.
#[must_use]
pub fn calm(mut marks: Vec<(u64, Mark)>, view: &Timeline) -> Vec<(u64, Mark)> {
    for weakest in [Mark::Fine, Mark::Step] {
        let gap = marks
            .windows(2)
            .map(|pair| pair[1].0.saturating_sub(pair[0].0))
            .filter(|gap| *gap > 0)
            .min();
        let crowded = gap.is_some_and(|gap| (gap as f32) * view.px_per_tick < CALM_PX);
        if crowded && marks.iter().any(|(_, mark)| *mark == weakest) {
            marks.retain(|(_, mark)| *mark != weakest);
        }
    }
    marks
}

/// The 4-bar phrases from `from` to `to` that are shaded, every other one from bar 5: each
/// as (its first tick, the tick after it).
#[must_use]
pub fn shaded_phrases(map: &justice_core::TempoMap, (from, to): (f64, f64)) -> Vec<(u64, u64)> {
    let mut phrase = map.bar_beat(from.max(0.0) as u64).bar / 4;
    let mut shaded = Vec::new();
    loop {
        let start = map.bar_start(phrase * 4);
        if start as f64 > to {
            break;
        }
        if phrase % 2 == 1 {
            shaded.push((start, map.bar_start(phrase * 4 + 4)));
        }
        phrase += 1;
    }
    shaded
}

/// `tick` on the grid's step (without the bar line's pull), in the bars where it is.
#[must_use]
pub fn snap(
    tick: f64,
    mode: GridMode,
    view: &Timeline,
    map: &justice_core::TempoMap,
    min_px: f32,
) -> f64 {
    snap_by(tick, map, |span| {
        snap_step(mode, view, span.beat, span.bar, min_px)
    })
}

/// The grid line at or before `tick`, in the bars where it is.
#[must_use]
pub fn floor(
    tick: f64,
    mode: GridMode,
    view: &Timeline,
    map: &justice_core::TempoMap,
    min_px: f32,
) -> f64 {
    let Some(span) = spans(map, tick, tick).first().copied() else {
        return tick;
    };
    let step = snap_step(mode, view, span.beat, span.bar, min_px);
    let anchor = span.anchor(step);
    (anchor + ((tick - anchor) / step as f64).floor() * step as f64).max(span.start as f64)
}

/// `tick` on lines `step` apart in the bars where it is, `step` chosen for its span.
#[must_use]
pub fn snap_by(tick: f64, map: &justice_core::TempoMap, step: impl Fn(&Span) -> u64) -> f64 {
    let Some(span) = spans(map, tick, tick).first().copied() else {
        return tick;
    };
    on_step(tick, &span, step(&span))
}

/// `tick` on the nearest of lines `step` apart in `span`, or on the next span's start.
fn on_step(tick: f64, span: &Span, step: u64) -> f64 {
    let anchor = span.anchor(step);
    let step = step.max(1) as f64;
    let mut snapped = anchor + ((tick - anchor) / step).round() * step;
    for edge in std::iter::once(span.start).chain(span.end) {
        let edge = edge as f64;
        if (edge - tick).abs() < (snapped - tick).abs()
            || (edge == span.start as f64 && snapped < edge)
        {
            snapped = edge;
        }
    }
    snapped
}

/// How near a bar line the pointer lands on it, where the grid's lines are close together.
const BAR_PULL_PX: f64 = 9.0;

/// `tick` on the grid as it is drawn: a fixed step too dense to draw snaps to the lines that
/// show. A bar line pulls from [`BAR_PULL_PX`] away, further than half a step where the lines
/// are close together: a time range meant for the bar must not leave a sliver beside it.
#[must_use]
pub fn snap_to_lines(
    tick: f64,
    mode: GridMode,
    view: &Timeline,
    map: &justice_core::TempoMap,
    min_px: f32,
) -> f64 {
    let Some(span) = spans(map, tick, tick).first().copied() else {
        return tick;
    };
    let step = lines(mode, view, span.beat, span.bar, min_px).step;
    let bar = span.bar as f64;
    let nearest_bar = on_step(tick, &span, span.bar);
    let px_per_tick = f64::from(view.px_per_tick);
    // Never so far that the beats between two bars cannot be picked.
    let pull = (BAR_PULL_PX / px_per_tick).min(bar / 5.0);
    if (step as f64) < bar && (tick - nearest_bar).abs() < pull {
        return nearest_bar;
    }
    on_step(tick, &span, step)
}

/// The grid's name in a view's header: the division, or the step adaptive mode is showing.
#[must_use]
pub fn label(
    mode: GridMode,
    view: &Timeline,
    ticks_per_beat: u64,
    ticks_per_bar: u64,
    min_px: f32,
) -> String {
    let step = snap_step(mode, view, ticks_per_beat, ticks_per_bar, min_px);
    crate::format::grid_step(step, ticks_per_bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEAT: u64 = TICKS_PER_QUARTER;
    const BAR: u64 = 4 * TICKS_PER_QUARTER;

    #[test]
    fn triplets_and_dotted_steps_are_named_and_divide_the_beat() {
        assert_eq!(Division::EighthTriplet.ticks(BAR) * 3, BEAT);
        assert_eq!(Division::DottedEighth.ticks(BAR) * 4, BEAT * 3);
        let name = |division: Division| crate::format::grid_step(division.ticks(BAR), BAR);
        assert_eq!(name(Division::SixteenthTriplet), "1/16T");
        assert_eq!(name(Division::DottedQuarter), "1/4D");
        assert_eq!(name(Division::Sixteenth), "1/16");
    }

    fn four_four() -> justice_core::TempoMap {
        justice_core::TempoMap::from_changes(&[], &[])
    }

    /// Two bars of 4/4, then 3/4 from bar 2 (tick 7680).
    fn to_three_four() -> justice_core::TempoMap {
        let signature = |n| justice_core::TimeSignature::new(n, 4).expect("signature");
        justice_core::TempoMap::from_changes(&[], &[(0, signature(4)), (2, signature(3))])
    }

    #[test]
    fn one_signature_marks_lines_as_before() {
        // The lines and their marks as the views counted them from the step.
        let v = view(96.0);
        let lines = lines(GridMode::Adaptive, &v, BEAT, BAR, 12.0);
        let step = lines.fine.unwrap_or(lines.step);
        let marks = marks(GridMode::Adaptive, &v, &four_four(), 12.0, (100.0, 8_000.0));
        let mut tick = (100 / step) * step;
        let mut expected = Vec::new();
        while tick as f64 <= 8_000.0 {
            let mark = if tick.is_multiple_of(BAR) {
                Mark::Bar
            } else if tick.is_multiple_of(BEAT) {
                Mark::Beat
            } else if tick.is_multiple_of(lines.step) {
                Mark::Step
            } else {
                Mark::Fine
            };
            expected.push((tick, mark));
            tick += step;
        }
        assert_eq!(marks, expected);
    }

    #[test]
    fn bars_after_a_signature_change_have_its_length() {
        let bars: Vec<u64> = marks(
            GridMode::Fixed(Division::Bar),
            &view(40.0),
            &to_three_four(),
            12.0,
            (0.0, 14_000.0),
        )
        .into_iter()
        .filter(|(_, mark)| *mark == Mark::Bar)
        .map(|(tick, _)| tick)
        .collect();
        assert_eq!(bars, [0, 3_840, 7_680, 10_560, 13_440]);
        // Snapping counts its beats from the change: a beat of 3/4 after bar 3's start.
        let map = to_three_four();
        let quarter = GridMode::Fixed(Division::Quarter);
        assert_eq!(
            snap(10_560.0 + 1_000.0, quarter, &view(200.0), &map, 12.0),
            11_520.0
        );
        // Bar lines pull from the change on: 3/4 bars.
        let grid = GridMode::Fixed(Division::Sixteenth);
        assert_eq!(
            snap_to_lines(10_570.0, grid, &view(10.0), &map, 12.0),
            10_560.0
        );
    }

    #[test]
    fn steps_of_several_bars_count_from_bar_one_across_a_change() {
        // Four-bar lines at bars 1, 5, 9: after 3/4 from bar 3, bar 5 is at 7680 + 2 × 2880.
        let map = to_three_four();
        let span = spans(&map, 8_000.0, 8_000.0)[0];
        assert_eq!(
            on_step(13_300.0, &span, 4 * span.bar),
            7_680.0 + 2.0 * 2_880.0
        );
    }

    fn view(px_per_quarter: f32) -> Timeline {
        Timeline::new(px_per_quarter, TICKS_PER_QUARTER)
    }

    #[test]
    fn a_fixed_grid_snaps_to_its_division_at_any_zoom() {
        for zoom in [4.0, 40.0, 400.0] {
            let step = snap_step(
                GridMode::Fixed(Division::Sixteenth),
                &view(zoom),
                BEAT,
                BAR,
                12.0,
            );
            assert_eq!(step, BEAT / 4);
        }
    }

    #[test]
    fn a_range_snaps_to_the_lines_that_show() {
        let snap = |tick: f64, px_per_quarter: f32| {
            let grid = GridMode::Fixed(Division::Sixteenth);
            snap_to_lines(tick, grid, &view(px_per_quarter), &four_four(), 12.0)
        };
        let (beat, bar) = (BEAT as f64, BAR as f64);
        // The whole song in view, 40 px a bar: 3 or 4 px beside bar 21 is bar 21.
        let px = bar / 40.0;
        assert_eq!(snap(20.0 * bar - 4.0 * px, 10.0), 20.0 * bar);
        assert_eq!(snap(20.0 * bar + 3.0 * px, 10.0), 20.0 * bar);
        // At 111 px a bar a 1/16 is 7 px: beside the bar is the bar, the next 1/16 is not.
        let px = bar / 111.0;
        assert_eq!(snap(6.0 * px, 27.75), 0.0);
        assert_eq!(snap(bar - 8.0 * px, 27.75), bar);
        assert_eq!(snap(14.0 * px, 27.75), beat / 2.0);
        // The middle of the bar can still be picked.
        assert_eq!(snap(20.5 * bar + px, 10.0), 20.5 * bar);
        // Close up, every 1/16 can.
        assert_eq!(
            snap(20.0 * bar + beat * 0.26, 200.0),
            20.0 * bar + beat / 4.0
        );
        assert_eq!(snap(20.0 * bar + beat * 0.1, 200.0), 20.0 * bar);
    }

    #[test]
    fn a_crowded_fixed_grid_is_drawn_at_a_multiple() {
        // 1/32 at 8 px per quarter is 1 px apart: drawn coarser, still a multiple of 1/32.
        let lines = lines(
            GridMode::Fixed(Division::ThirtySecond),
            &view(8.0),
            BEAT,
            BAR,
            12.0,
        );
        assert!(lines.step as f32 * view(8.0).px_per_tick >= FIXED_MIN_PX);
        assert!(lines.step.is_multiple_of(BEAT / 8));
    }

    #[test]
    fn the_fine_layer_divides_the_step_and_stays_readable() {
        let v = view(96.0);
        let lines = lines(GridMode::Adaptive, &v, BEAT, BAR, 12.0);
        let fine = lines.fine.expect("room for a finer layer at this zoom");
        assert!(fine < lines.step && lines.step.is_multiple_of(fine));
        assert!(fine as f32 * v.px_per_tick >= FINE_MIN_PX);
        // Zoomed far out there is no room for it.
        let far = super::lines(GridMode::Fixed(Division::Bar), &view(1.0), BEAT, BAR, 12.0);
        assert_eq!(far.fine, None);
    }

    #[test]
    fn hiding_lines_changes_the_drawing_and_not_the_snapping() {
        // 111 px a bar: a 1/16 is 7 px, so its lines are left out of the drawing...
        let v = view(27.75);
        let grid = GridMode::Fixed(Division::Sixteenth);
        let drawn = calm(marks(grid, &v, &four_four(), 12.0, (0.0, 8_000.0)), &v);
        assert!(
            drawn
                .iter()
                .all(|(_, mark)| matches!(mark, Mark::Bar | Mark::Beat))
        );
        assert!(drawn.contains(&(960, Mark::Beat)) && drawn.contains(&(3_840, Mark::Bar)));
        // ...and the pointer still lands on the 1/16, as before.
        let px = BAR as f64 / 111.0;
        assert_eq!(
            snap_to_lines(14.0 * px, grid, &v, &four_four(), 12.0),
            BEAT as f64 / 2.0
        );
        assert_eq!(snap(250.0, grid, &v, &four_four(), 12.0), 240.0);
        // Close up, nothing is left out.
        let near = view(200.0);
        let all = marks(grid, &near, &four_four(), 12.0, (0.0, 4_000.0));
        assert_eq!(calm(all.clone(), &near), all);
    }

    #[test]
    fn every_other_phrase_of_four_bars_is_shaded() {
        assert_eq!(
            shaded_phrases(&four_four(), (0.0, 50_000.0)),
            [(15_360, 30_720), (46_080, 61_440)]
        );
    }
}
