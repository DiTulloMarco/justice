//! A stereo echo with feedback and optional ping-pong.

/// Longest echo, in seconds. The buffer is allocated for it up front.
pub const MAX_DELAY_SECONDS: f32 = 2.0;

/// Delay lines and settings.
#[derive(Clone, Debug)]
pub struct Delay {
    sample_rate: f32,
    left: Vec<f32>,
    right: Vec<f32>,
    write: usize,
    /// Current and wanted delay, in frames: time changes glide, so they do not click.
    frames: f32,
    target: f32,
    feedback: crate::smooth::Smoothed,
    mix: crate::smooth::Smoothed,
    ping_pong: bool,
    /// Low-pass state in the feedback path, per channel: echoes darken as they repeat.
    tone: [f32; 2],
}

impl Delay {
    /// A delay at `sample_rate` (allocates its lines).
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let size = (sample_rate * MAX_DELAY_SECONDS) as usize + 2;
        Self {
            sample_rate,
            left: vec![0.0; size],
            right: vec![0.0; size],
            write: 0,
            frames: 1.0,
            target: 1.0,
            feedback: crate::smooth::Smoothed::new(sample_rate),
            mix: crate::smooth::Smoothed::new(sample_rate),
            ping_pong: false,
            tone: [0.0; 2],
        }
    }

    /// Sets the time (ms), feedback (0..1), wet mix (0..1) and ping-pong.
    pub fn set(&mut self, time_ms: f32, feedback: f32, mix: f32, ping_pong: bool) {
        let max = (self.left.len() - 2) as f32;
        self.target = (time_ms * 0.001 * self.sample_rate).clamp(1.0, max);
        if self.ping_pong != ping_pong {
            self.ping_pong = ping_pong;
        }
        self.feedback.set(feedback.clamp(0.0, 0.98));
        self.mix.set(mix.clamp(0.0, 1.0));
    }

    /// Jumps to the wanted time at once (a new delay, not a change).
    pub fn settle(&mut self) {
        self.frames = self.target;
    }

    fn read(line: &[f32], write: usize, frames: f32) -> f32 {
        let len = line.len();
        let position = write as f32 + len as f32 - frames;
        let index = position.floor();
        let frac = position - index;
        let a = line[index as usize % len];
        let b = line[(index as usize + 1) % len];
        a + (b - a) * frac
    }

    /// Processes one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        self.frames += (self.target - self.frames) * 0.0005;
        let echo_l = Self::read(&self.left, self.write, self.frames);
        let echo_r = Self::read(&self.right, self.write, self.frames);
        // A gentle low-pass on what feeds back.
        self.tone[0] += (echo_l - self.tone[0]) * 0.6;
        self.tone[1] += (echo_r - self.tone[1]) * 0.6;
        let feedback = self.feedback.tick();
        let (back_l, back_r) = (self.tone[0] * feedback, self.tone[1] * feedback);
        let (in_l, in_r) = if self.ping_pong {
            // Input enters on the left; each repeat crosses to the other side.
            ((left + right) * 0.5 + back_r, back_l)
        } else {
            (left + back_l, right + back_r)
        };
        self.left[self.write] = crate::math::flush_denormal(in_l);
        self.right[self.write] = crate::math::flush_denormal(in_r);
        self.write = (self.write + 1) % self.left.len();
        let mix = self.mix.tick();
        (left + echo_l * mix, right + echo_r * mix)
    }

    /// Clears the lines.
    pub fn reset(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.tone = [0.0; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_glides() {
        let mut d = Delay::new(48_000.0);
        d.set(100.0, 0.0, 0.5, false);
        d.process(0.0, 0.0);
        d.set(100.0, 0.9, 0.5, false);
        d.process(0.0, 0.0);
        assert!(d.feedback.value() < 0.05, "{}", d.feedback.value());
        for _ in 0..4_800 {
            d.process(0.0, 0.0);
        }
        assert!((d.feedback.value() - 0.9).abs() < 1e-3);
    }

    #[test]
    fn an_impulse_echoes_after_the_delay_time() {
        let mut delay = Delay::new(48_000.0);
        delay.set(100.0, 0.5, 1.0, false);
        delay.settle();
        let mut out = Vec::new();
        for n in 0..12_000 {
            let x = if n == 0 { 1.0 } else { 0.0 };
            out.push(delay.process(x, x).0);
        }
        let first = out[1..].iter().position(|s| s.abs() > 0.1).map(|i| i + 1);
        assert_eq!(first, Some(4_800));
        // The second echo is quieter.
        assert!(out[9_600].abs() < out[4_800].abs());
        assert!(out[9_600].abs() > 0.05);
    }

    #[test]
    fn ping_pong_alternates_sides() {
        let mut delay = Delay::new(48_000.0);
        delay.set(10.0, 0.8, 1.0, true);
        delay.settle();
        let mut out = Vec::new();
        for n in 0..1_500 {
            let x = if n == 0 { 1.0 } else { 0.0 };
            out.push(delay.process(x, x));
        }
        assert!(out[480].0.abs() > 0.1 && out[480].1.abs() < 1.0e-6);
        assert!(out[960].1.abs() > 0.05 && out[960].0.abs() < 1.0e-6);
    }
}
