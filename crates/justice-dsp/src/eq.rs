//! The equaliser: a low cut, a low shelf, four bells, a high shelf and a high cut, in stereo.
//!
//! Its settings glide (`docs/audio-quality.md` item 1b): frequencies (on a log scale), gains
//! and widths follow their targets over about 5 ms, and the filters are recomputed every
//! [`STRIDE`] frames while anything moves, so sweeps and automation do not zipper.

use crate::biquad::{Biquad, Coefficients};
use crate::smooth::Smoothed;

/// How often moving settings recompute the filters, in frames.
const STRIDE: usize = 16;

/// At or below this a low cut is off; at or above [`HIGH_CUT_OFF`] a high cut is.
pub const LOW_CUT_OFF: f32 = 20.0;
pub const HIGH_CUT_OFF: f32 = 20_000.0;

/// The filters it is made of: each cut takes two (24 dB per octave).
pub const FILTERS: usize = 10;
/// The two halves' widths that make a cut a fourth-order Butterworth: flat to its edge.
const CUT_Q: [f32; 2] = [0.541_196_1, 1.306_563];

/// A bell of the equaliser.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bell {
    pub hz: f32,
    pub q: f32,
    pub gain_db: f32,
}

/// The settings the bands glide to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqSettings {
    pub low_cut_hz: f32,
    pub low_hz: f32,
    pub low_gain_db: f32,
    pub mid_hz: f32,
    pub mid_q: f32,
    pub mid_gain_db: f32,
    pub bells: [Bell; 3],
    pub high_hz: f32,
    pub high_gain_db: f32,
    pub high_cut_hz: f32,
}

/// The filters `s` settles to: for drawing the response ([`Coefficients::gain_db`]; the
/// filters' gains in dB add up).
#[must_use]
pub fn filters(s: &EqSettings, sample_rate: f32) -> [Coefficients; FILTERS] {
    let peak = |bell: &Bell| Coefficients::peak(sample_rate, bell.hz, bell.q, bell.gain_db);
    // A little past the edge, so a glide that lands on it is off.
    let low_cut = |q| {
        if s.low_cut_hz <= LOW_CUT_OFF * 1.001 {
            Coefficients::IDENTITY
        } else {
            Coefficients::cut(sample_rate, s.low_cut_hz, q, true)
        }
    };
    let high_cut = |q| {
        if s.high_cut_hz >= HIGH_CUT_OFF * 0.999 {
            Coefficients::IDENTITY
        } else {
            Coefficients::cut(sample_rate, s.high_cut_hz, q, false)
        }
    };
    [
        low_cut(CUT_Q[0]),
        low_cut(CUT_Q[1]),
        Coefficients::low_shelf(sample_rate, s.low_hz, s.low_gain_db),
        Coefficients::peak(sample_rate, s.mid_hz, s.mid_q, s.mid_gain_db),
        Coefficients::high_shelf(sample_rate, s.high_hz, s.high_gain_db),
        peak(&s.bells[0]),
        peak(&s.bells[1]),
        peak(&s.bells[2]),
        high_cut(CUT_Q[0]),
        high_cut(CUT_Q[1]),
    ]
}

/// How many numbers [`EqSettings`] has.
const VALUES: usize = 18;

impl EqSettings {
    /// The settings as they glide: frequencies as log2, so a sweep moves evenly.
    fn values(&self) -> [f32; VALUES] {
        let log = |hz: f32| hz.max(1.0).log2();
        let [a, b, c] = &self.bells;
        [
            log(self.low_cut_hz),
            log(self.low_hz),
            self.low_gain_db,
            log(self.mid_hz),
            self.mid_q,
            self.mid_gain_db,
            log(self.high_hz),
            self.high_gain_db,
            log(self.high_cut_hz),
            log(a.hz),
            a.q,
            a.gain_db,
            log(b.hz),
            b.q,
            b.gain_db,
            log(c.hz),
            c.q,
            c.gain_db,
        ]
    }

    fn from_values(v: &[f32; VALUES]) -> Self {
        let bell = |at: usize| Bell {
            hz: v[at].exp2(),
            q: v[at + 1],
            gain_db: v[at + 2],
        };
        Self {
            low_cut_hz: v[0].exp2(),
            low_hz: v[1].exp2(),
            low_gain_db: v[2],
            mid_hz: v[3].exp2(),
            mid_q: v[4],
            mid_gain_db: v[5],
            high_hz: v[6].exp2(),
            high_gain_db: v[7],
            high_cut_hz: v[8].exp2(),
            bells: [bell(9), bell(12), bell(15)],
        }
    }
}

/// A running equaliser.
#[derive(Clone, Debug)]
pub struct Eq {
    sample_rate: f32,
    /// [`EqSettings::values`], gliding.
    values: [Smoothed; VALUES],
    filters: [Coefficients; FILTERS],
    /// Filters that do something: the rest are passed over.
    active: [bool; FILTERS],
    state: [[Biquad; FILTERS]; 2],
    set: bool,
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
            values: [Smoothed::new(sample_rate); VALUES],
            filters: [Coefficients::IDENTITY; FILTERS],
            active: [false; FILTERS],
            state: Default::default(),
            set: false,
            moving: false,
            countdown: 0,
        }
    }

    /// Glides to new settings (the first ones apply at once).
    pub fn set(&mut self, s: &EqSettings) {
        for (value, target) in self.values.iter_mut().zip(s.values()) {
            value.set(target);
        }
        self.moving = true;
        if !self.set {
            self.set = true;
            self.update();
        }
    }

    fn update(&mut self) {
        let now = EqSettings::from_values(&self.values.each_ref().map(Smoothed::value));
        self.filters = filters(&now, self.sample_rate);
        for index in 0..FILTERS {
            let active = self.filters[index] != Coefficients::IDENTITY;
            if self.active[index] && !active {
                for side in &mut self.state {
                    side[index].reset();
                }
            }
            self.active[index] = active;
        }
    }

    fn settled(&self) -> bool {
        self.values
            .iter()
            .all(|value| value.value() == value.target())
    }

    /// Filters one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        if self.moving {
            for value in &mut self.values {
                value.tick();
            }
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
        for (index, filter) in self.filters.iter().enumerate() {
            if self.active[index] {
                l = self.state[0][index].process(filter, l);
                r = self.state[1][index].process(filter, r);
            }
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
            low_cut_hz: LOW_CUT_OFF,
            high_cut_hz: HIGH_CUT_OFF,
            bells: [250.0, 500.0, 2_500.0].map(|hz| Bell {
                hz,
                q: 1.0,
                gain_db: 0.0,
            }),
        }
    }

    #[test]
    fn cuts_fall_24_db_an_octave_and_are_off_at_their_ends() {
        let mut s = flat();
        assert_eq!(filters(&s, 48_000.0), [Coefficients::IDENTITY; FILTERS]);
        (s.low_cut_hz, s.high_cut_hz) = (200.0, 4_000.0);
        let cut = filters(&s, 48_000.0);
        let db = |hz: f32| -> f32 { cut.iter().map(|f| f.gain_db(48_000.0, hz)).sum() };
        assert!((db(200.0) + 3.0).abs() < 0.1 && (db(4_000.0) + 3.0).abs() < 0.1);
        assert!(db(900.0).abs() < 0.1, "flat between them: {}", db(900.0));
        assert!((db(100.0) + 24.0).abs() < 0.5 && (db(50.0) + 48.0).abs() < 0.5);
        assert!(db(8_000.0) < -24.0);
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
        (s.low_cut_hz, s.high_cut_hz) = (40.0, 12_000.0);
        (s.bells[0].gain_db, s.bells[1].gain_db, s.bells[2].gain_db) = (4.0, -5.0, 7.0);
        let drawn = filters(&s, 48_000.0);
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
            let db: f32 = drawn
                .iter()
                .map(|filter| filter.gain_db(48_000.0, hz))
                .sum();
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
