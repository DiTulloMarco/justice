//! Finding where hits and notes start in a sample, to slice it.
//!
//! Works on a level envelope (the loudest sample of each `hop` frames): an onset is where
//! the level is `threshold` dB above the loudest of the 30 ms that ended 5 ms earlier (an
//! attack takes a few milliseconds to rise). Inside a
//! decaying tail the level never rises above what came before, so a tail is never cut; a
//! new hit rises above the tail. The marker goes back to where the rise began, so the
//! slice keeps its whole attack.

/// The window an onset must rise above, in seconds.
const LOOK_BACK: f64 = 0.030;
/// The closest two onsets may be, in seconds.
const MIN_GAP: f64 = 0.050;
/// How far back a marker may move to where the rise began, in seconds.
const RISE: f64 = 0.005;
/// Levels this far below the sample's peak are never onsets (noise, reverb tails).
const FLOOR_DB: f32 = 48.0;

/// The rise, in dB, that counts as an onset at `sensitivity` (0..=1): 24 dB at 0, 4 dB at 1.
#[must_use]
pub fn threshold_db(sensitivity: f32) -> f32 {
    24.0 - 20.0 * sensitivity.clamp(0.0, 1.0)
}

/// The frames where onsets start, rising. `envelope[i]` is the loudest absolute sample of
/// frames `i * hop .. (i + 1) * hop`.
#[must_use]
pub fn onsets(envelope: &[f32], hop: usize, sample_rate: f32, sensitivity: f32) -> Vec<usize> {
    let hop = hop.max(1);
    let bins =
        |seconds: f64| ((seconds * f64::from(sample_rate) / hop as f64).ceil() as usize).max(1);
    let (look_back, min_gap, rise) = (bins(LOOK_BACK), bins(MIN_GAP), bins(RISE));
    let db: Vec<f32> = envelope
        .iter()
        .map(|level| 20.0 * level.abs().max(1.0e-6).log10())
        .collect();
    let peak = db.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let floor = peak - FLOOR_DB;
    let threshold = threshold_db(sensitivity);
    let mut found = Vec::new();
    let mut last: Option<usize> = None;
    for index in 0..db.len() {
        if db[index] < floor || last.is_some_and(|last| index < last + min_gap) {
            continue;
        }
        let until = index.saturating_sub(rise);
        let before = db[until.saturating_sub(look_back)..until]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max)
            // From silence (the very start), a sound starting is an onset.
            .max(floor - threshold);
        if db[index] - before < threshold {
            continue;
        }
        // Back to where the level started rising.
        let mut start = index;
        while start > 0 && index - start < rise && db[start - 1] < db[start] {
            start -= 1;
        }
        found.push(start * hop);
        last = Some(index);
    }
    found
}

/// Slice starts as fractions of a sample `length` frames long, for the region `start..end`
/// (fractions): the first slice starts at `start`; an onset within 10 ms of it is the
/// same slice. At most `max` slices.
#[must_use]
pub fn slices_at(
    onsets: &[usize],
    length: usize,
    start: f32,
    end: f32,
    sample_rate: f32,
    max: usize,
) -> Vec<f32> {
    if length == 0 || max == 0 {
        return Vec::new();
    }
    let near = 0.010 * sample_rate / length as f32;
    let mut slices = vec![start];
    for &frame in onsets {
        let at = frame as f32 / length as f32;
        if at > start + near && at < end && slices.len() < max {
            slices.push(at);
        }
    }
    slices
}

/// `count` equal slices of the region `start..end` (fractions), at most `max`.
#[must_use]
pub fn equal_slices(start: f32, end: f32, count: usize, max: usize) -> Vec<f32> {
    let count = count.clamp(1, max.max(1));
    let width = (end - start).max(0.0) / count as f32;
    (0..count)
        .map(|index| start + width * index as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;
    const HOP: usize = 16;

    /// The envelope of hits at `hits` (frames), `level` each, over `frames`, each decaying
    /// by `db_per_second`.
    fn hits(hits: &[(usize, f32)], frames: usize, db_per_second: f32) -> Vec<f32> {
        let mut samples = vec![0.0_f32; frames];
        for &(at, level) in hits {
            for (offset, sample) in samples[at..].iter_mut().enumerate() {
                // A 2 ms attack, then the decay.
                let attack = (offset as f32 / (0.002 * RATE)).min(1.0);
                let decay = 10.0_f32.powf(-db_per_second * offset as f32 / RATE / 20.0);
                *sample += level * attack * decay;
            }
        }
        samples
            .chunks(HOP)
            .map(|bin| bin.iter().fold(0.0, |a: f32, s| a.max(s.abs())))
            .collect()
    }

    #[test]
    fn finds_every_hit_and_never_cuts_a_tail() {
        let at = [0, 12_000, 24_000, 30_000, 41_000];
        let levels = [1.0, 0.5, 0.8, 0.25, 0.6];
        let input: Vec<_> = at.iter().copied().zip(levels).collect();
        // Drum-like: 60 dB in 0.2 s.
        let found = onsets(&hits(&input, 60_000, 300.0), HOP, RATE, 0.5);
        assert_eq!(found.len(), at.len(), "{found:?}");
        for (found, expected) in found.iter().zip(at) {
            // Up to the bin before the rise (early keeps the attack whole).
            assert!(
                found.abs_diff(expected) <= 2 * HOP,
                "{found} for {expected}"
            );
            assert!(*found <= expected + HOP, "keeps the attack");
        }
    }

    #[test]
    fn sensitivity_decides_how_soft_a_hit_counts() {
        // A slow tail (60 dB a second), and 0.2 s later a hit rising 8.5 dB above it.
        let envelope = hits(&[(0, 1.0), (9_600, 0.6)], 30_000, 60.0);
        assert_eq!(
            onsets(&envelope, HOP, RATE, 0.1).len(),
            1,
            "low: the soft one is missed"
        );
        assert_eq!(
            onsets(&envelope, HOP, RATE, 0.5).len(),
            1,
            "default: still missed"
        );
        assert_eq!(
            onsets(&envelope, HOP, RATE, 0.9).len(),
            2,
            "high: it counts"
        );
    }

    #[test]
    fn slices_start_at_the_region_and_equal_ones_split_it() {
        let slices = slices_at(&[100, 24_000, 47_000], 48_000, 0.0, 0.9, RATE, 64);
        assert_eq!(
            slices,
            vec![0.0, 0.5],
            "100 is the first slice; 47 000 is past the end"
        );
        let equal = equal_slices(0.2, 0.6, 4, 64);
        for (got, want) in equal.iter().zip([0.2, 0.3, 0.4, 0.5]) {
            assert!((got - want).abs() < 1e-6, "{equal:?}");
        }
        assert_eq!(equal.len(), 4);
        assert_eq!(
            slices_at(&[1_000, 2_000, 3_000], 48_000, 0.0, 1.0, RATE, 2).len(),
            2
        );
    }
}
