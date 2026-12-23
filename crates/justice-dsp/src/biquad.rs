//! Biquad filters (RBJ cookbook): shelves and peaks for the equaliser.

use std::f32::consts::PI;

/// Coefficients of a biquad, normalised so `a0` is 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coefficients {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coefficients {
    /// Passes the signal unchanged.
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn normalise(b: [f32; 3], a: [f32; 3]) -> Self {
        let inv = 1.0 / a[0];
        Self {
            b0: b[0] * inv,
            b1: b[1] * inv,
            b2: b[2] * inv,
            a1: a[1] * inv,
            a2: a[2] * inv,
        }
    }

    /// Its gain at `hz`, in dB.
    #[must_use]
    pub fn gain_db(&self, sample_rate: f32, hz: f32) -> f32 {
        let w = std::f64::consts::TAU * f64::from(hz) / f64::from(sample_rate);
        let power = |c0: f32, c1: f32, c2: f32| {
            let (c0, c1, c2) = (f64::from(c0), f64::from(c1), f64::from(c2));
            let re = c0 + c1 * w.cos() + c2 * (2.0 * w).cos();
            let im = c1 * w.sin() + c2 * (2.0 * w).sin();
            re * re + im * im
        };
        let ratio = power(self.b0, self.b1, self.b2) / power(1.0, self.a1, self.a2);
        (10.0 * ratio.max(1.0e-20).log10()) as f32
    }

    fn omega(sample_rate: f32, hz: f32) -> (f32, f32) {
        let w = 2.0 * PI * hz.clamp(1.0, sample_rate * 0.49) / sample_rate;
        (w.cos(), w.sin())
    }

    /// A peak (bell) of `gain_db` at `hz`, `q` wide.
    #[must_use]
    pub fn peak(sample_rate: f32, hz: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 1.0e-3 {
            return Self::IDENTITY;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let (cos, sin) = Self::omega(sample_rate, hz);
        let alpha = sin / (2.0 * q.max(0.05));
        Self::normalise(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// A low-pass (or high-pass) at `hz`, 12 dB per octave.
    #[must_use]
    pub fn cut(sample_rate: f32, hz: f32, q: f32, high_pass: bool) -> Self {
        let (cos, sin) = Self::omega(sample_rate, hz);
        let alpha = sin / (2.0 * q.max(0.05));
        let (edge, middle) = if high_pass {
            ((1.0 + cos) / 2.0, -(1.0 + cos))
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos)
        };
        Self::normalise([edge, middle, edge], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// A low shelf of `gain_db` below `hz`.
    #[must_use]
    pub fn low_shelf(sample_rate: f32, hz: f32, gain_db: f32) -> Self {
        Self::shelf(sample_rate, hz, gain_db, false)
    }

    /// A high shelf of `gain_db` above `hz`.
    #[must_use]
    pub fn high_shelf(sample_rate: f32, hz: f32, gain_db: f32) -> Self {
        Self::shelf(sample_rate, hz, gain_db, true)
    }

    fn shelf(sample_rate: f32, hz: f32, gain_db: f32, high: bool) -> Self {
        if gain_db.abs() < 1.0e-3 {
            return Self::IDENTITY;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let (cos, sin) = Self::omega(sample_rate, hz);
        // Shelf slope 1.
        let alpha = sin / 2.0 * 2.0_f32.sqrt();
        let root = 2.0 * a.sqrt() * alpha;
        let s = if high { -1.0 } else { 1.0 };
        Self::normalise(
            [
                a * ((a + 1.0) - s * (a - 1.0) * cos + root),
                s * 2.0 * a * ((a - 1.0) - s * (a + 1.0) * cos),
                a * ((a + 1.0) - s * (a - 1.0) * cos - root),
            ],
            [
                (a + 1.0) + s * (a - 1.0) * cos + root,
                -s * 2.0 * ((a - 1.0) + s * (a + 1.0) * cos),
                (a + 1.0) + s * (a - 1.0) * cos - root,
            ],
        )
    }
}

/// A biquad's state (transposed direct form II).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Biquad {
    z1: f32,
    z2: f32,
}

impl Biquad {
    /// Filters one sample.
    #[inline]
    pub fn process(&mut self, c: &Coefficients, input: f32) -> f32 {
        let out = c.b0 * input + self.z1;
        self.z1 = c.b1 * input - c.a1 * out + self.z2;
        self.z2 = c.b2 * input - c.a2 * out;
        self.z1 = crate::math::flush_denormal(self.z1);
        self.z2 = crate::math::flush_denormal(self.z2);
        out
    }

    /// Clears the state.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_at(c: &Coefficients, hz: f32) -> f32 {
        // Levels, not peaks: a sampled sine need not reach its peak.
        let mut filter = Biquad::default();
        let (mut power_in, mut power_out) = (0.0_f64, 0.0_f64);
        for n in 0..48_000 {
            let x = (2.0 * PI * hz * n as f32 / 48_000.0).sin();
            let y = filter.process(c, x);
            if n > 24_000 {
                power_in += f64::from(x * x);
                power_out += f64::from(y * y);
            }
        }
        (10.0 * (power_out / power_in).log10()) as f32
    }

    #[test]
    fn a_peak_boosts_its_frequency_and_leaves_others() {
        let c = Coefficients::peak(48_000.0, 1_000.0, 1.0, 6.0);
        assert!((gain_at(&c, 1_000.0) - 6.0).abs() < 0.2);
        assert!(gain_at(&c, 60.0).abs() < 0.3);
    }

    #[test]
    fn shelves_lift_their_side_only() {
        let low = Coefficients::low_shelf(48_000.0, 200.0, -12.0);
        assert!((gain_at(&low, 30.0) + 12.0).abs() < 0.5);
        assert!(gain_at(&low, 8_000.0).abs() < 0.3);
        let high = Coefficients::high_shelf(48_000.0, 4_000.0, 9.0);
        assert!((gain_at(&high, 16_000.0) - 9.0).abs() < 0.6);
        assert!(gain_at(&high, 100.0).abs() < 0.3);
    }
}
