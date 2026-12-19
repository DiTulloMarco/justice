//! Reading a sample between its frames, at any speed, without the dullness and aliasing of
//! linear interpolation.
//!
//! A windowed-sinc kernel (8 zero crossings each side, Kaiser window) is looked up in one
//! precomputed table. When the read moves faster than one frame per frame (a note pitched
//! up), the kernel widens by the same ratio, up to [`MAX_RATIO`]: it then also filters out
//! what would fold back above the new Nyquist frequency instead of aliasing. Taps past either
//! end read the sample's first or last frame, so a sample that starts at full level (a
//! kick's attack) starts there, not faded in.

use std::f64::consts::PI;
use std::sync::LazyLock;

/// Zero crossings of the sinc on each side, at a speed of 1 or slower.
const ZERO_CROSSINGS: usize = 8;
/// The pass band, as a fraction of the (new) Nyquist frequency.
const CUTOFF: f64 = 0.92;
/// Above this speed the kernel stops widening (it would cost too many taps): faster reads
/// alias a little.
pub const MAX_RATIO: f64 = 4.0;
/// Kaiser window shape: side lobes near -90 dB.
const BETA: f64 = 8.6;
/// Table points over the kernel's half width.
const TABLE_LEN: usize = 4096;

/// The kernel's right half, from its centre to its end (`u` = 0 to 1), one point past the
/// end so lookups can interpolate.
static TABLE: LazyLock<[f32; TABLE_LEN + 2]> = LazyLock::new(|| {
    let mut table = [0.0_f32; TABLE_LEN + 2];
    let i0_beta = bessel_i0(BETA);
    for (index, value) in table.iter_mut().enumerate().take(TABLE_LEN) {
        let u = index as f64 / TABLE_LEN as f64;
        let x = u * ZERO_CROSSINGS as f64;
        let sinc = if x == 0.0 {
            1.0
        } else {
            (PI * x).sin() / (PI * x)
        };
        let window = bessel_i0(BETA * (1.0 - u * u).max(0.0).sqrt()) / i0_beta;
        *value = (sinc * window) as f32;
    }
    table
});

/// The modified Bessel function of the first kind, order 0 (for the Kaiser window).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let half = x / 2.0;
    for k in 1..50 {
        term *= (half / k as f64) * (half / k as f64);
        sum += term;
        if term < sum * 1e-12 {
            break;
        }
    }
    sum
}

/// Builds the kernel table now, so the first note on the audio thread does not.
pub fn prepare() {
    LazyLock::force(&TABLE);
}

#[inline]
fn kernel(table: &[f32; TABLE_LEN + 2], u: f32) -> f32 {
    let x = u * TABLE_LEN as f32;
    let index = x as usize;
    if index >= TABLE_LEN {
        return 0.0;
    }
    let fraction = x - index as f32;
    table[index] + (table[index + 1] - table[index]) * fraction
}

/// A frame of `left` (and `right`, when given) at `position` frames, read at `ratio`
/// source frames per output frame. Mono reads return the same value twice.
#[inline]
#[must_use]
pub fn frame(left: &[f32], right: Option<&[f32]>, position: f64, ratio: f64) -> (f32, f32) {
    let table = &*TABLE;
    let scale = (ratio.abs().clamp(1.0, MAX_RATIO) / CUTOFF) as f32;
    let reach = ZERO_CROSSINGS as f32 * scale;
    let base = position.floor();
    let fraction = (position - base) as f32;
    let base = base as isize;
    let span = reach.ceil() as isize;
    let inverse = 1.0 / reach;
    let len = left.len() as isize;
    if len == 0 {
        return (0.0, 0.0);
    }
    // Played as recorded, on whole frames: the samples themselves (the kernel's cutoff would
    // dull the top of the band for nothing).
    if (ratio - 1.0).abs() < f64::EPSILON && fraction.abs() < f32::EPSILON {
        let index = base.clamp(0, len - 1) as usize;
        let l = left[index];
        return (l, right.map_or(l, |right| right[index]));
    }
    let (mut sum, mut acc_left, mut acc_right) = (0.0_f32, 0.0_f32, 0.0_f32);
    let first = base - span + 1;
    let last = base + span;
    let inside = first >= 0 && last < len;
    for k in first..=last {
        let distance = (k - base) as f32 - fraction;
        let weight = kernel(table, distance.abs() * inverse);
        sum += weight;
        let index = if inside { k } else { k.clamp(0, len - 1) } as usize;
        acc_left += weight * left[index];
        if let Some(right) = right {
            acc_right += weight * right[index];
        }
    }
    if sum <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let left_value = acc_left / sum;
    match right {
        Some(_) => (left_value, acc_right / sum),
        None => (left_value, left_value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn played_as_recorded_the_samples_come_back_exactly() {
        let mut seed = 1_u32;
        let noise: Vec<f32> = (0..4_096)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
            })
            .collect();
        for (index, sample) in noise.iter().enumerate() {
            assert_eq!(frame(&noise, None, index as f64, 1.0), (*sample, *sample));
        }
    }

    /// Linear interpolation, as the sampler read before.
    fn linear(channel: &[f32], position: f64) -> f32 {
        let base = position.floor() as usize;
        let fraction = (position - base as f64) as f32;
        let a = channel.get(base).copied().unwrap_or(0.0);
        let b = channel.get(base + 1).copied().unwrap_or(0.0);
        a + (b - a) * fraction
    }

    fn sine(hz: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| (TAU * hz * n as f64 / 48_000.0).sin() as f32)
            .collect()
    }

    /// Reads `source` at `ratio` for `frames` frames (well inside it).
    fn read(source: &[f32], ratio: f64, frames: usize, sinc: bool) -> Vec<f32> {
        (0..frames)
            .map(|n| {
                let position = 64.0 + n as f64 * ratio;
                if sinc {
                    frame(source, None, position, ratio).0
                } else {
                    linear(source, position)
                }
            })
            .collect()
    }

    /// What is left after removing the best-fitting sine at `hz`, relative to the signal,
    /// in dB: everything that is not the wanted tone.
    fn spurious_db(signal: &[f32], hz: f64) -> f64 {
        let w = TAU * hz / 48_000.0;
        let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (n, &y) in signal.iter().enumerate() {
            let (s, c) = ((w * n as f64).sin(), (w * n as f64).cos());
            let y = f64::from(y);
            ss += s * s;
            cc += c * c;
            sc += s * c;
            ys += y * s;
            yc += y * c;
        }
        let det = ss * cc - sc * sc;
        let a = (ys * cc - yc * sc) / det;
        let b = (yc * ss - ys * sc) / det;
        let (mut total, mut rest) = (0.0, 0.0);
        for (n, &y) in signal.iter().enumerate() {
            let y = f64::from(y);
            let fit = a * (w * n as f64).sin() + b * (w * n as f64).cos();
            total += y * y;
            rest += (y - fit) * (y - fit);
        }
        10.0 * (rest / total).log10()
    }

    fn rms_db(signal: &[f32]) -> f64 {
        let power: f64 =
            signal.iter().map(|&y| f64::from(y).powi(2)).sum::<f64>() / signal.len() as f64;
        10.0 * power.log10()
    }

    #[test]
    fn a_pitched_tone_stays_clean() {
        // 5 kHz read 1.37 times faster: a 6.85 kHz tone, and the rest is error.
        let source = sine(5_000.0, 48_000);
        let linear_db = spurious_db(&read(&source, 1.37, 24_000, false), 6_850.0);
        let sinc_db = spurious_db(&read(&source, 1.37, 24_000, true), 6_850.0);
        println!("linear {linear_db:.1} dB, sinc {sinc_db:.1} dB");
        assert!(
            linear_db > -40.0,
            "linear is the baseline: {linear_db:.1} dB"
        );
        assert!(sinc_db < -75.0, "sinc: {sinc_db:.1} dB");
    }

    #[test]
    fn a_tone_pitched_down_has_no_images() {
        // 15 kHz read at 0.7: a 10.5 kHz tone; linear reading leaves images of it.
        let source = sine(15_000.0, 48_000);
        let linear_db = spurious_db(&read(&source, 0.7, 24_000, false), 10_500.0);
        let sinc_db = spurious_db(&read(&source, 0.7, 24_000, true), 10_500.0);
        println!("linear {linear_db:.1} dB, sinc {sinc_db:.1} dB");
        assert!(
            sinc_db < linear_db - 30.0,
            "{sinc_db:.1} vs {linear_db:.1} dB"
        );
        assert!(sinc_db < -60.0, "sinc: {sinc_db:.1} dB");
    }

    #[test]
    fn pitching_up_filters_out_what_would_alias() {
        // 15 kHz read twice as fast would be 30 kHz, above Nyquist: it folds to 18 kHz
        // unless filtered first.
        let source = sine(15_000.0, 48_000);
        let linear_db = rms_db(&read(&source, 2.0, 16_000, false));
        let sinc_db = rms_db(&read(&source, 2.0, 16_000, true));
        println!("linear {linear_db:.1} dB, sinc {sinc_db:.1} dB");
        assert!(
            linear_db > -6.0,
            "linear aliases at full level: {linear_db:.1} dB"
        );
        assert!(sinc_db < -50.0, "sinc removes it: {sinc_db:.1} dB");
        // A tone that still fits is kept at its level.
        let low = sine(2_000.0, 48_000);
        let kept = rms_db(&read(&low, 2.0, 16_000, true));
        assert!((kept - rms_db(&low)).abs() < 0.1, "kept {kept:.2} dB");
    }

    #[test]
    fn frames_on_the_grid_read_back_exactly_and_the_ends_keep_their_level() {
        let source = sine(440.0, 1_000);
        for n in [100, 500, 900] {
            let (value, _) = frame(&source, None, n as f64, 1.0);
            assert!((value - source[n]).abs() < 1e-3, "{value} vs {}", source[n]);
        }
        assert_eq!(frame(&[], None, 3.0, 1.0), (0.0, 0.0));
        // A sample at full level from its first frame reads at that level there.
        let level = vec![0.5_f32; 200];
        for position in [0.0, 0.5, 3.25, 198.0] {
            let (value, _) = frame(&level, None, position, 1.0);
            assert!((value - 0.5).abs() < 1e-5, "{value} at {position}");
        }
        let stereo = frame(&source, Some(&source), 300.25, 1.0);
        assert!((stereo.0 - stereo.1).abs() < 1e-6);
    }

    /// Cost per voice: `cargo test -p justice-dsp --release interpolation_cost -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "a benchmark"]
    fn interpolation_cost() {
        let source = sine(440.0, 480_000);
        for ratio in [1.0, 1.5, 2.0, 4.0] {
            let start = std::time::Instant::now();
            let mut sink = 0.0;
            for n in 0..48_000 {
                let (l, r) = frame(&source, Some(&source), 64.0 + n as f64 * ratio, ratio);
                sink += l + r;
            }
            let sinc = start.elapsed();
            let start = std::time::Instant::now();
            for n in 0..48_000 {
                sink += linear(&source, 64.0 + n as f64 * ratio) * 2.0;
            }
            let lin = start.elapsed();
            println!(
                "ratio {ratio}: sinc {:.2} ms per voice-second ({:.2}% of real time), \
                 linear {:.3} ms  [{sink:.1}]",
                sinc.as_secs_f64() * 1e3,
                sinc.as_secs_f64() * 100.0,
                lin.as_secs_f64() * 1e3
            );
        }
    }
}
