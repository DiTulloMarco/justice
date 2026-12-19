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

/// Taps of the half-band filters used to run the saturator at twice the rate.
const OVERSAMPLE_TAPS: usize = 63;
/// The delay the two filters add, in frames at the track's rate.
const OVERSAMPLE_DELAY: usize = OVERSAMPLE_TAPS - 1;

/// A Kaiser-windowed sinc low-pass at a quarter of the doubled rate (just below the track's
/// Nyquist), about 80 dB down in its stopband.
fn half_band_taps() -> Vec<f32> {
    fn bessel_i0(x: f64) -> f64 {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / (2.0 * f64::from(k))).powi(2);
            sum += term;
        }
        sum
    }
    let beta = 8.0;
    let cutoff = 0.225;
    let middle = (OVERSAMPLE_TAPS - 1) as f64 / 2.0;
    let mut taps: Vec<f64> = (0..OVERSAMPLE_TAPS)
        .map(|n| {
            let t = n as f64 - middle;
            let sinc = if t == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * std::f64::consts::PI * cutoff * t).sin() / (std::f64::consts::PI * t)
            };
            let ratio = t / middle;
            sinc * bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    for tap in &mut taps {
        *tap /= sum;
    }
    taps.into_iter().map(|tap| tap as f32).collect()
}

/// One channel's state: the filters' histories (at twice the rate) and the dry delay.
#[derive(Clone, Debug)]
struct SaturatorChannel {
    up: Vec<f32>,
    down: Vec<f32>,
    dry: Vec<f32>,
    position: usize,
    dry_position: usize,
    last: f32,
}

impl SaturatorChannel {
    fn new() -> Self {
        Self {
            up: vec![0.0; OVERSAMPLE_TAPS],
            down: vec![0.0; OVERSAMPLE_TAPS],
            dry: vec![0.0; OVERSAMPLE_DELAY / 2],
            position: 0,
            dry_position: 0,
            last: 0.0,
        }
    }

    fn reset(&mut self) {
        self.up.fill(0.0);
        self.down.fill(0.0);
        self.dry.fill(0.0);
        self.last = 0.0;
    }

    fn convolve(taps: &[f32], history: &[f32], newest: usize) -> f32 {
        let len = history.len();
        taps.iter()
            .enumerate()
            .map(|(k, tap)| tap * history[(newest + len - k) % len])
            .sum()
    }

    /// The dry input from as long ago as the wet path takes.
    fn delayed(&mut self, x: f32) -> f32 {
        let out = self.dry[self.dry_position];
        self.dry[self.dry_position] = x;
        self.dry_position = (self.dry_position + 1) % self.dry.len();
        out
    }

    /// `x` (already driven) through the curve at twice the rate.
    fn process(&mut self, taps: &[f32], x: f32) -> f32 {
        let mut kept = 0.0;
        for (phase, input) in [x * 2.0, 0.0].into_iter().enumerate() {
            self.up[self.position] = input;
            let upsampled = Self::convolve(taps, &self.up, self.position);
            let shaped = self.shape(upsampled);
            self.down[self.position] = shaped;
            if phase == 0 {
                kept = Self::convolve(taps, &self.down, self.position);
            }
            self.position = (self.position + 1) % OVERSAMPLE_TAPS;
        }
        flush_denormal(kept)
    }

    /// tanh with first-order antiderivative anti-aliasing.
    fn shape(&mut self, x: f32) -> f32 {
        let previous = self.last;
        self.last = x;
        let step = x - previous;
        if step.abs() < 1e-4 {
            ((x + previous) * 0.5).tanh()
        } else {
            (tanh_integral(x) - tanh_integral(previous)) / step
        }
    }
}

/// ln(cosh x), the antiderivative of tanh, without overflow for large x.
fn tanh_integral(x: f32) -> f32 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f32::consts::LN_2
}

/// A warm saturator: a tanh curve run at twice the rate, with antiderivative
/// anti-aliasing, so heavy drive does not fold harmonics back down as harsh tones. It adds
/// [`Saturator::LATENCY`] frames of delay (the dry signal is delayed to match).
#[derive(Clone, Debug)]
pub struct Saturator {
    drive: Smoothed,
    output: Smoothed,
    mix: Smoothed,
    taps: Vec<f32>,
    channels: [SaturatorChannel; 2],
}

impl Saturator {
    /// Frames of delay the saturator adds.
    pub const LATENCY: usize = OVERSAMPLE_DELAY / 2;

    /// A saturator at `sample_rate` (allocates its filters).
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let snapped = |value: f32| {
            let mut smoothed = Smoothed::new(sample_rate);
            smoothed.snap(value);
            smoothed
        };
        Self {
            drive: snapped(1.0),
            output: snapped(1.0),
            mix: snapped(1.0),
            taps: half_band_taps(),
            channels: [SaturatorChannel::new(), SaturatorChannel::new()],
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

    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let drive = self.drive.tick();
        let output = self.output.tick();
        let mix = self.mix.tick();
        // Louder drive is evened out a little, so the knob mostly changes colour.
        let gain = output / drive.sqrt();
        let [l, r] = &mut self.channels;
        let wet_l = l.process(&self.taps, left * drive) * gain;
        let wet_r = r.process(&self.taps, right * drive) * gain;
        let dry_l = l.delayed(left);
        let dry_r = r.delayed(right);
        (dry_l + (wet_l - dry_l) * mix, dry_r + (wet_r - dry_r) * mix)
    }

    pub fn reset(&mut self) {
        for channel in &mut self.channels {
            channel.reset();
        }
    }
}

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
        // A plain tanh leaves it near -17 dB; oversampling with ADAA, about -74 dB.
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
        // Antiderivative anti-aliasing delays by half a sample at the doubled rate (a quarter
        // here): at 1 kHz that alone is 3.3 %, and harmless when mixed (its comb's first
        // notch would be far above hearing).
        let ratio = rms(&error) / rms(&input[200..]);
        assert!(ratio < 0.04, "wet differs from the delayed dry by {ratio}");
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
