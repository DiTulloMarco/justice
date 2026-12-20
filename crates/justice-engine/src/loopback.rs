//! Latency measurement by loopback: a few short chirps played on the output, found again in
//! what the input records, by cross-correlation. The engine plays and records them from
//! the same block ([`crate::Measurer`]), so where each chirp turns up is the round trip
//! through the devices plus the input's lag in the engine.

/// Chirps a measurement plays.
pub const CHIRPS: usize = 5;
/// Seconds from one chirp to the next: the longest round trip found.
const SPACING_SECONDS: f64 = 0.4;
/// The longest round trip searched for, seconds (less than the spacing, so a chirp is
/// never taken for the one before).
const LONGEST_SECONDS: f64 = 0.35;
/// One chirp: seconds, and its sweep.
const CHIRP_SECONDS: f64 = 0.02;
const SWEEP_HZ: (f64, f64) = (500.0, 8_000.0);
/// Peak level: -12 dBFS, kind to headphones; each chirp fades in and out (a Hann window).
const LEVEL: f32 = 0.25;
/// How closely the recording must match a chirp to count as hearing it (normalised
/// correlation, 0..=1).
const HEARD: f32 = 0.5;

/// One chirp at `rate`: a windowed linear sweep.
#[must_use]
pub fn chirp(rate: u32) -> Vec<f32> {
    let rate = f64::from(rate.max(1));
    let frames = (CHIRP_SECONDS * rate).round() as usize;
    let (low, high) = SWEEP_HZ;
    let high = high.min(rate * 0.45);
    (0..frames)
        .map(|n| {
            let t = n as f64 / rate;
            let phase = 2.0
                * std::f64::consts::PI
                * (low * t + (high - low) * t * t / (2.0 * CHIRP_SECONDS));
            let window = 0.5
                - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / (frames - 1).max(1) as f64).cos();
            (phase.sin() * window) as f32 * LEVEL
        })
        .collect()
}

/// Frames between chirps at `rate`.
#[must_use]
pub fn spacing(rate: u32) -> usize {
    (SPACING_SECONDS * f64::from(rate)).round() as usize
}

/// The whole test signal: [`CHIRPS`] chirps, [`spacing`] apart.
#[must_use]
pub fn signal(rate: u32) -> Box<[f32]> {
    let chirp = chirp(rate);
    let spacing = spacing(rate);
    let mut signal = vec![0.0; CHIRPS * spacing];
    for k in 0..CHIRPS {
        signal[k * spacing..k * spacing + chirp.len()].copy_from_slice(&chirp);
    }
    signal.into_boxed_slice()
}

/// Frames of input a measurement records: the signal and the longest round trip after it.
#[must_use]
pub fn recording_frames(rate: u32) -> usize {
    CHIRPS * spacing(rate) + (LONGEST_SECONDS * f64::from(rate)).round() as usize + 64
}

/// Where each chirp turns up in `recorded` (from its first frame), in frames; `None` for a
/// chirp not heard.
#[must_use]
pub fn find_chirps(recorded: &[f32], rate: u32) -> Vec<Option<usize>> {
    let chirp = chirp(rate);
    let spacing = spacing(rate);
    let longest = (LONGEST_SECONDS * f64::from(rate)).round() as usize;
    let chirp_energy: f32 = chirp.iter().map(|s| s * s).sum();
    (0..CHIRPS)
        .map(|k| {
            let from = k * spacing;
            let mut best: Option<(usize, f32)> = None;
            for lag in 0..longest {
                let Some(window) = recorded.get(from + lag..from + lag + chirp.len()) else {
                    break;
                };
                let (mut dot, mut energy) = (0.0_f32, 0.0_f32);
                for (a, b) in window.iter().zip(&chirp) {
                    dot += a * b;
                    energy += a * a;
                }
                let score = dot.abs() / (energy * chirp_energy).sqrt().max(1e-12);
                if best.is_none_or(|(_, most)| score > most) {
                    best = Some((lag, score));
                }
            }
            best.filter(|(_, score)| *score >= HEARD)
                .map(|(lag, _)| lag)
        })
        .collect()
}

/// What a measurement found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoundTrip {
    /// The chirps agreed: the median delay, frames.
    Found { frames: f64, spread: f64 },
    /// They were heard, but not consistently: `spread` frames between them.
    Unreliable { spread: f64 },
    /// Not every chirp was heard.
    NotHeard,
}

/// The round trip the found chirps agree on, if they are all heard within `tolerance`
/// frames of each other.
#[must_use]
pub fn round_trip(found: &[Option<usize>], tolerance: f64) -> RoundTrip {
    let Some(mut delays) = found.iter().copied().collect::<Option<Vec<usize>>>() else {
        return RoundTrip::NotHeard;
    };
    if delays.is_empty() {
        return RoundTrip::NotHeard;
    }
    delays.sort_unstable();
    let spread = (delays[delays.len() - 1] - delays[0]) as f64;
    if spread > tolerance {
        return RoundTrip::Unreliable { spread };
    }
    RoundTrip::Found {
        frames: delays[delays.len() / 2] as f64,
        spread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chirps_are_found_where_they_were_delayed_through_noise() {
        let signal = signal(48_000);
        let delay = 2_117;
        let mut recorded = vec![0.0_f32; recording_frames(48_000)];
        let mut noise = 1_u32;
        for (index, sample) in recorded.iter_mut().enumerate() {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = (noise >> 8) as f32 / (1 << 24) as f32 - 0.5;
            let heard = index
                .checked_sub(delay)
                .and_then(|at| signal.get(at))
                .copied()
                .unwrap_or(0.0);
            // Quieter and inverted, as a cable and a preamp may leave it.
            *sample = -0.3 * heard + 0.02 * hiss;
        }
        let found = find_chirps(&recorded, 48_000);
        assert_eq!(found, vec![Some(delay); CHIRPS]);
        assert_eq!(
            round_trip(&found, 48.0),
            RoundTrip::Found {
                frames: delay as f64,
                spread: 0.0
            }
        );
    }

    #[test]
    fn the_signal_is_moderate_and_fades_at_both_ends() {
        let chirp = chirp(48_000);
        let peak = chirp.iter().fold(0.0_f32, |most, s| most.max(s.abs()));
        assert!(peak <= 0.2512 && peak > 0.2, "{peak}");
        assert!(chirp[0].abs() < 1e-6 && chirp[chirp.len() - 1].abs() < 1e-3);
    }

    #[test]
    fn silence_is_not_heard_and_scattered_chirps_are_unreliable() {
        let silent = vec![0.0; recording_frames(48_000)];
        assert_eq!(
            round_trip(&find_chirps(&silent, 48_000), 48.0),
            RoundTrip::NotHeard
        );
        let found = [Some(100), Some(100), Some(300), Some(100), Some(100)];
        assert_eq!(
            round_trip(&found, 48.0),
            RoundTrip::Unreliable { spread: 200.0 }
        );
    }
}
