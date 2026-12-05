//! Master soft limiter.
//!
//! This is a soft-knee clipper, not a lookahead limiter. It guarantees that the output stays
//! below the ceiling and is transparent for signals below the knee. A proper lookahead limiter
//! with program-dependent release is planned for the mixer milestone.

/// A soft-knee limiter with a hard ceiling.
#[derive(Clone, Debug)]
pub struct SoftLimiter {
    ceiling: f32,
    threshold: f32,
}

impl SoftLimiter {
    /// Creates a limiter with the given ceiling (linear, 0.0..=1.0).
    #[must_use]
    pub fn new(ceiling: f32) -> Self {
        let ceiling = ceiling.clamp(0.0, 1.0);
        Self {
            ceiling,
            threshold: ceiling * 0.9,
        }
    }

    /// Returns the ceiling.
    #[must_use]
    pub fn ceiling(&self) -> f32 {
        self.ceiling
    }

    /// Processes one sample.
    pub fn process(&mut self, input: f32) -> f32 {
        let magnitude = input.abs();
        if magnitude <= self.threshold {
            return input;
        }

        let range = (self.ceiling - self.threshold).max(1.0e-6);
        let over = (magnitude - self.threshold) / range;
        let limited = self.threshold + range * over.tanh();
        input.signum() * limited.min(self.ceiling)
    }

    /// Processes a buffer in place.
    pub fn process_buffer(&mut self, buffer: &mut [f32]) {
        for sample in buffer {
            *sample = self.process(*sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_signals_are_unchanged() {
        let mut limiter = SoftLimiter::new(1.0);
        for sample in [-0.5, -0.1, 0.0, 0.1, 0.5, 0.89] {
            assert!((limiter.process(sample) - sample).abs() < 1.0e-6);
        }
    }

    #[test]
    fn output_stays_below_ceiling() {
        let mut limiter = SoftLimiter::new(1.0);
        for sample in [-100.0, -2.0, -1.0, 1.0, 2.0, 100.0] {
            let output = limiter.process(sample);
            assert!(output.abs() <= 1.0);
            assert_eq!(output.signum(), sample.signum());
        }
    }

    #[test]
    fn lower_ceiling_is_respected() {
        let mut limiter = SoftLimiter::new(0.5);
        for sample in [-10.0, -0.5, 0.5, 10.0] {
            assert!(limiter.process(sample).abs() <= 0.5);
        }
    }

    #[test]
    fn buffer_processing_matches_sample_processing() {
        let mut a = SoftLimiter::new(0.9);
        let mut b = SoftLimiter::new(0.9);
        let input = [-2.0, -0.5, 0.0, 0.5, 2.0];
        let expected: Vec<f32> = input.iter().map(|sample| a.process(*sample)).collect();
        let mut actual = input;
        b.process_buffer(&mut actual);
        assert_eq!(actual, expected.as_slice());
    }
}
