//! Parameter smoothing: a value that glides to a new setting instead of jumping, so moving a
//! fader or a knob during playback does not click (`docs/audio-quality.md` item 1).

/// How long a glide takes to cover about 63% of the way (a one-pole time constant).
pub const SMOOTH_SECONDS: f32 = 0.005;

/// How close a glide gets before it lands on its target, relative to the target's size (at
/// least 1): a step of -80 dB at most for gains, and for larger values (dB, log2 Hz) still far
/// above single-precision rounding, which would otherwise leave it short forever.
const SNAP: f32 = 1e-4;

/// A setting that glides to its target, sample by sample. The first [`Smoothed::set`] jumps
/// straight to its value, so a new unit starts where it is set (and an offline render has no
/// glide at its start).
#[derive(Clone, Copy, Debug)]
pub struct Smoothed {
    current: f32,
    target: f32,
    coefficient: f32,
    primed: bool,
}

impl Smoothed {
    /// A value of 0 waiting for its first setting, at `sample_rate`.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            current: 0.0,
            target: 0.0,
            coefficient: coefficient(sample_rate),
            primed: false,
        }
    }

    /// Glides to `target` (jumps on the first call).
    pub fn set(&mut self, target: f32) {
        self.target = target;
        if !self.primed {
            self.current = target;
            self.primed = true;
        }
    }

    /// Jumps to `value` at once.
    pub fn snap(&mut self, value: f32) {
        self.target = value;
        self.current = value;
        self.primed = true;
    }

    /// The value for the next sample.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        if self.current != self.target {
            self.current += (self.target - self.current) * self.coefficient;
            if (self.target - self.current).abs() < SNAP * self.target.abs().max(1.0) {
                self.current = self.target;
            }
        }
        self.current
    }

    /// The value now, without advancing.
    #[must_use]
    pub fn value(&self) -> f32 {
        self.current
    }

    /// Where it is going.
    #[must_use]
    pub fn target(&self) -> f32 {
        self.target
    }
}

/// The per-sample step of a one-pole glide with time constant [`SMOOTH_SECONDS`].
#[must_use]
pub fn coefficient(sample_rate: f32) -> f32 {
    1.0 - (-1.0 / (SMOOTH_SECONDS * sample_rate.max(1.0))).exp()
}

/// Glides `current` towards `target` by one sample's step; exact once close.
#[inline]
pub fn step(current: &mut f32, target: f32, coefficient: f32) -> f32 {
    if *current != target {
        *current += (target - *current) * coefficient;
        if (target - *current).abs() < SNAP {
            *current = target;
        }
    }
    *current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_setting_jumps_and_later_ones_glide() {
        let mut value = Smoothed::new(48_000.0);
        value.set(0.5);
        assert_eq!(value.tick(), 0.5);
        value.set(1.0);
        let first = value.tick();
        assert!(first > 0.5 && first < 0.51, "a small first step: {first}");
        // Within 15 time constants it has arrived, exactly.
        for _ in 0..(48_000.0 * SMOOTH_SECONDS * 15.0) as usize {
            value.tick();
        }
        assert_eq!(value.value(), 1.0);
    }

    #[test]
    fn a_glide_never_jumps_more_than_one_steps_worth() {
        let mut value = Smoothed::new(48_000.0);
        value.set(0.0);
        value.set(1.0);
        let mut last = 0.0;
        for _ in 0..2_000 {
            let now = value.tick();
            assert!(now - last <= coefficient(48_000.0) + 1e-6);
            last = now;
        }
    }
}
