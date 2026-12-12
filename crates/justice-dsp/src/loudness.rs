//! Loudness as ITU-R BS.1770 / EBU R128 measure it: momentary (400 ms), short-term (3 s) and
//! integrated (the whole run, gated) LUFS, plus RMS and true peak.
//!
//! Everything is computed on the fly from 100 ms slices, without allocating: the integrated
//! value keeps a histogram of block loudness (0.1 LU steps), not the blocks themselves.

use crate::limiter::TruePeak;

/// Slices per 400 ms block.
const BLOCK_SLICES: usize = 4;
/// Slices per 3 s short-term window.
const SHORT_SLICES: usize = 30;
/// Histogram range for the integrated loudness.
const LOWEST: f32 = -70.0;
const HIGHEST: f32 = 10.0;
const STEP: f32 = 0.1;
const BINS: usize = ((HIGHEST - LOWEST) / STEP) as usize;

/// What a [`Loudness`] meter reads now. Loudness is `-inf` until there is enough audio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// LUFS over the last 400 ms.
    pub momentary: f32,
    /// LUFS over the last 3 s.
    pub short_term: f32,
    /// Gated LUFS since the last reset.
    pub integrated: f32,
    /// RMS over the last 400 ms, dBFS (both channels).
    pub rms_db: f32,
    /// The highest true peak since the last reset, dBTP.
    pub true_peak_db: f32,
}

/// One K-weighting stage (a biquad, direct form I).
#[derive(Clone, Copy, Debug, Default)]
struct Stage {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Stage {
    fn run(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [output, self.y[0]];
        output
    }
}

/// The K-weighting filter: a high shelf (the head's effect) and a high pass.
fn k_weighting(sample_rate: f64) -> [Stage; 2] {
    // The BS.1770 filters, worked out for any rate (the standard lists 48 kHz only).
    let shelf = {
        let (f0, gain_db, q) = (
            1_681.974_450_955_533,
            3.999_843_853_973_347,
            0.707_175_236_955_419_6,
        );
        let k = (std::f64::consts::PI * f0 / sample_rate).tan();
        let vh = 10.0_f64.powf(gain_db / 20.0);
        let vb = vh.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Stage {
            b: [
                (vh + vb * k / q + k * k) / a0,
                2.0 * (k * k - vh) / a0,
                (vh - vb * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            ..Stage::default()
        }
    };
    let high_pass = {
        let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
        let k = (std::f64::consts::PI * f0 / sample_rate).tan();
        let a0 = 1.0 + k / q + k * k;
        Stage {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            ..Stage::default()
        }
    };
    [shelf, high_pass]
}

fn lufs(mean_square: f64) -> f32 {
    if mean_square <= 0.0 {
        f32::NEG_INFINITY
    } else {
        (-0.691 + 10.0 * mean_square.log10()) as f32
    }
}

/// A stereo loudness meter.
#[derive(Clone, Debug)]
pub struct Loudness {
    filters: [[Stage; 2]; 2],
    peaks: [TruePeak; 2],
    slice_frames: usize,
    /// The slice being filled: frames so far, K-weighted and plain sums of squares.
    filled: usize,
    weighted: f64,
    plain: f64,
    /// The last 30 slices' sums (K-weighted, plain), newest at `newest`.
    slices: [(f64, f64); SHORT_SLICES],
    newest: usize,
    count: usize,
    /// Blocks so far by loudness, for the gated integration: count and summed mean square.
    histogram: Box<[(u32, f64); BINS]>,
    true_peak: f32,
    reading: Reading,
}

impl Loudness {
    /// A meter at `sample_rate`, reading silence.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let rate = f64::from(sample_rate);
        Self {
            filters: [k_weighting(rate), k_weighting(rate)],
            peaks: [TruePeak::new(), TruePeak::new()],
            slice_frames: ((rate / 10.0).round() as usize).max(1),
            filled: 0,
            weighted: 0.0,
            plain: 0.0,
            slices: [(0.0, 0.0); SHORT_SLICES],
            newest: 0,
            count: 0,
            histogram: Box::new([(0, 0.0); BINS]),
            true_peak: 0.0,
            reading: SILENT,
        }
    }

    /// Measures one stereo frame.
    pub fn process(&mut self, left: f32, right: f32) {
        let mut weighted = 0.0;
        for (channel, sample) in [left, right].into_iter().enumerate() {
            let [shelf, high_pass] = &mut self.filters[channel];
            let k = high_pass.run(shelf.run(f64::from(sample)));
            weighted += k * k;
            self.true_peak = self.true_peak.max(self.peaks[channel].next(sample));
        }
        self.weighted += weighted;
        self.plain += f64::from(left) * f64::from(left) + f64::from(right) * f64::from(right);
        self.filled += 1;
        if self.filled == self.slice_frames {
            self.finish_slice();
        }
    }

    fn finish_slice(&mut self) {
        self.newest = (self.newest + 1) % SHORT_SLICES;
        self.slices[self.newest] = (self.weighted, self.plain);
        self.count = (self.count + 1).min(SHORT_SLICES);
        self.weighted = 0.0;
        self.plain = 0.0;
        self.filled = 0;

        let frames = self.slice_frames as f64;
        let sum = |slices: usize| {
            (0..slices).fold((0.0, 0.0), |(w, p), back| {
                let (sw, sp) = self.slices[(self.newest + SHORT_SLICES - back) % SHORT_SLICES];
                (w + sw, p + sp)
            })
        };
        if self.count >= BLOCK_SLICES {
            let (weighted, plain) = sum(BLOCK_SLICES);
            let block = weighted / (frames * BLOCK_SLICES as f64);
            self.reading.momentary = lufs(block);
            let rms = plain / (frames * BLOCK_SLICES as f64 * 2.0);
            self.reading.rms_db = if rms > 0.0 {
                (10.0 * rms.log10()) as f32
            } else {
                f32::NEG_INFINITY
            };
            // Every 100 ms a new 400 ms block (75 % overlap) joins the integration.
            let loudness = self.reading.momentary;
            if loudness > LOWEST {
                let bin = (((loudness - LOWEST) / STEP) as usize).min(BINS - 1);
                self.histogram[bin].0 += 1;
                self.histogram[bin].1 += block;
            }
            self.reading.integrated = self.integrated();
        }
        if self.count >= SHORT_SLICES {
            let (weighted, _) = sum(SHORT_SLICES);
            self.reading.short_term = lufs(weighted / (frames * SHORT_SLICES as f64));
        }
        self.reading.true_peak_db = if self.true_peak > 0.0 {
            20.0 * self.true_peak.log10()
        } else {
            f32::NEG_INFINITY
        };
    }

    /// The gated mean: blocks over -70 LUFS, then those within 10 LU of their mean.
    fn integrated(&self) -> f32 {
        let mean = |from: usize| {
            let (count, sum) = self.histogram[from..]
                .iter()
                .fold((0_u64, 0.0), |(c, s), (bc, bs)| {
                    (c + u64::from(*bc), s + bs)
                });
            (count > 0).then(|| sum / count as f64)
        };
        let Some(ungated) = mean(0) else {
            return f32::NEG_INFINITY;
        };
        let gate = lufs(ungated) - 10.0;
        let from = (((gate - LOWEST) / STEP).ceil().max(0.0) as usize).min(BINS);
        mean(from).map_or(f32::NEG_INFINITY, lufs)
    }

    /// What it reads now (updated every 100 ms).
    #[must_use]
    pub fn reading(&self) -> Reading {
        self.reading
    }

    /// Starts over: every reading forgets the past (allocation-free).
    pub fn reset(&mut self) {
        for channel in &mut self.filters {
            for stage in channel {
                stage.x = [0.0; 2];
                stage.y = [0.0; 2];
            }
        }
        for peak in &mut self.peaks {
            peak.reset();
        }
        self.filled = 0;
        self.weighted = 0.0;
        self.plain = 0.0;
        self.slices = [(0.0, 0.0); SHORT_SLICES];
        self.count = 0;
        self.histogram.fill((0, 0.0));
        self.true_peak = 0.0;
        self.reading = SILENT;
    }
}

const SILENT: Reading = Reading {
    momentary: f32::NEG_INFINITY,
    short_term: f32::NEG_INFINITY,
    integrated: f32::NEG_INFINITY,
    rms_db: f32::NEG_INFINITY,
    true_peak_db: f32::NEG_INFINITY,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(meter: &mut Loudness, hz: f32, db: f32, seconds: f32) {
        let amplitude = 10.0_f32.powf(db / 20.0);
        let frames = (seconds * 48_000.0) as usize;
        for i in 0..frames {
            let s = amplitude * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin();
            meter.process(s, s);
        }
    }

    #[test]
    fn a_1khz_tone_reads_as_the_standard_says() {
        // EBU Tech 3341, test 1: a stereo 1 kHz sine peaking at -23 dBFS reads -23.0 LUFS
        // (+- 0.1); at -20 dBFS, -20.0. Its RMS is 3 dB under its peak.
        let mut meter = Loudness::new(48_000.0);
        tone(&mut meter, 1_000.0, -20.0, 5.0);
        let reading = meter.reading();
        for value in [reading.momentary, reading.short_term, reading.integrated] {
            assert!((value - -20.0).abs() < 0.1, "{reading:?}");
        }
        assert!((reading.rms_db - -23.01).abs() < 0.05, "{reading:?}");
        assert!((reading.true_peak_db - -20.0).abs() < 0.1, "{reading:?}");
    }

    #[test]
    fn silence_and_quiet_passages_are_gated_out_of_the_integrated_loudness() {
        let mut meter = Loudness::new(48_000.0);
        tone(&mut meter, 1_000.0, -20.0, 10.0);
        // Ten seconds of near-silence, then a passage 30 dB down: both below the gates.
        tone(&mut meter, 1_000.0, -90.0, 10.0);
        tone(&mut meter, 1_000.0, -50.0, 10.0);
        let integrated = meter.reading().integrated;
        assert!((integrated - -20.0).abs() < 0.2, "{integrated}");
        assert!((meter.reading().momentary - -50.0).abs() < 0.2);
    }

    #[test]
    fn reset_starts_over() {
        let mut meter = Loudness::new(48_000.0);
        tone(&mut meter, 1_000.0, -10.0, 2.0);
        meter.reset();
        assert!(meter.reading().integrated.is_infinite());
        tone(&mut meter, 1_000.0, -30.0, 2.0);
        assert!((meter.reading().integrated - -30.0).abs() < 0.2);
        assert!((meter.reading().true_peak_db - -30.0).abs() < 0.1);
    }
}
