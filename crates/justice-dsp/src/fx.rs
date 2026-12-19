//! Small stereo effects: a resonant filter, a saturator and a chorus.
//!
//! Each takes its settings with `set` (smoothed, so knob moves and automation do not click)
//! and processes one stereo frame at a time. None allocates after `new`.

use crate::filter::{FilterMode, StateVariableFilter};
use crate::math::flush_denormal;
use crate::smooth::Smoothed;
use std::f32::consts::TAU;

/// A stereo 12 dB/octave filter with a smoothed cutoff.
#[derive(Clone, Debug)]
pub struct StereoFilter {
    filters: [StateVariableFilter; 2],
    cutoff: Smoothed,
    resonance: f32,
    mix: Smoothed,
}

impl StereoFilter {
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let mut cutoff = Smoothed::new(sample_rate);
        cutoff.snap(1_000.0f32.log2());
        let mut mix = Smoothed::new(sample_rate);
        mix.snap(1.0);
        Self {
            filters: [
                StateVariableFilter::new(sample_rate),
                StateVariableFilter::new(sample_rate),
            ],
            cutoff,
            resonance: 0.707,
            mix,
        }
    }

    /// Sets the response, the cutoff (Hz), the resonance (Q) and the wet mix (0..1).
    pub fn set(&mut self, mode: FilterMode, cutoff_hz: f32, resonance: f32, mix: f32) {
        for filter in &mut self.filters {
            filter.set_mode(mode);
        }
        // Smoothed in octaves, so a sweep sounds even.
        self.cutoff.set(cutoff_hz.max(1.0).log2());
        self.resonance = resonance.clamp(0.1, 20.0);
        self.mix.set(mix.clamp(0.0, 1.0));
        self.apply(self.cutoff.value().exp2());
    }

    /// Jumps to the settings at once (a new effect, not a change).
    pub fn settle(&mut self) {
        let target = self.cutoff.target();
        self.cutoff.snap(target);
        let mix = self.mix.target();
        self.mix.snap(mix);
        self.apply(target.exp2());
    }

    fn apply(&mut self, hz: f32) {
        for filter in &mut self.filters {
            filter.set_cutoff(hz);
            filter.set_resonance(self.resonance);
        }
    }

    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let before = self.cutoff.value();
        let octave = self.cutoff.tick();
        if octave != before {
            self.apply(octave.exp2());
        }
        let mix = self.mix.tick();
        let wet_l = self.filters[0].process(left);
        let wet_r = self.filters[1].process(right);
        (left + (wet_l - left) * mix, right + (wet_r - right) * mix)
    }

    pub fn reset(&mut self) {
        for filter in &mut self.filters {
            filter.reset();
        }
    }
}

/// A Kaiser-windowed half-band low-pass (cutoff at a quarter of its rate), `2 * center + 1`
/// taps, about 80 dB down in its stopband. Every other tap but the centre is zero.
fn half_band(center: usize) -> Vec<f64> {
    fn bessel_i0(x: f64) -> f64 {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / (2.0 * f64::from(k))).powi(2);
            sum += term;
        }
        sum
    }
    let beta = 8.0;
    let middle = center as f64;
    let mut taps: Vec<f64> = (0..=2 * center)
        .map(|n| {
            let t = n as f64 - middle;
            let sinc = if t == 0.0 {
                0.5
            } else {
                (0.5 * std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
            };
            let ratio = t / middle;
            sinc * bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    for tap in &mut taps {
        *tap /= sum;
    }
    taps
}

/// Some of a filter's taps, applied to a history at ages `start..start + taps.len()`;
/// stored oldest first so a dot product runs over contiguous memory.
#[derive(Clone, Debug)]
struct Phase {
    start: usize,
    taps: Vec<f32>,
}

impl Phase {
    /// The taps `(age, tap)` given, without the zeros at either end.
    fn new(mut taps: Vec<(usize, f64)>) -> Self {
        taps.retain(|(_, tap)| tap.abs() > 1e-12);
        taps.sort_by_key(|(age, _)| *age);
        let start = taps.first().map_or(0, |(age, _)| *age);
        let end = taps.last().map_or(0, |(age, _)| *age + 1);
        let mut dense = vec![0.0f32; end - start];
        for (age, tap) in taps {
            dense[age - start] = tap as f32;
        }
        dense.reverse();
        Self { start, taps: dense }
    }

    fn reach(&self) -> usize {
        self.start + self.taps.len()
    }

    fn apply(&self, history: &History) -> f32 {
        let samples = history.span(self.start, self.taps.len());
        self.taps.iter().zip(samples).map(|(t, x)| t * x).sum()
    }
}

/// The last samples of a signal, stored twice over so any run of them is contiguous.
#[derive(Clone, Debug)]
struct History {
    samples: Vec<f32>,
    newest: usize,
}

impl History {
    fn new(length: usize) -> Self {
        let length = length.max(1);
        Self {
            samples: vec![0.0; 2 * length],
            newest: 0,
        }
    }

    fn push(&mut self, x: f32) {
        let length = self.samples.len() / 2;
        self.newest = (self.newest + 1) % length;
        self.samples[self.newest] = x;
        self.samples[self.newest + length] = x;
    }

    /// `count` samples, oldest first, the newest of them `age` samples old.
    fn span(&self, age: usize, count: usize) -> &[f32] {
        let length = self.samples.len() / 2;
        let end = self.newest + length - age + 1;
        &self.samples[end - count..end]
    }

    fn clear(&mut self) {
        self.samples.fill(0.0);
    }
}

/// Doubling and halving the rate with a half-band filter, polyphase: only the taps that
/// meet a sample are computed.
#[derive(Clone, Debug)]
struct HalfBand {
    /// The two outputs per input when doubling.
    up: [Phase; 2],
    /// When halving: the taps on even-numbered and on odd-numbered samples.
    down: [Phase; 2],
}

impl HalfBand {
    fn new(center: usize) -> Self {
        let taps = half_band(center);
        let up = [0, 1].map(|phase| {
            Phase::new(
                taps.iter()
                    .enumerate()
                    .filter(|(n, _)| n % 2 == phase)
                    .map(|(n, tap)| ((n - phase) / 2, 2.0 * tap))
                    .collect(),
            )
        });
        // Halving at even output m: s[2m - n]; n even reads the even samples at age n / 2,
        // n odd the odd samples at age (n + 1) / 2 - 1 (the newest odd one is s[2m - 1]).
        let down = [0, 1].map(|phase| {
            Phase::new(
                taps.iter()
                    .enumerate()
                    .filter(|(n, _)| n % 2 == phase)
                    .map(|(n, tap)| (if phase == 0 { n / 2 } else { n.div_ceil(2) - 1 }, *tap))
                    .collect(),
            )
        });
        Self { up, down }
    }

    /// Frames of delay doubling then halving adds, at the lower rate.
    const fn delay(center: usize) -> usize {
        center
    }
}

/// One stage's state for one channel.
#[derive(Clone, Debug)]
struct Stage {
    input: History,
    even: History,
    odd: History,
}

impl Stage {
    fn new(filter: &HalfBand) -> Self {
        Self {
            input: History::new(filter.up[0].reach().max(filter.up[1].reach())),
            even: History::new(filter.down[0].reach()),
            odd: History::new(filter.down[1].reach()),
        }
    }

    fn up(&mut self, filter: &HalfBand, x: f32) -> [f32; 2] {
        self.input.push(x);
        [
            filter.up[0].apply(&self.input),
            filter.up[1].apply(&self.input),
        ]
    }

    fn down(&mut self, filter: &HalfBand, [first, second]: [f32; 2]) -> f32 {
        self.even.push(first);
        let out = filter.down[0].apply(&self.even) + filter.down[1].apply(&self.odd);
        self.odd.push(second);
        flush_denormal(out)
    }

    fn clear(&mut self) {
        self.input.clear();
        self.even.clear();
        self.odd.clear();
    }
}

/// Centre of the first stage's filter (1x to 2x): 63 taps.
const FIRST_CENTER: usize = 31;
/// Centre of the second stage's (2x to 4x): its band to keep is narrow, so 25 taps do.
const SECOND_CENTER: usize = 12;

/// One channel: both stages, the curve's memory and the dry delay.
#[derive(Clone, Debug)]
struct SaturatorChannel {
    first: Stage,
    second: Stage,
    dry: Vec<f32>,
    dry_position: usize,
    last: f32,
    last_integral: f32,
}

impl SaturatorChannel {
    fn new(first: &HalfBand, second: &HalfBand) -> Self {
        Self {
            first: Stage::new(first),
            second: Stage::new(second),
            dry: vec![0.0; Saturator::LATENCY],
            dry_position: 0,
            last: 0.0,
            last_integral: 0.0,
        }
    }

    fn reset(&mut self) {
        self.first.clear();
        self.second.clear();
        self.dry.fill(0.0);
        self.last = 0.0;
        self.last_integral = 0.0;
    }

    /// The dry input from as long ago as the wet path takes.
    fn delayed(&mut self, x: f32) -> f32 {
        let out = self.dry[self.dry_position];
        self.dry[self.dry_position] = x;
        self.dry_position = (self.dry_position + 1) % self.dry.len();
        out
    }

    /// `x` (already driven) through the curve at four times the rate.
    fn process(&mut self, first: &HalfBand, second: &HalfBand, x: f32) -> f32 {
        let doubled = self.first.up(first, x);
        let mut halved = [0.0; 2];
        for (slot, y) in halved.iter_mut().zip(doubled) {
            let [a, b] = self.second.up(second, y);
            let shaped = [self.shape(a), self.shape(b)];
            *slot = self.second.down(second, shaped);
        }
        self.first.down(first, halved)
    }

    /// tanh with first-order antiderivative anti-aliasing.
    fn shape(&mut self, x: f32) -> f32 {
        let previous = self.last;
        let integral = tanh_integral(x);
        let step = x - previous;
        let y = if step.abs() < 1e-4 {
            ((x + previous) * 0.5).tanh()
        } else {
            (integral - self.last_integral) / step
        };
        self.last = x;
        self.last_integral = integral;
        y
    }
}

/// ln(cosh x), the antiderivative of tanh, without overflow for large x.
fn tanh_integral(x: f32) -> f32 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f32::consts::LN_2
}

/// The level, as a peak, at which a change of drive keeps the loudness: about -18 dBFS.
const REFERENCE: f32 = 0.125;

/// A warm saturator: a tanh curve run at four times the rate, with antiderivative
/// anti-aliasing, so heavy drive does not fold harmonics back down as harsh tones. A signal
/// keeps its loudness at any drive: a fixed compensation gets it close, and a slow gain match
/// (about a second) evens out the rest at any input level; the Output knob changes it on
/// purpose. It adds [`Saturator::LATENCY`] frames of delay (the dry signal is delayed to
/// match).
#[derive(Clone, Debug)]
pub struct Saturator {
    drive: Smoothed,
    output: Smoothed,
    mix: Smoothed,
    first: HalfBand,
    second: HalfBand,
    channels: [SaturatorChannel; 2],
    /// The level compensation for `compensated_for` (recomputed when the drive moves).
    compensation: f32,
    compensated_for: f32,
    /// Slow averages of the dry and the saturated power, for the gain match.
    dry_power: f32,
    wet_power: f32,
    /// How far the averages move each frame.
    power_step: f32,
}

impl Saturator {
    /// Frames of delay the saturator adds.
    pub const LATENCY: usize = HalfBand::delay(FIRST_CENTER) + SECOND_CENTER / 2;

    /// A saturator at `sample_rate` (allocates its filters).
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let snapped = |value: f32| {
            let mut smoothed = Smoothed::new(sample_rate);
            smoothed.snap(value);
            smoothed
        };
        let first = HalfBand::new(FIRST_CENTER);
        let second = HalfBand::new(SECOND_CENTER);
        let channels = [
            SaturatorChannel::new(&first, &second),
            SaturatorChannel::new(&first, &second),
        ];
        Self {
            drive: snapped(1.0),
            output: snapped(1.0),
            mix: snapped(1.0),
            first,
            second,
            channels,
            compensation: 1.0,
            compensated_for: 1.0,
            dry_power: 0.0,
            wet_power: 0.0,
            power_step: 1.0 - (-1.0 / (GAIN_MATCH_SECONDS * sample_rate.max(1.0))).exp(),
        }
    }

    /// Sets the drive (dB into the curve), the output level (dB) and the wet mix (0..1).
    pub fn set(&mut self, drive_db: f32, output_db: f32, mix: f32) {
        self.drive.set(db_to_gain(drive_db));
        self.output.set(db_to_gain(output_db));
        self.mix.set(mix.clamp(0.0, 1.0));
    }

    pub fn settle(&mut self) {
        for smoothed in [&mut self.drive, &mut self.output, &mut self.mix] {
            let target = smoothed.target();
            smoothed.snap(target);
        }
    }

    /// The gain after the curve that keeps [`REFERENCE`] at its level (1 at no drive).
    fn compensation(drive: f32) -> f32 {
        let unity = REFERENCE.tanh() / REFERENCE;
        REFERENCE / (REFERENCE * drive).tanh() * unity
    }

    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let drive = self.drive.tick();
        let output = self.output.tick();
        let mix = self.mix.tick();
        if drive != self.compensated_for {
            self.compensation = Self::compensation(drive);
            self.compensated_for = drive;
        }
        let [l, r] = &mut self.channels;
        let curve_l = l.process(&self.first, &self.second, left * drive) * self.compensation;
        let curve_r = r.process(&self.first, &self.second, right * drive) * self.compensation;
        let dry_l = l.delayed(left);
        let dry_r = r.delayed(right);
        // Saturation squashes loud signals more than quiet ones: match the loudness the
        // curve took away, slowly, so it rides the level rather than the waveform.
        self.dry_power += (dry_l * dry_l + dry_r * dry_r - self.dry_power) * self.power_step;
        self.wet_power +=
            (curve_l * curve_l + curve_r * curve_r - self.wet_power) * self.power_step;
        let matched = ((self.dry_power + POWER_FLOOR) / (self.wet_power + POWER_FLOOR))
            .sqrt()
            .clamp(0.25, 4.0);
        let gain = output * matched;
        let (wet_l, wet_r) = (curve_l * gain, curve_r * gain);
        (dry_l + (wet_l - dry_l) * mix, dry_r + (wet_r - dry_r) * mix)
    }

    pub fn reset(&mut self) {
        for channel in &mut self.channels {
            channel.reset();
        }
        self.dry_power = 0.0;
        self.wet_power = 0.0;
    }
}

/// How slowly the saturator's gain match follows the level, in seconds: longer than a beat,
/// so it does not ride the level within one (0.3 s moved it up to 3 dB on a drum loop).
const GAIN_MATCH_SECONDS: f32 = 1.0;
/// Power below which the gain match stays near unity (about -100 dBFS).
const POWER_FLOOR: f32 = 1e-10;

fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// The longest modulated delay a chorus voice reads, in seconds.
const CHORUS_MAX_SECONDS: f32 = 0.05;
/// The chorus's centre delay, in seconds.
const CHORUS_BASE_SECONDS: f32 = 0.012;

/// A stereo chorus: each side reads its own delay line, swept by a sine a quarter turn apart,
/// with cubic interpolation.
#[derive(Clone, Debug)]
pub struct Chorus {
    sample_rate: f32,
    lines: [Vec<f32>; 2],
    write: usize,
    phase: f32,
    rate: Smoothed,
    depth: Smoothed,
    mix: Smoothed,
}

impl Chorus {
    /// A chorus at `sample_rate` (allocates its lines).
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let size = (sample_rate * CHORUS_MAX_SECONDS) as usize + 4;
        Self {
            sample_rate,
            lines: [vec![0.0; size], vec![0.0; size]],
            write: 0,
            phase: 0.0,
            rate: Smoothed::new(sample_rate),
            depth: Smoothed::new(sample_rate),
            mix: Smoothed::new(sample_rate),
        }
    }

    /// Sets the sweep rate (Hz), the depth (0..1, up to ±8 ms) and the wet mix (0..1).
    pub fn set(&mut self, rate_hz: f32, depth: f32, mix: f32) {
        self.rate.set(rate_hz.clamp(0.01, 10.0));
        self.depth.set(depth.clamp(0.0, 1.0));
        self.mix.set(mix.clamp(0.0, 1.0));
    }

    pub fn settle(&mut self) {
        for smoothed in [&mut self.rate, &mut self.depth, &mut self.mix] {
            let target = smoothed.target();
            smoothed.snap(target);
        }
    }

    /// Cubic (Hermite) read `frames` behind the write position.
    fn read(line: &[f32], write: usize, frames: f32) -> f32 {
        let len = line.len();
        let position = write as f32 + len as f32 - frames;
        let index = position.floor();
        let t = position - index;
        let i = index as usize;
        let at = |offset: usize| line[(i + len + offset - 1) % len];
        let (y0, y1, y2, y3) = (at(0), at(1), at(2), at(3));
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        ((c3 * t + c2) * t + c1) * t + y1
    }

    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let rate = self.rate.tick();
        let depth = self.depth.tick();
        let mix = self.mix.tick();
        self.lines[0][self.write] = flush_denormal(left);
        self.lines[1][self.write] = flush_denormal(right);
        let base = CHORUS_BASE_SECONDS * self.sample_rate;
        let swing = 0.008 * self.sample_rate * depth;
        let sweep_l = (self.phase * TAU).sin();
        let sweep_r = ((self.phase + 0.25) * TAU).sin();
        let wet_l = Self::read(&self.lines[0], self.write, base + swing * sweep_l);
        let wet_r = Self::read(&self.lines[1], self.write, base + swing * sweep_r);
        self.write = (self.write + 1) % self.lines[0].len();
        self.phase = (self.phase + rate / self.sample_rate).fract();
        // Equal parts at full mix keep the level steady.
        let dry = 1.0 - 0.5 * mix;
        let wet = 0.5 * mix;
        (left * dry + wet_l * wet, right * dry + wet_r * wet)
    }

    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.phase = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn sine(hz: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| (TAU * hz * n as f32 / RATE).sin() * 0.5)
            .collect()
    }

    fn rms(signal: &[f32]) -> f32 {
        (signal.iter().map(|x| x * x).sum::<f32>() / signal.len() as f32).sqrt()
    }

    #[test]
    fn a_low_pass_keeps_lows_and_cuts_highs() {
        let mut filter = StereoFilter::new(RATE);
        filter.set(FilterMode::LowPass, 500.0, 0.707, 1.0);
        filter.settle();
        let run = |filter: &mut StereoFilter, hz: f32| {
            filter.reset();
            let out: Vec<f32> = sine(hz, 9_600)
                .into_iter()
                .map(|x| filter.process(x, x).0)
                .collect();
            rms(&out[4_800..])
        };
        let low = run(&mut filter, 100.0);
        let high = run(&mut filter, 8_000.0);
        assert!(low > 0.3, "low {low}");
        assert!(high < 0.01, "high {high}");
    }

    #[test]
    fn an_off_mix_passes_the_signal_unchanged() {
        let mut saturator = Saturator::new(RATE);
        saturator.set(24.0, 0.0, 0.0);
        saturator.settle();
        let mut chorus = Chorus::new(RATE);
        chorus.set(1.0, 1.0, 0.0);
        chorus.settle();
        let input = sine(440.0, 2_000);
        for (n, &x) in input.iter().enumerate() {
            // The saturator's dry path is delayed to line up with its wet path.
            let expected = n
                .checked_sub(Saturator::LATENCY)
                .map_or(0.0, |earlier| input[earlier]);
            assert!((saturator.process(x, x).0 - expected).abs() < 1e-6);
            assert!((chorus.process(x, -x).1 + x).abs() < 1e-6);
        }
    }

    #[test]
    fn saturation_stays_bounded_and_adds_little_aliasing() {
        let mut saturator = Saturator::new(RATE);
        saturator.set(30.0, 0.0, 1.0);
        saturator.settle();
        // A high tone driven hard: its odd harmonics land above Nyquist and fold back.
        let hz = 5_000.0;
        let out: Vec<f32> = sine(hz, 48_000)
            .into_iter()
            .map(|x| saturator.process(x, x).0)
            .collect();
        assert!(out.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
        // The fold-back of the 5th harmonic lands at 48 k - 25 k = 23 kHz... and the 7th at
        // 35 k → 13 kHz; measure 13 kHz against the fundamental.
        let level = |f: f32| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (n, x) in out[8_000..].iter().enumerate() {
                let w = f64::from(TAU * f / RATE) * n as f64;
                re += f64::from(*x) * w.cos();
                im += f64::from(*x) * w.sin();
            }
            (re * re + im * im).sqrt()
        };
        let ratio = level(13_000.0) / level(hz);
        let db = 20.0 * ratio.log10();
        // A plain tanh leaves it near -17 dB; oversampling with ADAA, far below.
        assert!(db < -60.0, "aliased 7th harmonic at {db:.1} dB");
    }

    #[test]
    fn a_gentle_saturation_lines_up_with_the_dry_signal() {
        let mut saturator = Saturator::new(RATE);
        saturator.set(0.0, 0.0, 1.0);
        saturator.settle();
        let input: Vec<f32> = sine(1_000.0, 4_800).iter().map(|x| x * 0.02).collect();
        let out: Vec<f32> = input.iter().map(|&x| saturator.process(x, x).0).collect();
        let error: Vec<f32> = out[Saturator::LATENCY + 200..]
            .iter()
            .zip(&input[200..])
            .map(|(y, x)| y - x)
            .collect();
        // Antiderivative anti-aliasing delays by half a sample at four times the rate (an
        // eighth here): at 1 kHz that alone is 1.6 %, and harmless when mixed.
        let ratio = rms(&error) / rms(&input[200..]);
        assert!(ratio < 0.02, "wet differs from the delayed dry by {ratio}");
    }

    #[test]
    fn saturation_keeps_the_level_at_any_drive() {
        // A sine at C7, quiet (-18 dB RMS) and hot (-9 dB RMS, a synth played loud): the
        // level stays within about a dB at any drive.
        for amplitude in [0.25f32, 0.7] {
            let input: Vec<f32> = sine(2_093.0, 240_000)
                .iter()
                .map(|x| x * 2.0 * amplitude)
                .collect();
            let dry = 20.0 * rms(&input).log10();
            for drive in [0.0, 12.0, 24.0, 36.0] {
                let mut saturator = Saturator::new(RATE);
                saturator.set(drive, 0.0, 1.0);
                saturator.settle();
                let out: Vec<f32> = input.iter().map(|&x| saturator.process(x, x).0).collect();
                let wet = 20.0 * rms(&out[144_000..]).log10();
                assert!(
                    (wet - dry).abs() < 1.5,
                    "at {dry:.1} dB, drive {drive}: {wet:.1} dB"
                );
            }
        }
    }

    #[test]
    fn a_high_note_driven_hard_does_not_fold_back() {
        // C7 at full drive: tester's harsh case (fold-back at -49 dB when run at twice the
        // rate). Every harmonic that could fold into the audible band, at 2x or 4x.
        let f0 = 2_093.0f32;
        let mut saturator = Saturator::new(RATE);
        saturator.set(36.0, 0.0, 1.0);
        saturator.settle();
        let out: Vec<f32> = sine(f0, 48_000)
            .into_iter()
            .map(|x| saturator.process(x * 0.5, x * 0.5).0)
            .collect();
        // Blackman-Harris windowed, so the strong harmonics do not leak into the lines
        // measured between them.
        let span = &out[8_000..];
        let length = span.len() as f64;
        let level = |f: f32| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (n, x) in span.iter().enumerate() {
                let phase = std::f64::consts::TAU * n as f64 / length;
                let window = 0.35875 - 0.48829 * phase.cos() + 0.14128 * (2.0 * phase).cos()
                    - 0.01168 * (3.0 * phase).cos();
                let w = f64::from(TAU * f / RATE) * n as f64;
                re += f64::from(*x) * window * w.cos();
                im += f64::from(*x) * window * w.sin();
            }
            (re * re + im * im).sqrt()
        };
        let fundamental = level(f0);
        let mut worst = f64::MIN;
        for rate in [96_000.0f32, 192_000.0] {
            for n in 1..200 {
                let folded = rate - n as f32 * f0;
                if (200.0..20_000.0).contains(&folded) {
                    let db = 20.0 * (level(folded) / fundamental).log10();
                    worst = worst.max(db);
                }
            }
        }
        assert!(worst < -70.0, "fold-back at {worst:.1} dB");
    }

    #[test]
    fn the_chorus_widens_a_mono_signal() {
        let mut chorus = Chorus::new(RATE);
        chorus.set(0.8, 1.0, 1.0);
        chorus.settle();
        let out: Vec<(f32, f32)> = sine(440.0, 48_000)
            .into_iter()
            .map(|x| chorus.process(x, x))
            .collect();
        let difference: Vec<f32> = out[4_800..].iter().map(|(l, r)| l - r).collect();
        assert!(rms(&difference) > 0.01, "left and right differ");
        assert!(out.iter().all(|(l, r)| l.abs() < 1.0 && r.abs() < 1.0));
    }
}
