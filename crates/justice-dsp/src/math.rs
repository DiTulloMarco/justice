//! Small math helpers shared by DSP code.

use std::f32::consts::PI;

/// Below this magnitude, feedback values are flushed to zero to avoid denormal slowdowns.
pub const DENORMAL_THRESHOLD: f32 = 1.0e-25;

/// Flushes denormal values to zero.
#[inline]
#[must_use]
pub fn flush_denormal(value: f32) -> f32 {
    if value.abs() < DENORMAL_THRESHOLD {
        0.0
    } else {
        value
    }
}

/// Converts decibels to a linear gain.
#[inline]
#[must_use]
pub fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Converts a linear gain to decibels.
#[inline]
#[must_use]
pub fn linear_to_db(gain: f32) -> f32 {
    if gain <= 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * gain.log10()
    }
}

/// Converts a MIDI note number to hertz.
#[inline]
#[must_use]
pub fn midi_to_hz(note: f32) -> f32 {
    440.0 * 2.0_f32.powf((note - 69.0) / 12.0)
}

/// Converts hertz to a MIDI note number.
#[inline]
#[must_use]
pub fn hz_to_midi(hz: f32) -> f32 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// Converts a pan value in -1.0..=1.0 to constant-power left/right gains.
///
/// At the center both channels are `1/sqrt(2)` (~-3 dB), preserving total power.
#[inline]
#[must_use]
pub fn equal_power_pan(pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1.0, 1.0);
    // Snap the endpoints so hard pan is exactly silent on the opposite channel.
    if pan <= -1.0 {
        return (1.0, 0.0);
    }
    if pan >= 1.0 {
        return (0.0, 1.0);
    }
    let angle = (pan + 1.0) * 0.25 * PI;
    (angle.cos(), angle.sin())
}

/// Linearly interpolates between two values.
#[inline]
#[must_use]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibels_round_trip() {
        for db in [-96.0, -24.0, -6.0, 0.0, 6.0, 24.0] {
            let linear = db_to_linear(db);
            assert!((linear_to_db(linear) - db).abs() < 1.0e-4);
        }
        assert_eq!(db_to_linear(0.0), 1.0);
        assert!(linear_to_db(0.0).is_infinite());
    }

    #[test]
    fn midi_conversion() {
        assert!((midi_to_hz(69.0) - 440.0).abs() < 1.0e-4);
        assert!((midi_to_hz(60.0) - 261.625_55).abs() < 0.01);
        assert!((hz_to_midi(440.0) - 69.0).abs() < 1.0e-4);
    }

    #[test]
    fn pan_is_constant_power() {
        let (left, right) = equal_power_pan(0.0);
        assert!((left - std::f32::consts::FRAC_1_SQRT_2).abs() < 1.0e-6);
        assert!((right - std::f32::consts::FRAC_1_SQRT_2).abs() < 1.0e-6);
        assert!((left * left + right * right - 1.0).abs() < 1.0e-6);

        let (left, right) = equal_power_pan(-1.0);
        assert!((left - 1.0).abs() < 1.0e-6);
        assert!(right.abs() < 1.0e-6);

        let (left, right) = equal_power_pan(1.0);
        assert!(left.abs() < 1.0e-6);
        assert!((right - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn denormals_are_flushed() {
        assert_eq!(flush_denormal(1.0e-30), 0.0);
        assert_eq!(flush_denormal(-1.0e-30), 0.0);
        assert_eq!(flush_denormal(0.5), 0.5);
    }
}
