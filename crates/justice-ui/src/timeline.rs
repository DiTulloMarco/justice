//! Timeline geometry: the mapping between musical ticks and horizontal pixels.
//!
//! Painting and hit-testing both go through [`Timeline`], so what the user clicks is exactly
//! what was drawn. The type is plain data with no GPUI dependency, which keeps it testable.

/// Horizontal zoom and scroll for a tick-based view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeline {
    /// Pixels per tick.
    pub px_per_tick: f32,
    /// Tick at the left edge of the view.
    pub scroll_tick: f64,
}

/// Narrowest zoom: pixels per quarter note.
pub const MIN_PX_PER_QUARTER: f32 = 4.0;
/// Widest zoom: pixels per quarter note.
pub const MAX_PX_PER_QUARTER: f32 = 960.0;

impl Timeline {
    /// A view showing `px_per_quarter` pixels for each quarter note, scrolled to the start.
    #[must_use]
    pub fn new(px_per_quarter: f32, ticks_per_quarter: u64) -> Self {
        Self {
            px_per_tick: px_per_quarter / ticks_per_quarter.max(1) as f32,
            scroll_tick: 0.0,
        }
    }

    /// Horizontal position of a tick, relative to the left edge of the view.
    #[must_use]
    pub fn tick_to_x(&self, tick: f64) -> f32 {
        ((tick - self.scroll_tick) * f64::from(self.px_per_tick)) as f32
    }

    /// Tick under a horizontal position, never negative.
    #[must_use]
    pub fn x_to_tick(&self, x: f32) -> f64 {
        (self.scroll_tick + f64::from(x) / f64::from(self.px_per_tick)).max(0.0)
    }

    /// Scales the zoom by `factor`, keeping the tick under `anchor_x` in place.
    pub fn zoom_at(&mut self, factor: f32, anchor_x: f32, ticks_per_quarter: u64) {
        let anchor_tick = self.scroll_tick + f64::from(anchor_x) / f64::from(self.px_per_tick);
        let tpq = ticks_per_quarter.max(1) as f32;
        self.px_per_tick =
            (self.px_per_tick * factor).clamp(MIN_PX_PER_QUARTER / tpq, MAX_PX_PER_QUARTER / tpq);
        self.scroll_tick =
            (anchor_tick - f64::from(anchor_x) / f64::from(self.px_per_tick)).max(0.0);
    }

    /// Scrolls by a pixel distance; positive moves later in time.
    pub fn scroll_by(&mut self, dx: f32) {
        self.scroll_tick =
            (self.scroll_tick + f64::from(dx) / f64::from(self.px_per_tick)).max(0.0);
    }

    /// Follows a cursor at `tick` in a view `width` pixels wide: it moves on its own up to the
    /// middle and stays there, the song sliding under it. Before the view, the view goes back
    /// to it. Whole pixels at a time, so the clips keep their edges sharp.
    pub fn follow(&mut self, tick: f64, width: f32) {
        let middle = (width / 2.0).floor();
        let x = self.tick_to_x(tick);
        if x < 0.0 || x > middle {
            let scale = f64::from(self.px_per_tick);
            let left = (tick * scale - f64::from(middle)).round().max(0.0);
            self.scroll_tick = left / scale;
        }
    }

    /// Scrolls just enough to show the ticks `from` to `to` in a view `width` pixels wide:
    /// not at all when they show already, their end at the right edge when they are past
    /// it, their start at the left edge when they are before it or wider than the view.
    pub fn reveal(&mut self, from: f64, to: f64, width: f32) {
        let span = f64::from(width) / f64::from(self.px_per_tick);
        let (left, right) = (self.scroll_tick, self.scroll_tick + span);
        if from >= left && to <= right {
            return;
        }
        self.scroll_tick = if to - from > span || from < left {
            from
        } else {
            to - span
        }
        .max(0.0);
    }

    /// The finest musical grid step whose lines are at least `min_px` apart.
    #[must_use]
    pub fn grid_step(&self, ticks_per_beat: u64, ticks_per_bar: u64, min_px: f32) -> u64 {
        let beat = ticks_per_beat.max(1);
        let bar = ticks_per_bar.max(1);
        let candidates = [
            beat / 4,
            beat / 2,
            beat,
            bar,
            bar * 2,
            bar * 4,
            bar * 8,
            bar * 16,
            bar * 32,
        ];
        candidates
            .into_iter()
            .filter(|step| *step > 0)
            .find(|step| *step as f32 * self.px_per_tick >= min_px)
            .unwrap_or(bar * 64)
    }

    /// The tick range visible in a view `width` pixels wide.
    #[must_use]
    pub fn visible_range(&self, width: f32) -> (f64, f64) {
        (self.scroll_tick, self.x_to_tick(width))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TPQ: u64 = 960;

    #[test]
    fn reveal_scrolls_only_as_far_as_needed() {
        // 1 px a tick, 100 px wide, at 0: ticks 0 to 100 show.
        let mut view = Timeline {
            px_per_tick: 1.0,
            scroll_tick: 0.0,
        };
        view.reveal(20.0, 80.0, 100.0);
        assert_eq!(view.scroll_tick, 0.0);
        // Copies right after: their end lands at the right edge.
        view.reveal(100.0, 140.0, 100.0);
        assert_eq!(view.scroll_tick, 40.0);
        // Before the view: their start at the left edge.
        view.reveal(10.0, 30.0, 100.0);
        assert_eq!(view.scroll_tick, 10.0);
        // Wider than the view: the start.
        view.reveal(200.0, 500.0, 100.0);
        assert_eq!(view.scroll_tick, 200.0);
    }

    #[test]
    fn ticks_and_pixels_round_trip() {
        let mut timeline = Timeline::new(48.0, TPQ);
        timeline.scroll_tick = 1_920.0;
        assert!((timeline.tick_to_x(1_920.0)).abs() < 1e-4);
        assert!((timeline.tick_to_x(2_880.0) - 48.0).abs() < 1e-3);
        assert!((timeline.x_to_tick(48.0) - 2_880.0).abs() < 1e-3);
        assert_eq!(timeline.x_to_tick(-1_000_000.0), 0.0);
    }

    #[test]
    fn zoom_keeps_the_anchor_in_place() {
        let mut timeline = Timeline::new(48.0, TPQ);
        timeline.scroll_tick = 3_840.0;
        let before = timeline.x_to_tick(200.0);
        timeline.zoom_at(2.0, 200.0, TPQ);
        assert!((timeline.x_to_tick(200.0) - before).abs() < 1e-3);
        assert!((timeline.px_per_tick * TPQ as f32 - 96.0).abs() < 1e-3);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut timeline = Timeline::new(48.0, TPQ);
        timeline.zoom_at(1_000.0, 0.0, TPQ);
        assert!((timeline.px_per_tick * TPQ as f32 - MAX_PX_PER_QUARTER).abs() < 1e-2);
        timeline.zoom_at(1e-6, 0.0, TPQ);
        assert!((timeline.px_per_tick * TPQ as f32 - MIN_PX_PER_QUARTER).abs() < 1e-3);
    }

    #[test]
    fn scrolling_stops_at_zero() {
        let mut timeline = Timeline::new(48.0, TPQ);
        timeline.scroll_by(-500.0);
        assert_eq!(timeline.scroll_tick, 0.0);
        timeline.scroll_by(48.0);
        assert!((timeline.scroll_tick - 960.0).abs() < 1e-3);
    }

    #[test]
    fn following_keeps_the_cursor_in_the_middle() {
        let mut timeline = Timeline::new(48.0, TPQ);
        let width = 480.0; // ten quarter notes visible
        timeline.follow(960.0 * 4.9, width);
        assert_eq!(timeline.scroll_tick, 0.0, "on its own up to the middle");
        for step in 0..500 {
            let tick = 960.0 * 9.5 + f64::from(step) * 7.3;
            timeline.follow(tick, width);
            assert!((timeline.tick_to_x(tick) - 240.0).abs() <= 0.51);
            let left = timeline.scroll_tick * f64::from(timeline.px_per_tick);
            assert!((left - left.round()).abs() < 1e-6, "whole pixels");
        }
        // Back to the start of a loop that is out of view.
        timeline.follow(960.0, width);
        assert_eq!(timeline.scroll_tick, 0.0);
    }

    #[test]
    fn grid_coarsens_when_zoomed_out() {
        let close = Timeline::new(200.0, TPQ);
        assert_eq!(close.grid_step(960, 3_840, 12.0), 240);
        let far = Timeline::new(16.0, TPQ);
        assert_eq!(far.grid_step(960, 3_840, 12.0), 960);
        let farther = Timeline::new(4.0, TPQ);
        assert_eq!(farther.grid_step(960, 3_840, 40.0), 15_360);
    }
}
