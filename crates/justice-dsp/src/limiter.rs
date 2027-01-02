//! The master limiter: look-ahead, linked channels, program-dependent release and a
//! true-peak ceiling.
//!
//! The signal is delayed by [`Limiter::latency`] frames, so the gain is already down when a
//! peak arrives: nothing is clipped or bent, the level just dips and recovers. Peaks are
//! measured between samples too ([`TruePeak`]), where a converter or an MP3 encoder would
//! find them. Both channels share one gain, so the stereo image does not shift.
//!
//! The gain path is the classic hold-then-average one: each sample's required gain is held
//! (the minimum over the look-ahead window), then averaged over the same window. The average
//! reaches the hold's value exactly when the peak arrives, and never goes above any gain a
//! sample in its window needs. The release is fast after a short burst of limiting and slows
//! down while limiting is sustained, so drums recover quickly and a dense mix does not pump.

use crate::math::db_to_linear;

/// How far ahead the limiter looks, in seconds.
pub const LOOKAHEAD_SECONDS: f32 = 0.0015;
/// The default ceiling, in dB true peak: the usual target for streaming and lossy files.
pub const DEFAULT_CEILING_DB: f32 = -1.0;

/// Interpolation phases of the true-peak estimate: 8x oversampling, where BS.1770 asks for
/// 4x, since a sharp peak between two of 4x's points can be 0.2 dB higher than both.
const PHASES: usize = 8;
/// Taps per phase of the interpolation filter.
const TAPS: usize = 16;
/// The shape of its Kaiser window: flat to 20 kHz within a few hundredths of a dB.
const KAISER_BETA: f32 = 5.0;
/// The most the estimate reads too low, in dB (worst of random bursts up to 20 kHz: 0.076).
/// The limiter aims this far under its ceiling, so that other meters find it kept.
const ESTIMATE_ERROR_DB: f32 = 0.08;

/// The modified Bessel function of order 0, for the Kaiser window.
fn bessel_i0(x: f32) -> f32 {
    let quarter = x * x / 4.0;
    let (mut term, mut sum) = (1.0_f32, 1.0_f32);
    for k in 1..20 {
        term *= quarter / (k * k) as f32;
        sum += term;
    }
    sum
}

/// An estimate of the peaks between samples, from 8x oversampling with a windowed-sinc
/// filter. Its readings are [`TruePeak::DELAY`] samples behind its input.
#[derive(Clone, Debug)]
pub struct TruePeak {
    /// The last `TAPS` samples, newest first from `at`; written twice, `TAPS` apart, so
    /// that they are always in one piece.
    history: [f32; 2 * TAPS],
    at: usize,
    coefficients: [[f32; TAPS]; PHASES],
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeak {
    /// How many samples behind its input a reading is.
    pub const DELAY: usize = TAPS / 2;

    /// A silent estimator.
    #[must_use]
    pub fn new() -> Self {
        let mut coefficients = [[0.0; TAPS]; PHASES];
        for (phase, row) in coefficients.iter_mut().enumerate() {
            let fraction = phase as f32 / PHASES as f32;
            for (tap, coefficient) in row.iter_mut().enumerate() {
                // Tap `tap` holds the sample `tap` steps back; the point estimated sits
                // `fraction` after the sample DELAY steps back.
                let x = Self::DELAY as f32 - tap as f32 + fraction;
                let sinc = if x.abs() < 1.0e-6 {
                    1.0
                } else {
                    let px = std::f32::consts::PI * x;
                    px.sin() / px
                };
                let across = ((x - 0.5) / (TAPS as f32 / 2.0 + 0.5)).clamp(-1.0, 1.0);
                let window = bessel_i0(KAISER_BETA * (1.0 - across * across).sqrt())
                    / bessel_i0(KAISER_BETA);
                *coefficient = sinc * window;
            }
            // Exactly 1 for a steady level: the window alone would read a little low.
            let sum: f32 = row.iter().sum();
            for coefficient in row.iter_mut() {
                *coefficient /= sum;
            }
        }
        Self {
            history: [0.0; 2 * TAPS],
            at: 0,
            coefficients,
        }
    }

    /// Takes the next sample; returns the largest magnitude around the sample
    /// [`TruePeak::DELAY`] steps back, between it and the one after it.
    pub fn next(&mut self, input: f32) -> f32 {
        self.at = (self.at + TAPS - 1) % TAPS;
        self.history[self.at] = input;
        self.history[self.at + TAPS] = input;
        let recent = &self.history[self.at..self.at + TAPS];
        let mut peak = recent[Self::DELAY].abs();
        for row in &self.coefficients {
            let sum: f32 = row.iter().zip(recent).map(|(c, sample)| c * sample).sum();
            peak = peak.max(sum.abs());
        }
        peak
    }

    /// Forgets what it heard.
    pub fn reset(&mut self) {
        self.history = [0.0; 2 * TAPS];
    }
}

/// The look-ahead window, in frames, at `sample_rate`.
fn window_at(sample_rate: f32) -> usize {
    ((LOOKAHEAD_SECONDS * sample_rate).round() as usize).max(4)
}

/// How many frames late a [`Limiter`] at `sample_rate` plays.
#[must_use]
pub fn latency_at(sample_rate: f32) -> usize {
    window_at(sample_rate) - 1 + TruePeak::DELAY
}

/// The master limiter. Built off the audio thread; processing does not allocate.
#[derive(Clone, Debug)]
pub struct Limiter {
    ceiling: f32,
    ceiling_db: f32,
    /// After the ceiling came down: the one before, and for how many frames more the sound
    /// on its way out was turned down for it.
    before: (f32, usize),
    /// What it turns peaks down to: the ceiling less the estimate's error.
    aim: f32,
    window: usize,
    /// The audio, waiting `latency` frames.
    delay: Vec<[f32; 2]>,
    delay_at: usize,
    /// Required gains of the last `window` frames, for the hold.
    required: Vec<f32>,
    required_at: usize,
    /// Indices into `required` of a falling run of minima (a monotonic queue).
    queue: Vec<usize>,
    queue_head: usize,
    queue_len: usize,
    /// The last `window` held gains, and their sum, for the average.
    held: Vec<f32>,
    held_at: usize,
    held_sum: f64,
    last_reading: f32,
    gain: f32,
    /// How deep limiting has been lately (0..1), for the release.
    sustain: f32,
    fast_release: f32,
    slow_release: f32,
    sustain_coefficient: f32,
    detectors: [TruePeak; 2],
    /// 0 bypassed .. 1 limiting, gliding so switching does not click.
    engaged: f32,
    engage_step: f32,
}

impl Limiter {
    /// A limiter at `sample_rate` keeping true peaks under `ceiling_db`.
    #[must_use]
    pub fn new(sample_rate: f32, ceiling_db: f32) -> Self {
        let window = window_at(sample_rate);
        let latency = latency_at(sample_rate);
        let per_second = |seconds: f32| 1.0 - (-1.0 / (seconds * sample_rate)).exp();
        Self {
            ceiling: db_to_linear(ceiling_db.min(0.0)),
            ceiling_db,
            before: (0.0, 0),
            aim: db_to_linear(ceiling_db.min(0.0) - ESTIMATE_ERROR_DB),
            window,
            delay: vec![[0.0; 2]; latency],
            delay_at: 0,
            required: vec![1.0; window],
            required_at: 0,
            queue: vec![0; window],
            queue_head: 0,
            queue_len: 0,
            held: vec![1.0; window],
            held_at: 0,
            held_sum: window as f64,
            last_reading: 0.0,
            gain: 1.0,
            sustain: 0.0,
            fast_release: per_second(0.04),
            slow_release: per_second(0.5),
            sustain_coefficient: per_second(1.0),
            detectors: [TruePeak::new(), TruePeak::new()],
            engaged: 1.0,
            engage_step: 1.0 / (0.005 * sample_rate).max(1.0),
        }
    }

    /// How many frames late the output is.
    #[must_use]
    pub fn latency(&self) -> usize {
        self.delay.len()
    }

    /// Moves the ceiling. The gain glides to it over the look-ahead, and the sound already on
    /// its way out keeps the old one, so a lower ceiling does not clip it.
    pub fn set_ceiling(&mut self, ceiling_db: f32) {
        if ceiling_db == self.ceiling_db {
            return;
        }
        let old = self.ceiling.max(if self.before.1 > 0 {
            self.before.0
        } else {
            0.0
        });
        self.ceiling_db = ceiling_db;
        self.ceiling = db_to_linear(ceiling_db.min(0.0));
        self.aim = db_to_linear(ceiling_db.min(0.0) - ESTIMATE_ERROR_DB);
        self.before = (old, self.latency());
    }

    /// The ceiling, linear.
    #[must_use]
    pub fn ceiling(&self) -> f32 {
        self.ceiling
    }

    /// The gain reduction now, in dB (0 or negative).
    #[must_use]
    pub fn gain_reduction_db(&self) -> f32 {
        20.0 * self.gain.max(1.0e-6).log10() * self.engaged
    }

    /// Processes one stereo frame. With `enabled` off it only delays (the latency stays the
    /// same, so switching it on or off does not jump).
    pub fn process(&mut self, left: f32, right: f32, enabled: bool) -> (f32, f32) {
        // How loud this frame is, between samples too, and the gain it needs.
        // The readings cover the stretch after the sample `DELAY` back; with the previous
        // ones, the stretch before it too.
        let reading = self.detectors[0]
            .next(left)
            .max(self.detectors[1].next(right));
        let peak = reading.max(self.last_reading);
        self.last_reading = reading;
        let required = if peak > self.aim {
            self.aim / peak
        } else {
            1.0
        };
        let hold = self.hold(required);
        let smooth = self.average(hold);

        // Attack is already smooth; the release depends on how long limiting has lasted.
        if smooth < self.gain {
            self.gain = smooth;
        } else {
            let release =
                self.fast_release + (self.slow_release - self.fast_release) * self.sustain;
            self.gain += (smooth - self.gain) * release;
            self.gain = self.gain.min(smooth);
        }
        let depth = ((1.0 - self.gain) * 4.0).min(1.0);
        self.sustain += (depth - self.sustain) * self.sustain_coefficient;

        let target = if enabled { 1.0 } else { 0.0 };
        if self.engaged < target {
            self.engaged = (self.engaged + self.engage_step).min(1.0);
        } else if self.engaged > target {
            self.engaged = (self.engaged - self.engage_step).max(0.0);
        }

        let mut most = self.ceiling;
        if self.before.1 > 0 {
            self.before.1 -= 1;
            most = most.max(self.before.0);
        }
        let [out_l, out_r] = self.delay[self.delay_at];
        // The detector reads `DELAY` frames back: store the input that far behind as well.
        self.delay[self.delay_at] = [left, right];
        self.delay_at = (self.delay_at + 1) % self.delay.len();
        let gain = 1.0 - self.engaged + self.engaged * self.gain;
        let (mut out_l, mut out_r) = (out_l * gain, out_r * gain);
        if enabled && self.engaged >= 1.0 {
            // The estimate is close but not exact; samples never pass the ceiling.
            out_l = out_l.clamp(-most, most);
            out_r = out_r.clamp(-most, most);
        }
        (out_l, out_r)
    }

    /// The smallest required gain of the last `window` frames (a sliding minimum).
    fn hold(&mut self, required: f32) -> f32 {
        let window = self.window;
        let index = self.required_at;
        // The value written `window` frames ago leaves now: drop it if it is the minimum.
        if self.queue_len > 0 && self.queue[self.queue_head] == index {
            self.queue_head = (self.queue_head + 1) % window;
            self.queue_len -= 1;
        }
        self.required[index] = required;
        self.required_at = (index + 1) % window;
        // Larger values behind the new one can never be the minimum again.
        while self.queue_len > 0 {
            let last = self.queue[(self.queue_head + self.queue_len - 1) % window];
            if self.required[last] >= required {
                self.queue_len -= 1;
            } else {
                break;
            }
        }
        self.queue[(self.queue_head + self.queue_len) % window] = index;
        self.queue_len += 1;
        self.required[self.queue[self.queue_head]]
    }

    /// The mean of the last `window` held gains.
    fn average(&mut self, held: f32) -> f32 {
        self.held_sum += f64::from(held) - f64::from(self.held[self.held_at]);
        self.held[self.held_at] = held;
        self.held_at = (self.held_at + 1) % self.window;
        if self.held_at == 0 {
            // Now and then, a fresh sum so rounding does not build up.
            self.held_sum = self.held.iter().map(|g| f64::from(*g)).sum();
        }
        (self.held_sum / self.window as f64) as f32
    }

    /// Forgets the audio it holds (a new program, a jump).
    pub fn reset(&mut self) {
        self.delay.fill([0.0; 2]);
        self.required.fill(1.0);
        self.queue_len = 0;
        self.held.fill(1.0);
        self.held_sum = self.window as f64;
        self.gain = 1.0;
        self.sustain = 0.0;
        self.last_reading = 0.0;
        self.before.1 = 0;
        for detector in &mut self.detectors {
            detector.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_ceiling_is_kept_once_its_sound_arrives() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let input = sine(220.0, 1.5, 24_000, 0.0);
        let mut out = Vec::new();
        for (index, sample) in input.iter().enumerate() {
            if index == 12_000 {
                limiter.set_ceiling(-6.0);
            }
            out.push(limiter.process(*sample, *sample, true).0);
        }
        let peak = |part: &[f32]| part.iter().fold(0.0_f32, |most, s| most.max(s.abs()));
        let settled = 12_000 + limiter.latency() + 1;
        assert!(peak(&out[6_000..12_000]) > db_to_linear(-1.5));
        assert!(peak(&out[settled..]) <= db_to_linear(-6.0) + 1.0e-6);
        // On the way it glides: no step bigger than the sine at its loudest makes, twice over.
        let step = std::f32::consts::TAU * 220.0 / 48_000.0;
        let jump = out
            .windows(2)
            .fold(0.0_f32, |most, w| most.max((w[1] - w[0]).abs()));
        assert!(jump < 2.0 * step, "{jump}");
    }

    fn sine(hz: f32, amplitude: f32, frames: usize, phase: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / 48_000.0 + phase).sin())
            .collect()
    }

    /// The largest true peak of a signal, from a separate estimator. (Not past its end: a
    /// signal cut off mid-wave has a peak of its own there.)
    fn true_peak(signal: &[f32]) -> f32 {
        let mut meter = TruePeak::new();
        signal.iter().map(|s| meter.next(*s)).fold(0.0, f32::max)
    }

    #[test]
    fn the_true_peak_of_a_sine_between_its_samples_is_found() {
        // A quarter of the sample rate, sampled 45 degrees off its peaks: every sample reads
        // 0.707 though the wave reaches 1.
        let wave = sine(12_000.0, 1.0, 4_800, std::f32::consts::FRAC_PI_4);
        let sample_peak = wave.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!((sample_peak - 0.707).abs() < 0.01);
        let found = true_peak(&wave);
        assert!(found > 0.97 && found < 1.05, "{found}");
    }

    /// The true peak from 32x oversampling with a 128-tap sinc: a reference that shares
    /// nothing with [`TruePeak`].
    fn reference_peak(signal: &[f32]) -> f32 {
        const HALF: isize = 64;
        let mut peak = 0.0_f64;
        for at in 0..signal.len() as isize {
            for phase in 0..32 {
                let fraction = f64::from(phase) / 32.0;
                let mut sum = 0.0_f64;
                for offset in 1 - HALF..=HALF {
                    let Some(sample) = usize::try_from(at + offset)
                        .ok()
                        .and_then(|index| signal.get(index))
                    else {
                        continue;
                    };
                    let x = offset as f64 - fraction;
                    let sinc = if x.abs() < 1.0e-9 {
                        1.0
                    } else {
                        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                    };
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * x / HALF as f64).cos();
                    sum += f64::from(*sample) * sinc * window;
                }
                peak = peak.max(sum.abs());
            }
        }
        peak as f32
    }

    /// Bursts of tones up to 18 kHz at odd phases: sharp peaks between the samples.
    fn bursts(frames: usize, level: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let tones: f32 = [
                    (3_100.0, 0.4),
                    (7_919.0, 1.1),
                    (12_401.0, 2.3),
                    (17_783.0, 0.7),
                ]
                .iter()
                .map(|(hz, phase)| (std::f32::consts::TAU * hz * t + phase).sin())
                .sum();
                let swell = (std::f32::consts::PI * (i % 480) as f32 / 480.0).sin();
                level * tones * swell / 4.0
            })
            .collect()
    }

    #[test]
    fn the_estimate_agrees_with_a_long_filter() {
        let wave = bursts(2_400, 1.0);
        let error = 20.0 * (true_peak(&wave) / reference_peak(&wave)).log10();
        assert!(error.abs() < ESTIMATE_ERROR_DB, "{error} dB");
        // A steady level reads as it is.
        let mut meter = TruePeak::new();
        let level = (0..100).map(|_| meter.next(0.5)).last().unwrap_or(0.0);
        assert!((level - 0.5).abs() < 1.0e-5, "{level}");
    }

    #[test]
    fn another_meter_finds_the_ceiling_kept() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let out: Vec<f32> = bursts(4_800, 4.0)
            .iter()
            .map(|s| limiter.process(*s, *s, true).0)
            .collect();
        let found = 20.0 * reference_peak(&out).log10();
        assert!(found <= -0.95 && found > -1.5, "{found} dBTP");
    }

    #[test]
    fn quiet_audio_passes_unchanged_but_late() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let wave = sine(440.0, 0.5, 4_800, 0.0);
        let out: Vec<f32> = wave
            .iter()
            .map(|s| limiter.process(*s, *s, true).0)
            .collect();
        let late = limiter.latency();
        for (index, sample) in wave[..wave.len() - late].iter().enumerate() {
            assert!((out[index + late] - sample).abs() < 1.0e-6);
        }
    }

    #[test]
    fn loud_audio_stays_under_the_ceiling_between_samples_too() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let ceiling = db_to_linear(-1.0);
        // A burst 12 dB over, then a sine that peaks between samples.
        let mut input = sine(100.0, 4.0, 9_600, 0.0);
        input.extend(sine(11_000.0, 2.0, 9_600, 0.3));
        let mut left = Vec::new();
        let mut right = Vec::new();
        for (index, sample) in input.iter().enumerate() {
            let (l, r) = limiter.process(*sample, if index % 2 == 0 { 0.0 } else { *sample }, true);
            left.push(l);
            right.push(r);
        }
        for channel in [&left, &right] {
            assert!(channel.iter().all(|s| s.abs() <= ceiling + 1.0e-6));
            // Between samples, at most a tenth of a dB over.
            assert!(
                true_peak(channel) <= ceiling * db_to_linear(0.1),
                "{}",
                true_peak(channel)
            );
        }
    }

    #[test]
    fn a_steady_loud_tone_gets_a_steady_gain() {
        // A wobbling gain would be distortion. The hold's minimum must not slip.
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let wave = sine(1_000.0, 2.0, 96_000, 0.0);
        let mut gains = Vec::new();
        for sample in &wave {
            limiter.process(*sample, *sample, true);
            gains.push(limiter.gain);
        }
        let settled = &gains[48_000..];
        let low = settled.iter().copied().fold(1.0, f32::min);
        let high = settled.iter().copied().fold(0.0, f32::max);
        assert!(high - low < 0.002, "{low}..{high}");
    }

    #[test]
    fn a_peak_is_met_by_a_smooth_dip_not_a_clip() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        // One loud click in silence-level tone: the gain goes down gradually before it.
        let mut input = sine(200.0, 0.3, 4_800, 0.0);
        input[2_400] = 3.0;
        let mut gains = Vec::new();
        for sample in &input {
            limiter.process(*sample, *sample, true);
            gains.push(limiter.gain);
        }
        let steps = gains
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        // The gain falls to a tenth over the 72-frame look-ahead: about 1/72 of the way per
        // frame, never in one jump.
        assert!(steps < 0.02, "{steps}");
        assert!(gains.iter().copied().fold(1.0, f32::min) < 0.3);
    }

    #[test]
    fn release_is_quicker_after_a_short_burst_than_after_sustained_limiting() {
        let recovery = |loud_frames: usize| {
            let mut limiter = Limiter::new(48_000.0, -1.0);
            for sample in sine(100.0, 2.0, loud_frames, 0.0) {
                limiter.process(sample, sample, true);
            }
            let mut frames = 0;
            for sample in sine(100.0, 0.1, 96_000, 0.0) {
                limiter.process(sample, sample, true);
                frames += 1;
                if limiter.gain > 0.9 {
                    break;
                }
            }
            frames
        };
        let short = recovery(960);
        let long = recovery(96_000);
        assert!(short * 2 < long, "short {short}, long {long}");
    }

    #[test]
    fn switching_it_on_or_off_glides() {
        let mut limiter = Limiter::new(48_000.0, -1.0);
        let wave = sine(100.0, 2.0, 9_600, 0.0);
        let mut out = Vec::new();
        for (index, sample) in wave.iter().enumerate() {
            out.push(limiter.process(*sample, *sample, index < 4_800).0);
        }
        let steps = out
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        // A 100 Hz wave at 2.0 moves at most 0.027 per sample.
        assert!(steps < 0.035, "{steps}");
    }
}
