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

/// Interpolation phases of the true-peak estimate (4x oversampling, as BS.1770 asks).
const PHASES: usize = 4;
/// Taps per phase of the interpolation filter.
const TAPS: usize = 12;

/// An estimate of the peaks between samples, from 4x oversampling with a windowed-sinc
/// filter. Its readings are [`TruePeak::DELAY`] samples behind its input.
#[derive(Clone, Debug)]
pub struct TruePeak {
    history: [f32; TAPS],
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
                // A Hann window over the filter's span.
                let span = TAPS as f32 + 1.0;
                let window = 0.5
                    + 0.5 * (std::f32::consts::TAU * (x - 0.5 + 0.5 / PHASES as f32) / span).cos();
                *coefficient = sinc * window;
            }
        }
        Self {
            history: [0.0; TAPS],
            at: 0,
            coefficients,
        }
    }

    /// Takes the next sample; returns the largest magnitude around the sample
    /// [`TruePeak::DELAY`] steps back, between it and the one after it.
    pub fn next(&mut self, input: f32) -> f32 {
        self.at = (self.at + TAPS - 1) % TAPS;
        self.history[self.at] = input;
        let mut peak = 0.0_f32;
        for row in &self.coefficients {
            let mut sum = 0.0;
            for (tap, coefficient) in row.iter().enumerate() {
                sum += self.history[(self.at + tap) % TAPS] * coefficient;
            }
            peak = peak.max(sum.abs());
        }
        peak.max(self.history[(self.at + Self::DELAY) % TAPS].abs())
    }

    /// Forgets what it heard.
    pub fn reset(&mut self) {
        self.history = [0.0; TAPS];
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
        let required = if peak > self.ceiling {
            self.ceiling / peak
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

        let [out_l, out_r] = self.delay[self.delay_at];
        // The detector reads `DELAY` frames back: store the input that far behind as well.
        self.delay[self.delay_at] = [left, right];
        self.delay_at = (self.delay_at + 1) % self.delay.len();
        let gain = 1.0 - self.engaged + self.engaged * self.gain;
        let (mut out_l, mut out_r) = (out_l * gain, out_r * gain);
        if enabled && self.engaged >= 1.0 {
            // The estimate is close but not exact; samples never pass the ceiling.
            out_l = out_l.clamp(-self.ceiling, self.ceiling);
            out_r = out_r.clamp(-self.ceiling, self.ceiling);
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
        for detector in &mut self.detectors {
            detector.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
