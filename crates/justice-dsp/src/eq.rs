//! The three-band equaliser: a low shelf, a mid peak and a high shelf, in stereo.
//!
//! Its settings glide (`docs/audio-quality.md` item 1b): band frequencies (on a log scale),
//! gains and the mid band's width follow their targets over about 5 ms, and the filters are
//! recomputed every [`STRIDE`] frames while anything moves, so sweeps and automation do not
//! zipper.

use crate::biquad::{Biquad, Coefficients};
use crate::smooth::Smoothed;

/// How often moving settings recompute the filters, in frames.
const STRIDE: usize = 16;

/// The settings the bands glide to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqSettings {
    pub low_hz: f32,
    pub low_gain_db: f32,
    pub mid_hz: f32,
    pub mid_q: f32,
    pub mid_gain_db: f32,
    pub high_hz: f32,
    pub high_gain_db: f32,
}

/// The filters `s` settles to, low to high: for drawing the response
/// ([`Coefficients::gain_db`]; the bands' gains in dB add up).
#[must_use]
pub fn bands(s: &EqSettings, sample_rate: f32) -> [Coefficients; 3] {
    [
        Coefficients::low_shelf(sample_rate, s.low_hz, s.low_gain_db),
        Coefficients::peak(sample_rate, s.mid_hz, s.mid_q, s.mid_gain_db),
        Coefficients::high_shelf(sample_rate, s.high_hz, s.high_gain_db),
    ]
}

/// A running equaliser.
#[derive(Clone, Debug)]
pub struct Eq {
    sample_rate: f32,
    /// log2 of each band's frequency.
    hz: [Smoothed; 3],
    gain_db: [Smoothed; 3],
    q: Smoothed,
    bands: [Coefficients; 3],
    state: [[Biquad; 3]; 2],
    /// Settings are moving: the filters follow them.
    moving: bool,
    countdown: usize,
}

impl Eq {
    /// An equaliser at `sample_rate` that passes the signal until set.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            hz: [Smoothed::new(sample_rate); 3],
            gain_db: [Smoothed::new(sample_rate); 3],
            q: Smoothed::new(sample_rate),
            bands: [Coefficients::IDENTITY; 3],
            state: Default::default(),
            moving: false,
            countdown: 0,
        }
    }

    /// Glides to new settings (the first ones apply at once).
    pub fn set(&mut self, s: &EqSettings) {
        let first = self.bands == [Coefficients::IDENTITY; 3] && !self.moving;
        self.hz[0].set(s.low_hz.max(1.0).log2());
        self.hz[1].set(s.mid_hz.max(1.0).log2());
        self.hz[2].set(s.high_hz.max(1.0).log2());
        self.gain_db[0].set(s.low_gain_db);
        self.gain_db[1].set(s.mid_gain_db);
        self.gain_db[2].set(s.high_gain_db);
        self.q.set(s.mid_q);
        self.moving = true;
        if first {
            self.update();
        }
    }

    fn update(&mut self) {
        let rate = self.sample_rate;
        let hz = |i: usize| self.hz[i].value().exp2();
        self.bands = [
            Coefficients::low_shelf(rate, hz(0), self.gain_db[0].value()),
            Coefficients::peak(rate, hz(1), self.q.value(), self.gain_db[1].value()),
            Coefficients::high_shelf(rate, hz(2), self.gain_db[2].value()),
        ];
    }

    fn settled(&self) -> bool {
        self.hz
            .iter()
            .chain(&self.gain_db)
            .chain(std::iter::once(&self.q))
            .all(|value| value.value() == value.target())
    }

    /// Filters one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        if self.moving {
            for value in self.hz.iter_mut().chain(&mut self.gain_db) {
                value.tick();
            }
            self.q.tick();
            if self.countdown == 0 {
                self.update();
                self.countdown = STRIDE;
                if self.settled() {
                    self.moving = false;
                }
            }
            self.countdown -= 1;
        }
        let (mut l, mut r) = (left, right);
        for (band, coefficients) in self.bands.iter().enumerate() {
            l = self.state[0][band].process(coefficients, l);
            r = self.state[1][band].process(coefficients, r);
        }
        (l, r)
    }

    /// Clears the filters' memory.
    pub fn reset(&mut self) {
        for biquad in self.state.iter_mut().flatten() {
            biquad.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn flat() -> EqSettings {
        EqSettings {
            low_hz: 120.0,
            low_gain_db: 0.0,
            mid_hz: 1_000.0,
            mid_q: 0.8,
            mid_gain_db: 0.0,
            high_hz: 8_000.0,
            high_gain_db: 0.0,
        }
    }

    /// The largest step between neighbouring output samples.
    fn largest_step(eq: &mut Eq, change: impl Fn(&mut Eq), hz: f32) -> f32 {
        let mut last = 0.0;
        let mut largest: f32 = 0.0;
        for n in 0..9_600 {
            if n == 4_800 {
                change(eq);
            }
            let x = (TAU * hz * n as f32 / 48_000.0).sin() * 0.5;
            let (y, _) = eq.process(x, x);
            if n > 100 {
                largest = largest.max((y - last).abs());
            }
            last = y;
        }
        largest
    }

    #[test]
    fn a_band_gain_jump_glides_instead_of_stepping() {
        // A 200 Hz tone; the mid band at 200 Hz jumps +18 dB. The tone's own steps are about
        // 0.013; a jump in the filter would add a step near the level change (~1.9).
        let mut eq = Eq::new(48_000.0);
        let mut at = flat();
        at.mid_hz = 200.0;
        eq.set(&at);
        let mut boosted = at;
        boosted.mid_gain_db = 18.0;
        let step = largest_step(&mut eq, |eq| eq.set(&boosted), 200.0);
        assert!(step < 0.2, "largest step {step}");
        // And it gets there: the tone is 18 dB louder after the glide.
        let mut peak: f32 = 0.0;
        for n in 0..4_800 {
            let x = (TAU * 200.0 * n as f32 / 48_000.0).sin() * 0.5;
            peak = peak.max(eq.process(x, x).0.abs());
        }
        let db = 20.0 * (peak / 0.5).log10();
        assert!((db - 18.0).abs() < 0.5, "{db} dB");
    }

    #[test]
    fn the_drawn_response_is_what_is_heard() {
        let mut s = flat();
        (s.low_gain_db, s.mid_gain_db, s.high_gain_db) = (9.0, -12.0, 6.0);
        let drawn = bands(&s, 48_000.0);
        for hz in [50.0, 120.0, 700.0, 1_000.0, 3_000.0, 8_000.0, 15_000.0] {
            let mut eq = Eq::new(48_000.0);
            eq.set(&s);
            let (mut before, mut after) = (0.0_f64, 0.0_f64);
            for n in 0..96_000 {
                let x = (TAU * ((hz * n as f32 / 48_000.0) % 1.0)).sin() * 0.5;
                let (y, _) = eq.process(x, x);
                if n >= 48_000 {
                    before += f64::from(x * x);
                    after += f64::from(y * y);
                }
            }
            let heard = (10.0 * (after / before).log10()) as f32;
            let db: f32 = drawn.iter().map(|band| band.gain_db(48_000.0, hz)).sum();
            assert!(
                (heard - db).abs() < 0.1,
                "{hz} Hz: {heard} heard, {db} drawn"
            );
        }
    }

    #[test]
    fn a_frequency_sweep_settles_and_flat_passes_through() {
        let mut eq = Eq::new(48_000.0);
        eq.set(&flat());
        let (y, _) = eq.process(0.25, 0.25);
        assert!((y - 0.25).abs() < 1e-6, "flat passes: {y}");
        let mut swept = flat();
        swept.mid_gain_db = 9.0;
        swept.mid_hz = 4_000.0;
        eq.set(&swept);
        for _ in 0..48_000 {
            eq.process(0.0, 0.0);
        }
        assert!(!eq.moving, "the glide ends");
    }
}
