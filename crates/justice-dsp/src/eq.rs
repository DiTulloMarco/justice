//! The equaliser: a low cut, a low shelf, four bells, a high shelf and a high cut, in stereo.
//!
//! Its settings glide (`docs/audio-quality.md` item 1b): frequencies (on a log scale), gains
//! and widths follow their targets over about 5 ms, and the filters are recomputed every
//! [`STRIDE`] frames while anything moves, so sweeps and automation do not zipper. A cut
//! shifts the phase even at its edge, so it fades in and out as it is switched on and off,
//! and biquads jump when moved fast near the top of the band: the cuts are state-variable
//! filters, with the same response.

use crate::biquad::{Biquad, Coefficients};
use crate::filter::{FilterMode, StateVariableFilter};
use crate::smooth::Smoothed;

/// How often moving settings recompute the filters, in frames.
const STRIDE: usize = 16;
/// The same for the cuts, which move further.
const CUT_STRIDE: usize = 4;

/// At or below this a low cut is off; at or above [`HIGH_CUT_OFF`] a high cut is.
pub const LOW_CUT_OFF: f32 = 20.0;
pub const HIGH_CUT_OFF: f32 = 20_000.0;

/// The filters it is made of: each cut takes two (24 dB per octave).
pub const FILTERS: usize = 10;
/// The bands between the cuts among them, and how many they are.
const BANDS: std::ops::Range<usize> = 2..8;
const BAND_COUNT: usize = 6;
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

/// Whether a cut at `hz` does anything: from a little past its end, so a glide that lands
/// there is off.
fn low_cut_on(hz: f32) -> bool {
    hz > LOW_CUT_OFF * 1.001
}

fn high_cut_on(hz: f32) -> bool {
    hz < HIGH_CUT_OFF * 0.999
}

/// The filters `s` settles to: for drawing the response ([`Coefficients::gain_db`]; the
/// filters' gains in dB add up).
#[must_use]
pub fn filters(s: &EqSettings, sample_rate: f32) -> [Coefficients; FILTERS] {
    let peak = |bell: &Bell| Coefficients::peak(sample_rate, bell.hz, bell.q, bell.gain_db);
    let low_cut = |q| {
        if low_cut_on(s.low_cut_hz) {
            Coefficients::cut(sample_rate, s.low_cut_hz, q, true)
        } else {
            Coefficients::IDENTITY
        }
    };
    let high_cut = |q| {
        if high_cut_on(s.high_cut_hz) {
            Coefficients::cut(sample_rate, s.high_cut_hz, q, false)
        } else {
            Coefficients::IDENTITY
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

/// A running low or high cut, in stereo.
#[derive(Clone, Debug)]
struct Cut {
    /// The two halves, a side.
    sides: [[StateVariableFilter; 2]; 2],
    /// How much of it is heard, 0 (passed over) to 1.
    amount: Smoothed,
}

impl Cut {
    fn new(sample_rate: f32, mode: FilterMode) -> Self {
        let side = CUT_Q.map(|q| {
            let mut filter = StateVariableFilter::new(sample_rate);
            filter.set_mode(mode);
            filter.set_resonance(q);
            filter
        });
        Self {
            sides: [side.clone(), side],
            amount: Smoothed::new(sample_rate),
        }
    }

    fn set(&mut self, hz: f32, on: bool) {
        self.amount.set(if on { 1.0 } else { 0.0 });
        if !on && self.amount.value() == 0.0 {
            // Faded out: it starts afresh.
            self.reset();
        }
        for filter in self.sides.iter_mut().flatten() {
            filter.set_cutoff(hz);
        }
    }

    #[inline]
    fn process(&mut self, dry: (f32, f32)) -> (f32, f32) {
        let amount = self.amount.value();
        if amount == 0.0 {
            return dry;
        }
        let [left, right] = &mut self.sides;
        let l = left.iter_mut().fold(dry.0, |x, half| half.process(x));
        let r = right.iter_mut().fold(dry.1, |x, half| half.process(x));
        if amount == 1.0 {
            return (l, r);
        }
        // Eased at both ends, so the fade has no corner where it begins.
        let amount = amount * amount * (3.0 - 2.0 * amount);
        (dry.0 + (l - dry.0) * amount, dry.1 + (r - dry.1) * amount)
    }

    fn reset(&mut self) {
        let filters = self.sides.iter_mut().flatten();
        filters.for_each(StateVariableFilter::reset);
    }
}

/// A running equaliser.
#[derive(Clone, Debug)]
pub struct Eq {
    sample_rate: f32,
    /// [`EqSettings::values`], gliding.
    values: [Smoothed; VALUES],
    low_cut: Cut,
    high_cut: Cut,
    /// The bands between the cuts: the shelves, the mid bell and the other bells.
    filters: [Coefficients; BAND_COUNT],
    /// Those heard: the shelves and the mid bell always, the other bells once they have
    /// done something.
    active: [bool; BAND_COUNT],
    state: [[Biquad; BAND_COUNT]; 2],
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
            low_cut: Cut::new(sample_rate, FilterMode::HighPass),
            high_cut: Cut::new(sample_rate, FilterMode::LowPass),
            filters: [Coefficients::IDENTITY; BAND_COUNT],
            active: std::array::from_fn(|index| index < 3),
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
            self.update_cuts();
            self.update_bands();
        }
    }

    fn now(&self) -> EqSettings {
        EqSettings::from_values(&self.values.each_ref().map(Smoothed::value))
    }

    fn update_cuts(&mut self) {
        let now = self.now();
        self.low_cut.set(now.low_cut_hz, low_cut_on(now.low_cut_hz));
        self.high_cut
            .set(now.high_cut_hz, high_cut_on(now.high_cut_hz));
    }

    fn update_bands(&mut self) {
        let all = filters(&self.now(), self.sample_rate);
        self.filters.copy_from_slice(&all[BANDS]);
        for (active, filter) in self.active.iter_mut().zip(&self.filters) {
            *active |= *filter != Coefficients::IDENTITY;
        }
    }

    fn settled(&self) -> bool {
        self.values
            .iter()
            .chain([&self.low_cut.amount, &self.high_cut.amount])
            .all(|value| value.value() == value.target())
    }

    /// Filters one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        if self.moving {
            for value in &mut self.values {
                value.tick();
            }
            self.low_cut.amount.tick();
            self.high_cut.amount.tick();
            if self.countdown.is_multiple_of(CUT_STRIDE) {
                self.update_cuts();
            }
            if self.countdown == 0 {
                self.update_bands();
                self.countdown = STRIDE;
                if self.settled() {
                    self.moving = false;
                }
            }
            self.countdown -= 1;
        }
        let (mut l, mut r) = self.low_cut.process((left, right));
        for (index, filter) in self.filters.iter().enumerate() {
            if self.active[index] {
                l = self.state[0][index].process(filter, l);
                r = self.state[1][index].process(filter, r);
            }
        }
        self.high_cut.process((l, r))
    }

    /// Clears the filters' memory.
    pub fn reset(&mut self) {
        for biquad in self.state.iter_mut().flatten() {
            biquad.reset();
        }
        self.low_cut.reset();
        self.high_cut.reset();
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

    /// The largest second difference of a 440 Hz tone at full scale through `settings`, one
    /// for each 0.25 s: a jump in the waveform stands far above the tone's own bend.
    fn roughest(settings: &[EqSettings]) -> f32 {
        let mut eq = Eq::new(48_000.0);
        let mut out = Vec::new();
        for s in settings {
            eq.set(s);
            for _ in 0..12_000 {
                let phase = (out.len() as f64 * 440.0 / 48_000.0).fract();
                let x = (std::f64::consts::TAU * phase).sin() as f32;
                out.push(eq.process(x, x).0);
            }
        }
        // Past the tone's own start.
        out[4_800..]
            .windows(3)
            .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn cuts_switch_and_move_without_a_click() {
        let low = |hz| EqSettings {
            low_cut_hz: hz,
            ..flat()
        };
        let high = |hz| EqSettings {
            high_cut_hz: hz,
            ..flat()
        };
        let plain = roughest(&[flat()]);
        // Off to on and back, then moves without switching, to the ends of the range.
        for (a, b) in [
            (low(LOW_CUT_OFF), low(400.0)),
            (high(HIGH_CUT_OFF), high(500.0)),
            (low(21.0), low(400.0)),
            (high(19_900.0), high(500.0)),
            (high(19_900.0), high(15_000.0)),
        ] {
            let moved = roughest(&[a, b, a, b, a]);
            assert!(moved < plain * 3.0, "{moved} over {plain}: {a:?} {b:?}");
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
