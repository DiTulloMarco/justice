//! A spectrum of the latest samples, for drawing: a Hann-windowed FFT. Not for the audio
//! thread; it is built once and reused, and measuring does not allocate.

use std::f32::consts::{PI, TAU};

/// Samples a spectrum is measured over (85 ms at 48 kHz), and its bins, evenly spaced from
/// 0 Hz to just under half the sample rate.
pub const SIZE: usize = 4_096;
pub const BINS: usize = SIZE / 2;

/// What silence reads as, dB.
pub const FLOOR_DB: f32 = -140.0;

#[derive(Clone, Debug)]
pub struct Spectrum {
    window: Box<[f32]>,
    /// `cos` and `sin` of each step around half a turn.
    twiddles: Box<[(f32, f32)]>,
    re: Box<[f32]>,
    im: Box<[f32]>,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self::new()
    }
}

impl Spectrum {
    #[must_use]
    pub fn new() -> Self {
        Self {
            window: (0..SIZE)
                .map(|n| 0.5 - 0.5 * (TAU * n as f32 / SIZE as f32).cos())
                .collect(),
            twiddles: (0..SIZE / 2)
                .map(|k| {
                    let angle = -PI * k as f32 / (SIZE / 2) as f32;
                    (angle.cos(), angle.sin())
                })
                .collect(),
            re: vec![0.0; SIZE].into(),
            im: vec![0.0; SIZE].into(),
        }
    }

    /// Each bin's level in dB of the last [`SIZE`] of `samples`: 0 for a full-scale sine.
    /// Fewer samples count as silence before them.
    pub fn measure(&mut self, samples: &[f32], bins: &mut [f32; BINS]) {
        let samples = &samples[samples.len().saturating_sub(SIZE)..];
        let silent = SIZE - samples.len();
        let bits = SIZE.trailing_zeros();
        self.im.fill(0.0);
        for n in 0..SIZE {
            let sample = if n < silent { 0.0 } else { samples[n - silent] };
            let to = n.reverse_bits() >> (usize::BITS - bits);
            self.re[to] = sample * self.window[n];
        }
        let mut half = 1;
        while half < SIZE {
            let stride = SIZE / (2 * half);
            for start in (0..SIZE).step_by(2 * half) {
                for k in 0..half {
                    let (cos, sin) = self.twiddles[k * stride];
                    let (a, b) = (start + k, start + k + half);
                    let re = self.re[b] * cos - self.im[b] * sin;
                    let im = self.re[b] * sin + self.im[b] * cos;
                    (self.re[b], self.im[b]) = (self.re[a] - re, self.im[a] - im);
                    self.re[a] += re;
                    self.im[a] += im;
                }
            }
            half *= 2;
        }
        // A full-scale sine's bin holds half its amplitude times the window's sum (SIZE / 2).
        let scale = 4.0 / SIZE as f32;
        for (k, bin) in bins.iter_mut().enumerate() {
            let level = self.re[k].hypot(self.im[k]) * scale;
            *bin = if level.is_finite() && level > 0.0 {
                (20.0 * level.log10()).max(FLOOR_DB)
            } else {
                FLOOR_DB
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_reads_its_level_at_its_bin() {
        let mut spectrum = Spectrum::new();
        let mut bins = [0.0; BINS];
        for (bin, level) in [(3, 1.0), (100, 0.5), (1_900, 0.01)] {
            let samples: Vec<f32> = (0..SIZE + 500)
                .map(|n| (TAU * ((bin * n) % SIZE) as f32 / SIZE as f32).sin() * level)
                .collect();
            spectrum.measure(&samples, &mut bins);
            let wanted = 20.0 * level.log10();
            assert!((bins[bin] - wanted).abs() < 0.1, "bin {bin}: {}", bins[bin]);
            // Two bins away and further there is nothing but rounding.
            for (k, db) in bins.iter().enumerate() {
                assert!(k.abs_diff(bin) < 2 || *db < wanted - 80.0, "bin {k}: {db}");
            }
        }
    }

    #[test]
    fn silence_and_short_input_are_quiet() {
        let mut spectrum = Spectrum::new();
        let mut bins = [0.0; BINS];
        spectrum.measure(&[], &mut bins);
        assert!(bins.iter().all(|db| *db == FLOOR_DB));
    }
}
