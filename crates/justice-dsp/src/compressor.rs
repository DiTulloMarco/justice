//! A feed-forward compressor with a soft knee, both channels linked.

use crate::math::{db_to_linear, linear_to_db};

/// Compressor state and settings.
#[derive(Clone, Copy, Debug)]
pub struct Compressor {
    sample_rate: f32,
    threshold_db: f32,
    ratio: f32,
    attack: f32,
    release: f32,
    makeup: crate::smooth::Smoothed,
    /// Gain reduction, in dB (zero or negative).
    reduction_db: f32,
}

/// Width of the soft knee, dB.
const KNEE_DB: f32 = 6.0;

impl Compressor {
    /// A compressor at `sample_rate`, doing nothing until set.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let mut compressor = Self {
            sample_rate,
            threshold_db: 0.0,
            ratio: 1.0,
            attack: 0.0,
            release: 0.0,
            makeup: crate::smooth::Smoothed::new(sample_rate),
            reduction_db: 0.0,
        };
        compressor.set(0.0, 1.0, 10.0, 100.0, 0.0);
        compressor
    }

    /// Sets threshold (dB), ratio, attack and release (ms) and makeup gain (dB).
    pub fn set(
        &mut self,
        threshold_db: f32,
        ratio: f32,
        attack_ms: f32,
        release_ms: f32,
        makeup_db: f32,
    ) {
        let coefficient = |ms: f32| (-1.0 / (ms.max(0.01) * 0.001 * self.sample_rate)).exp();
        self.threshold_db = threshold_db;
        self.ratio = ratio.max(1.0);
        self.attack = coefficient(attack_ms);
        self.release = coefficient(release_ms);
        self.makeup.set(db_to_linear(makeup_db));
    }

    /// The gain reduction now, in dB (zero or negative).
    #[must_use]
    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    /// The static curve: how many dB a level `db` is turned down.
    fn target(&self, db: f32) -> f32 {
        let over = db - self.threshold_db;
        let slope = 1.0 / self.ratio - 1.0;
        if over <= -KNEE_DB / 2.0 {
            0.0
        } else if over >= KNEE_DB / 2.0 {
            slope * over
        } else {
            let x = over + KNEE_DB / 2.0;
            slope * x * x / (2.0 * KNEE_DB)
        }
    }

    /// Compresses one stereo frame.
    #[inline]
    pub fn process(&mut self, left: f32, right: f32) -> (f32, f32) {
        let level = left.abs().max(right.abs());
        let target = self.target(linear_to_db(level.max(1.0e-6)));
        // Turning down follows the attack; letting go follows the release.
        let coefficient = if target < self.reduction_db {
            self.attack
        } else {
            self.release
        };
        self.reduction_db = target + coefficient * (self.reduction_db - target);
        let gain = db_to_linear(self.reduction_db) * self.makeup.tick();
        (left * gain, right * gain)
    }

    /// Clears the state.
    pub fn reset(&mut self) {
        self.reduction_db = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loud_signal_is_turned_down_by_the_ratio() {
        let mut c = Compressor::new(48_000.0);
        c.set(-20.0, 4.0, 1.0, 50.0, 0.0);
        // 0 dB in, 20 dB over: 15 dB down at 4:1.
        let mut out = 0.0;
        for _ in 0..48_000 {
            out = c.process(1.0, 1.0).0;
        }
        assert!(
            (linear_to_db(out) + 15.0).abs() < 0.2,
            "{}",
            linear_to_db(out)
        );
        let mut quiet = Compressor::new(48_000.0);
        quiet.set(-20.0, 4.0, 1.0, 50.0, 0.0);
        let (l, _) = quiet.process(0.01, 0.01);
        assert!((l - 0.01).abs() < 1.0e-6);
    }
}
