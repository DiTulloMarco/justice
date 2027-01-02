//! The live spectrum behind the Channel panel's EQ curve: the selected track's sound after
//! its effects, one level per pixel column. The engine keeps the track's latest samples
//! ([`justice_engine::TrackTap`]) only while the curve is in sight.

use crate::{app::Workspace, arrangement::BoundsCell, curve, eq::hz_at, theme::Theme};
use gpui::{ContentMask, Rgba, canvas, prelude::*};
use justice_dsp::spectrum::{BINS, FLOOR_DB, SIZE, Spectrum};
use std::time::{Duration, Instant};

/// The levels drawn, dB from the curve's foot to its top.
const RANGE_DB: f32 = 84.0;
/// Highs are lifted by this much an octave from 1 kHz, as analysers do: most music falls
/// about as fast, and reads level.
const TILT_DB: f32 = 3.0;
/// How fast a column falls, dB a second.
const FALL_DB: f32 = 48.0;
/// Without new samples for this long the track is silent.
const STALE: Duration = Duration::from_millis(120);

pub(crate) struct Analyser {
    spectrum: Spectrum,
    samples: Vec<f32>,
    bins: Box<[f32; BINS]>,
    /// Each column's level, 0 to 1 of the curve's height.
    columns: Vec<f32>,
    track: Option<usize>,
    /// Samples written when the track was picked, and at the last look, and when that was.
    since: u64,
    written: u64,
    changed: Instant,
    looked: Instant,
}

impl Default for Analyser {
    fn default() -> Self {
        Self {
            spectrum: Spectrum::new(),
            samples: vec![0.0; SIZE],
            bins: Box::new([FLOOR_DB; BINS]),
            columns: Vec::new(),
            track: None,
            since: 0,
            written: 0,
            changed: Instant::now(),
            looked: Instant::now(),
        }
    }
}

impl Analyser {
    /// Looks at `track` through `tap`, drawn `width` columns wide. Returns whether
    /// anything shows.
    fn update(
        &mut self,
        tap: &justice_engine::TrackTap,
        track: Option<usize>,
        width: usize,
        rate: f32,
        now: Instant,
    ) -> bool {
        let written = tap.written();
        // Each time: a restarted engine begins with a new tap, that counts from 0.
        tap.listen(track);
        if track != self.track || width != self.columns.len() || written < self.written {
            self.track = track;
            self.since = written;
            self.written = written;
            self.columns.clear();
            self.columns.resize(width, 0.0);
        }
        if track.is_none() {
            return false;
        }
        let passed = now.duration_since(self.looked).as_secs_f32().min(0.1);
        self.looked = now;
        let fall = FALL_DB / RANGE_DB * passed;
        for column in &mut self.columns {
            *column = (*column - fall).max(0.0);
        }
        if written != self.written {
            self.written = written;
            self.changed = now;
        }
        // Until the track has filled the buffer, it holds the last one's sound.
        let filled = written.saturating_sub(self.since) >= SIZE as u64;
        if filled && now.duration_since(self.changed) < STALE {
            tap.read(&mut self.samples);
            self.spectrum.measure(&self.samples, &mut self.bins);
            let levels: Vec<f32> = (0..width)
                .map(|x| level(&self.bins, rate, x as f32 / width as f32, width))
                .collect();
            for (x, column) in self.columns.iter_mut().enumerate() {
                *column = column.max(smooth(&levels, x));
            }
        }
        self.columns.iter().any(|column| *column > 0.0)
    }
}

/// Column `x` evened out with its neighbours, the nearer the more: a sixth of an octave
/// or so, as wide as an ear tells apart.
fn smooth(levels: &[f32], x: usize) -> f32 {
    const REACH: usize = 3;
    let from = x.saturating_sub(REACH);
    let near = &levels[from..(x + REACH + 1).min(levels.len())];
    let (mut sum, mut weights) = (0.0, 0.0);
    for (level, at) in near.iter().zip(from..) {
        let weight = (REACH + 1 - at.abs_diff(x)) as f32;
        sum += weight * level;
        weights += weight;
    }
    if weights > 0.0 { sum / weights } else { 0.0 }
}

/// The height (0 to 1) of the column that starts at `x`, a fraction of `width` columns.
fn level(bins: &[f32; BINS], rate: f32, x: f32, width: usize) -> f32 {
    let bin_of = |hz: f32| hz * SIZE as f32 / rate;
    let (from, to) = (bin_of(hz_at(x)), bin_of(hz_at(x + 1.0 / width as f32)));
    let last = BINS - 1;
    let db = if to - from < 1.0 {
        // Columns finer than bins: a line between them.
        let at = (0.5 * (from + to)).min(last as f32);
        let (low, part) = (at as usize, at.fract());
        bins[low] + (bins[(low + 1).min(last)] - bins[low]) * part
    } else if from.ceil() as usize > last {
        FLOOR_DB
    } else {
        bins[from.ceil() as usize..=(to as usize).min(last)]
            .iter()
            .copied()
            .fold(FLOOR_DB, f32::max)
    };
    let tilted = db + TILT_DB * (hz_at(x) / 1_000.0).log2();
    ((tilted + RANGE_DB) / RANGE_DB).clamp(0.0, 1.0)
}

impl Workspace {
    /// Follows the selected track's sound while the EQ curve is in sight. Returns whether
    /// anything shows, and so moves.
    pub(crate) fn update_spectrum(&mut self) -> bool {
        let large = self.eq_in_dock();
        let track = self.selected_track.filter(|index| {
            (large || self.channel_visible())
                && self
                    .project
                    .tracks
                    .get(*index)
                    .is_some_and(|track| crate::eq::first_eq(&track.effects).is_some())
        });
        // One analysis for both graphs, as fine as the larger one needs.
        let place = if large {
            &self.eq_large
        } else {
            &self.eq_curve
        };
        let width = place
            .0
            .get()
            .map_or(0.0, |bounds| f32::from(bounds.size.width));
        let Some(audio) = self.transport.audio() else {
            return false;
        };
        self.analyser.update(
            audio.engine.telemetry().tap(),
            track.filter(|_| width >= 1.0),
            width as usize,
            audio.engine.sample_rate().as_f64() as f32,
            Instant::now(),
        )
    }

    /// The spectrum, painted over the cached panel whose graph is at `place`.
    pub(crate) fn spectrum_overlay(
        &self,
        t: &Theme,
        place: &BoundsCell,
    ) -> impl IntoElement + use<> {
        let columns = self.analyser.columns.clone();
        paint(columns, place.clone(), Rgba { a: 0.09, ..t.text })
    }
}

fn paint(columns: Vec<f32>, place: BoundsCell, ink: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |panel, (), window, _| {
            let Some(bounds) = place.0.get() else {
                return;
            };
            if columns.iter().all(|level| *level <= 0.0) {
                return;
            }
            // The panel scrolls under its title.
            window.with_content_mask(Some(ContentMask { bounds: panel }), |window| {
                let last = columns.len().saturating_sub(1);
                let ys = curve::sample(window, bounds, |x| {
                    let at = x * last as f32;
                    let (low, part) = (at as usize, at.fract());
                    let from = columns.get(low).copied().unwrap_or(0.0);
                    let to = columns.get(low + 1).copied().unwrap_or(from);
                    1.0 - (from + (to - from) * part)
                });
                curve::area(window, bounds, &ys, ink);
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::x_of;

    #[test]
    fn a_tone_stands_where_the_curve_has_its_frequency() {
        const WIDTH: usize = 222;
        for hz in [100.0_f32, 1_000.0, 9_000.0] {
            let samples: Vec<f32> = (0..SIZE)
                .map(|n| (std::f32::consts::TAU * hz * n as f32 / 48_000.0).sin() * 0.5)
                .collect();
            let mut bins = [0.0; BINS];
            Spectrum::new().measure(&samples, &mut bins);
            let levels: Vec<f32> = (0..WIDTH)
                .map(|x| level(&bins, 48_000.0, x as f32 / WIDTH as f32, WIDTH))
                .collect();
            let top = levels.iter().copied().fold(0.0, f32::max);
            // A low tone's bin spans several columns: the middle of the peak.
            let peak: Vec<usize> = (0..WIDTH).filter(|x| levels[*x] > top - 0.01).collect();
            let middle = (peak[0] + peak[peak.len() - 1]) as f32 / 2.0;
            assert!(
                (middle - x_of(hz) * WIDTH as f32).abs() < 5.0,
                "{hz} Hz at column {middle}"
            );
        }
    }
}
