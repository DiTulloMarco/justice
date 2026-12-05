//! Signal analysis helpers used by tests and benchmarks.

/// Returns the maximum absolute sample value.
#[must_use]
pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0_f32, |acc, sample| acc.max(sample.abs()))
}

/// Returns the root-mean-square level.
#[must_use]
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Counts sign changes, ignoring exact zeros.
#[must_use]
pub fn zero_crossings(samples: &[f32]) -> usize {
    let mut crossings = 0;
    let mut previous = 0.0_f32;
    for sample in samples {
        if *sample == 0.0 {
            continue;
        }
        if previous != 0.0 && previous.signum() != sample.signum() {
            crossings += 1;
        }
        previous = *sample;
    }
    crossings
}

/// Returns true if every sample is finite.
#[must_use]
pub fn all_finite(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.is_finite())
}

/// Returns the index of the first sample whose magnitude exceeds the threshold.
#[must_use]
pub fn first_above(samples: &[f32], threshold: f32) -> Option<usize> {
    samples.iter().position(|sample| sample.abs() > threshold)
}

/// Returns true if the buffer contains no sample above the threshold.
#[must_use]
pub fn is_silent(samples: &[f32], threshold: f32) -> bool {
    first_above(samples, threshold).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_and_rms() {
        let samples = [0.0, 0.5, -1.0, 0.25];
        assert_eq!(peak(&samples), 1.0);
        assert!((rms(&samples) - 0.572_821_9).abs() < 1.0e-6);
    }

    #[test]
    fn zero_crossing_count() {
        let samples = [1.0, -1.0, 1.0, -1.0];
        assert_eq!(zero_crossings(&samples), 3);
    }

    #[test]
    fn finite_and_silence() {
        assert!(all_finite(&[0.0, 1.0, -1.0]));
        assert!(!all_finite(&[f32::NAN]));
        assert!(is_silent(&[0.0, 1.0e-8], 1.0e-6));
        assert!(!is_silent(&[0.0, 1.0e-3], 1.0e-6));
        assert_eq!(first_above(&[0.0, 0.1, 0.2], 0.05), Some(1));
    }
}
