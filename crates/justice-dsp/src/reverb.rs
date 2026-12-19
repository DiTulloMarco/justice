//! A stereo reverb after Schroeder and Moorer ("Freeverb"): eight damped comb filters in
//! parallel, then four all-passes, per channel, the right channel's lines slightly longer.

/// Comb and all-pass lengths at 44.1 kHz.
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
/// How much longer the right channel's lines are.
const SPREAD: usize = 23;
/// Longest pre-delay, ms.
const MAX_PREDELAY_MS: f32 = 200.0;

#[derive(Clone, Debug)]
struct Comb {
    buffer: Vec<f32>,
    index: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; len.max(1)],
            index: 0,
            store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buffer[self.index];
        self.store = crate::math::flush_denormal(out * (1.0 - damp) + self.store * damp);
        self.buffer[self.index] = input + self.store * feedback;
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

#[derive(Clone, Debug)]
struct AllPass {
    buffer: Vec<f32>,
    index: usize,
}

impl AllPass {
    fn new(len: usize) -> Self {
        Self {
            buffer: vec![0.0; len.max(1)],
            index: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.buffer[self.index];
        let out = delayed - input;
        self.buffer[self.index] = crate::math::flush_denormal(input + delayed * 0.5);
        self.index = (self.index + 1) % self.buffer.len();
        out
    }
}

/// Reverb lines and settings.
#[derive(Clone, Debug)]
pub struct Reverb {
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<AllPass>; 2],
    predelay: Vec<f32>,
    predelay_write: usize,
    predelay_frames: usize,
    sample_rate: f32,
    /// Size and damping, gliding.
    feedback: crate::smooth::Smoothed,
    damp: crate::smooth::Smoothed,
    mix: crate::smooth::Smoothed,
}

impl Reverb {
    /// A reverb at `sample_rate` (allocates its lines).
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let scale = sample_rate / 44_100.0;
        let len = |n: usize| (n as f32 * scale).round() as usize;
        let side = |extra: usize| {
            (
                COMBS.iter().map(|n| Comb::new(len(n + extra))).collect(),
                ALLPASSES
                    .iter()
                    .map(|n| AllPass::new(len(n + extra)))
                    .collect(),
            )
        };
        let (combs_l, all_l) = side(0);
        let (combs_r, all_r) = side(SPREAD);
        Self {
            combs: [combs_l, combs_r],
            allpasses: [all_l, all_r],
            predelay: vec![0.0; (MAX_PREDELAY_MS * 0.001 * sample_rate) as usize + 1],
            predelay_write: 0,
            predelay_frames: 0,
            sample_rate,
            feedback: crate::smooth::Smoothed::new(sample_rate),
            damp: crate::smooth::Smoothed::new(sample_rate),
            mix: crate::smooth::Smoothed::new(sample_rate),
        }
    }

    /// Sets size and damping (0..1), pre-delay (ms) and wet mix (0..1).
    pub fn set(&mut self, size: f32, damping: f32, predelay_ms: f32, mix: f32) {
        self.feedback.set(0.7 + size.clamp(0.0, 1.0) * 0.28);
        self.damp.set(damping.clamp(0.0, 1.0) * 0.4);
        self.predelay_frames =
            ((predelay_ms.clamp(0.0, MAX_PREDELAY_MS) * 0.001 * self.sample_rate) as usize)
                .min(self.predelay.len() - 1);
        self.mix.set(mix.clamp(0.0, 1.0));
    }

    /// Processes one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let len = self.predelay.len();
        self.predelay[self.predelay_write] = (left + right) * 0.5;
        let read = (self.predelay_write + len - self.predelay_frames) % len;
        let input = self.predelay[read] * 0.03;
        self.predelay_write = (self.predelay_write + 1) % len;

        let (feedback, damp) = (self.feedback.tick(), self.damp.tick());
        let mut wet = [0.0_f32; 2];
        for (channel, out) in wet.iter_mut().enumerate() {
            let mut sum = 0.0;
            for comb in &mut self.combs[channel] {
                sum += comb.process(input, feedback, damp);
            }
            for allpass in &mut self.allpasses[channel] {
                sum = allpass.process(sum);
            }
            *out = sum;
        }
        // Equal-power dry/wet.
        let mix = self.mix.tick();
        let dry = (1.0 - mix * mix).sqrt().max(1.0 - mix);
        (left * dry + wet[0] * mix, right * dry + wet[1] * mix)
    }

    /// Clears the lines.
    pub fn reset(&mut self) {
        for comb in self.combs.iter_mut().flatten() {
            comb.buffer.fill(0.0);
            comb.store = 0.0;
        }
        for allpass in self.allpasses.iter_mut().flatten() {
            allpass.buffer.fill(0.0);
        }
        self.predelay.fill(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_and_damping_glide() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set(0.0, 0.0, 0.0, 0.5);
        reverb.process(0.0, 0.0);
        reverb.set(1.0, 1.0, 0.0, 0.5);
        reverb.process(0.0, 0.0);
        assert!(reverb.feedback.value() < 0.71 && reverb.damp.value() < 0.01);
        for _ in 0..4_800 {
            reverb.process(0.0, 0.0);
        }
        assert!((reverb.feedback.value() - 0.98).abs() < 1e-3);
        assert!((reverb.damp.value() - 0.4).abs() < 1e-3);
    }

    #[test]
    fn an_impulse_leaves_a_decaying_tail_in_both_channels() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set(0.6, 0.4, 0.0, 1.0);
        let mut out = Vec::new();
        for n in 0..96_000 {
            let x = if n == 0 { 1.0 } else { 0.0 };
            out.push(reverb.process(x, x));
        }
        let energy = |range: std::ops::Range<usize>, ch: usize| -> f32 {
            out[range]
                .iter()
                .map(|f| if ch == 0 { f.0 * f.0 } else { f.1 * f.1 })
                .sum()
        };
        let early = energy(2_000..12_000, 0);
        let late = energy(60_000..70_000, 0);
        assert!(early > 1.0e-4, "{early}");
        assert!(late < early * 0.1, "{late} vs {early}");
        assert!(energy(2_000..12_000, 1) > 1.0e-4);
        assert!(out.iter().all(|f| f.0.is_finite() && f.1.is_finite()));
        // The two sides differ: the reverb is wide.
        assert!(out[5_000].0 != out[5_000].1);
    }
}
