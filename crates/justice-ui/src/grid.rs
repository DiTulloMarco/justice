//! The editing grid of a view (arrangement or piano roll): which lines are drawn and where
//! the pointer snaps.
//!
//! *Adaptive* follows the zoom, as before: the finest musical step whose lines stay a
//! readable distance apart. A *fixed* division keeps the same step at any zoom; when its lines
//! would crowd together they are drawn at a multiple of it, but snapping still uses it.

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
const FINE_MIN_PX: f32 = 5.0;
/// Closest a fixed grid's lines may be drawn before they are thinned to a multiple.
const FIXED_MIN_PX: f32 = 6.0;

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

/// How near a bar line the pointer lands on it, where the grid's lines are close together.
const BAR_PULL_PX: f64 = 9.0;

/// `tick` on the grid as it is drawn: a fixed step too dense to draw snaps to the lines that
/// show. Where those are close together, a bar line pulls from [`BAR_PULL_PX`] away: a time
/// range meant for the bar must not leave a sliver of a 1/16 beside it.
#[must_use]
pub fn snap_to_lines(
    tick: f64,
    mode: GridMode,
    view: &Timeline,
    ticks_per_beat: u64,
    ticks_per_bar: u64,
    min_px: f32,
) -> f64 {
    let step = lines(mode, view, ticks_per_beat, ticks_per_bar, min_px).step as f64;
    let bar = ticks_per_bar.max(1) as f64;
    let nearest_bar = (tick / bar).round() * bar;
    let px_per_tick = f64::from(view.px_per_tick);
    let crowded = step * px_per_tick < f64::from(min_px);
    // Never so far that the beats between two bars cannot be picked.
    let pull = (BAR_PULL_PX / px_per_tick).min(bar / 5.0);
    if step < bar && crowded && (tick - nearest_bar).abs() < pull {
        return nearest_bar;
    }
    (tick / step).round() * step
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
            snap_to_lines(tick, grid, &view(px_per_quarter), BEAT, BAR, 12.0)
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
}
