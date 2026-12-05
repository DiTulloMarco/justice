//! Band-limited oscillators.
//!
//! Saw and square waves use polyBLEP correction to reduce aliasing. The implementation is
//! intentionally simple and deterministic: no random phase, no drift, no hidden state.

use std::f32::consts::TAU;

/// The waveform produced by an [`Oscillator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    /// Sine wave.
    Sine,
    /// Sawtooth wave.
    Saw,
    /// Square wave.
    Square,
    /// Triangle wave.
    Triangle,
}

/// A phase-accumulating oscillator.
#[derive(Clone, Debug)]
pub struct Oscillator {
    sample_rate: f32,
    phase: f32,
    frequency: f32,
    waveform: Waveform,
    pulse_width: f32,
}

impl Oscillator {
    /// Creates a silent oscillator at the given sample rate.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(1.0),
            phase: 0.0,
            frequency: 0.0,
            waveform: Waveform::Sine,
            pulse_width: 0.5,
        }
    }

    /// Updates the sample rate. Phase is preserved.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
    }

    /// Sets the frequency in hertz, clamped below Nyquist.
    pub fn set_frequency(&mut self, hz: f32) {
        self.frequency = hz.clamp(0.0, self.sample_rate * 0.5);
    }

    /// Returns the current frequency in hertz.
    #[must_use]
    pub fn frequency(&self) -> f32 {
        self.frequency
    }

    /// Selects the waveform.
    pub fn set_waveform(&mut self, waveform: Waveform) {
        self.waveform = waveform;
    }

    /// Sets the square-wave pulse width, clamped to 0.05..=0.95.
    pub fn set_pulse_width(&mut self, pulse_width: f32) {
        self.pulse_width = pulse_width.clamp(0.05, 0.95);
    }

    /// Resets the phase to zero.
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// Produces the next sample and advances the phase.
    pub fn next_sample(&mut self) -> f32 {
        if self.frequency <= 0.0 {
            return 0.0;
        }

        let dt = self.frequency / self.sample_rate;
        let phase = self.phase;

        let sample = match self.waveform {
            Waveform::Sine => (TAU * phase).sin(),
            Waveform::Saw => 2.0 * phase - 1.0 - poly_blep(phase, dt),
            Waveform::Square => {
                let pulse_width = self.pulse_width;
                let mut sample = if phase < pulse_width { 1.0 } else { -1.0 };
                sample += poly_blep(phase, dt);
                let falling = (phase - pulse_width + 1.0).fract();
                sample -= poly_blep(falling, dt);
                sample
            }
            Waveform::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
        };

        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }

        sample
    }
}

/// PolyBLEP correction around a discontinuity.
#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 || dt >= 1.0 {
        return 0.0;
    }
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_positive_zero_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count()
    }

    #[test]
    fn sine_frequency_is_correct() {
        let mut oscillator = Oscillator::new(48_000.0);
        oscillator.set_frequency(440.0);
        oscillator.set_waveform(Waveform::Sine);
        let samples: Vec<f32> = (0..48_000).map(|_| oscillator.next_sample()).collect();
        let crossings = count_positive_zero_crossings(&samples);
        assert!(
            (crossings as i32 - 440).abs() <= 1,
            "expected ~440 crossings, got {crossings}"
        );
    }

    #[test]
    fn saw_frequency_is_correct() {
        let mut oscillator = Oscillator::new(48_000.0);
        oscillator.set_frequency(220.0);
        oscillator.set_waveform(Waveform::Saw);
        let samples: Vec<f32> = (0..48_000).map(|_| oscillator.next_sample()).collect();
        let crossings = count_positive_zero_crossings(&samples);
        assert!(
            (crossings as i32 - 220).abs() <= 1,
            "expected ~220 crossings, got {crossings}"
        );
    }

    #[test]
    fn output_is_bounded() {
        for waveform in [
            Waveform::Sine,
            Waveform::Saw,
            Waveform::Square,
            Waveform::Triangle,
        ] {
            let mut oscillator = Oscillator::new(48_000.0);
            oscillator.set_frequency(1_000.0);
            oscillator.set_waveform(waveform);
            for _ in 0..10_000 {
                let sample = oscillator.next_sample();
                assert!(sample.is_finite());
                assert!(sample.abs() <= 1.5, "{waveform:?} produced {sample}");
            }
        }
    }

    #[test]
    fn silence_when_frequency_is_zero() {
        let mut oscillator = Oscillator::new(48_000.0);
        oscillator.set_waveform(Waveform::Saw);
        for _ in 0..100 {
            assert!(oscillator.next_sample().abs() < 1.0e-6);
        }
    }

    #[test]
    fn poly_blep_is_zero_away_from_discontinuity() {
        assert_eq!(poly_blep(0.5, 0.01), 0.0);
        assert_eq!(poly_blep(0.5, 0.0), 0.0);
        assert!(poly_blep(0.0, 0.01) < 0.0);
        assert!(poly_blep(0.999, 0.01) > 0.0);
    }
}
