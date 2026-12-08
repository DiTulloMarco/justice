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
    /// Phase increment per sample, `frequency / sample_rate`, at most 0.5.
    dt: f32,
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
            dt: 0.0,
            waveform: Waveform::Sine,
            pulse_width: 0.5,
        }
    }

    /// Updates the sample rate. Phase is preserved.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
        self.set_frequency(self.frequency);
    }

    /// Sets the frequency in hertz, clamped below Nyquist.
    pub fn set_frequency(&mut self, hz: f32) {
        self.frequency = hz.clamp(0.0, self.sample_rate * 0.5);
        self.dt = self.frequency / self.sample_rate;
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
        let mut sample = [0.0];
        self.render(&mut sample);
        sample[0]
    }

    /// Writes the next `out.len()` samples, advancing the phase. The waveform is chosen once
    /// per call and the phase wraps by subtraction: this loop runs for every voice of every
    /// track, so it avoids per-sample branches on the waveform, divisions and `floor`.
    pub fn render(&mut self, out: &mut [f32]) {
        let dt = self.dt;
        if dt <= 0.0 {
            out.fill(0.0);
            return;
        }
        let mut phase = self.phase;
        let advance = |phase: &mut f32| {
            *phase += dt;
            // dt <= 0.5, so one subtraction always brings the phase back into 0..1.
            if *phase >= 1.0 {
                *phase -= 1.0;
            }
        };
        match self.waveform {
            Waveform::Sine => {
                for sample in out.iter_mut() {
                    *sample = (TAU * phase).sin();
                    advance(&mut phase);
                }
            }
            Waveform::Saw => {
                for sample in out.iter_mut() {
                    *sample = 2.0 * phase - 1.0 - poly_blep(phase, dt);
                    advance(&mut phase);
                }
            }
            Waveform::Square => {
                let width = self.pulse_width;
                for sample in out.iter_mut() {
                    let mut value = if phase < width { 1.0 } else { -1.0 };
                    value += poly_blep(phase, dt);
                    let mut falling = phase - width;
                    if falling < 0.0 {
                        falling += 1.0;
                    }
                    value -= poly_blep(falling, dt);
                    *sample = value;
                    advance(&mut phase);
                }
            }
            Waveform::Triangle => {
                for sample in out.iter_mut() {
                    *sample = 1.0 - 4.0 * (phase - 0.5).abs();
                    advance(&mut phase);
                }
            }
        }
        self.phase = phase;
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
    fn render_matches_next_sample_for_every_waveform() {
        for waveform in [
            Waveform::Sine,
            Waveform::Saw,
            Waveform::Square,
            Waveform::Triangle,
        ] {
            let mut a = Oscillator::new(48_000.0);
            let mut b = Oscillator::new(48_000.0);
            for osc in [&mut a, &mut b] {
                osc.set_waveform(waveform);
                osc.set_pulse_width(0.3);
                osc.set_frequency(2_345.0);
            }
            let mut block = [0.0; 64];
            for _ in 0..50 {
                a.render(&mut block);
                for value in block {
                    assert_eq!(value, b.next_sample(), "{waveform:?}");
                }
            }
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
