//! Time-stretching and pitch-shifting a whole sample, for audio clips.
//!
//! A clip's file is processed once per stretch and pitch, off the audio thread, and the
//! result played like any file: playback stays a function of the frame alone, so live
//! playback and exports give the same samples.
//!
//! Time is stretched by WSOLA (waveform-similarity overlap-add): the output is built from
//! overlapping Hann-windowed segments of the input, each taken near where the output's
//! time falls in the input, at the offset whose waveform best continues the segment before
//! it. That keeps the waveform's periods intact, so tones keep their pitch and do not
//! phase. Pitch moves by stretching by the pitch ratio as well, then reading the result
//! back faster or slower (cubic interpolation) to the wanted length.

use crate::sample::SampleBuffer;

/// Segment length in seconds: long enough to hold a few periods of a bass note.
const SEGMENT_SECONDS: f64 = 0.042;
/// How far either way from its nominal place a segment may be taken, in seconds: a period
/// of about 60 Hz.
const SEARCH_SECONDS: f64 = 0.0105;
/// Step of the coarse search and of its correlation, in frames.
const COARSE: usize = 4;

/// The pitch ratio of `semitones`.
#[must_use]
pub fn pitch_ratio(semitones: f32) -> f64 {
    2_f64.powf(f64::from(semitones) / 12.0)
}

/// `buffer` played `stretch` times as long, `semitones` higher. Deterministic: the same
/// input always gives the same output.
#[must_use]
pub fn process(buffer: &SampleBuffer, rate: u32, stretch: f64, semitones: f32) -> SampleBuffer {
    let ratio = pitch_ratio(semitones);
    let time = stretch * ratio;
    let stretched = if (time - 1.0).abs() < 1e-9 {
        buffer.clone()
    } else {
        wsola(buffer, rate, time)
    };
    if (ratio - 1.0).abs() < 1e-9 {
        stretched
    } else {
        let frames = (buffer.len() as f64 * stretch).round() as usize;
        resample(&stretched, ratio, frames)
    }
}

/// `buffer` made `factor` times as long at the same pitch.
fn wsola(buffer: &SampleBuffer, rate: u32, factor: f64) -> SampleBuffer {
    let len = buffer.len();
    let segment = ((SEGMENT_SECONDS * f64::from(rate)) as usize).max(64) & !1;
    let hop = segment / 2;
    let search = (SEARCH_SECONDS * f64::from(rate)) as isize;
    let out_len = (len as f64 * factor).round() as usize;
    if len == 0 || out_len == 0 {
        return SampleBuffer::mono(Vec::new());
    }
    let stereo = buffer.is_stereo();
    let mono: Vec<f32> = if stereo {
        buffer
            .left
            .iter()
            .zip(&buffer.right)
            .map(|(l, r)| 0.5 * (l + r))
            .collect()
    } else {
        buffer.left.clone()
    };
    let at = |signal: &[f32], index: isize| -> f32 {
        usize::try_from(index)
            .ok()
            .and_then(|index| signal.get(index))
            .copied()
            .unwrap_or(0.0)
    };
    let window: Vec<f32> = (0..segment)
        .map(|j| {
            let phase = std::f32::consts::TAU * j as f32 / segment as f32;
            0.5 - 0.5 * phase.cos()
        })
        .collect();

    // How well the input from `candidate` continues the input from `target`, over the
    // half segment that overlaps: normalised cross-correlation, every `step` frames.
    let score = |target: isize, candidate: isize, step: usize| -> f32 {
        let (mut cross, mut energy) = (0.0_f32, 0.0_f32);
        let mut j = 0;
        while j < hop {
            let a = at(&mono, target + j as isize);
            let b = at(&mono, candidate + j as isize);
            cross += a * b;
            energy += b * b;
            j += step;
        }
        if energy <= 1e-12 {
            0.0
        } else {
            cross / energy.sqrt()
        }
    };

    let mut left = vec![0.0_f32; out_len + segment];
    let mut right = if stereo {
        vec![0.0_f32; out_len + segment]
    } else {
        Vec::new()
    };
    let mut weight = vec![0.0_f32; out_len + segment];
    let mut previous: isize = 0;
    let mut k = 0usize;
    loop {
        let out_at = k * hop;
        if out_at >= out_len {
            break;
        }
        let nominal = (out_at as f64 / factor).round() as isize;
        let chosen = if k == 0 {
            0
        } else {
            let target = previous + hop as isize;
            let mut best = (f32::MIN, nominal);
            let mut delta = -search;
            while delta <= search {
                let candidate = nominal + delta;
                let value = score(target, candidate, COARSE);
                if value > best.0 {
                    best = (value, candidate);
                }
                delta += COARSE as isize;
            }
            let coarse = best.1;
            for candidate in coarse - COARSE as isize + 1..coarse + COARSE as isize {
                let value = score(target, candidate, 1);
                if value > best.0 {
                    best = (value, candidate);
                }
            }
            best.1
        };
        for (j, w) in window.iter().enumerate() {
            let from = chosen + j as isize;
            left[out_at + j] += w * at(&buffer.left, from);
            if stereo {
                right[out_at + j] += w * at(&buffer.right, from);
            }
            weight[out_at + j] += w;
        }
        previous = chosen;
        k += 1;
    }
    // Windows overlapping by half sum to one; only the very start needs the division.
    let normalise = |channel: &mut Vec<f32>| {
        for (sample, w) in channel.iter_mut().zip(&weight) {
            if *w > 1e-3 {
                *sample /= w;
            }
        }
        channel.truncate(out_len);
    };
    normalise(&mut left);
    if stereo {
        normalise(&mut right);
        SampleBuffer::stereo(left, right)
    } else {
        SampleBuffer::mono(left)
    }
}

/// `buffer` read `speed` frames a frame (cubic interpolation), `frames` long.
fn resample(buffer: &SampleBuffer, speed: f64, frames: usize) -> SampleBuffer {
    let read = |channel: &[f32]| -> Vec<f32> {
        let get = |index: isize| -> f32 {
            usize::try_from(index)
                .ok()
                .and_then(|index| channel.get(index))
                .copied()
                .unwrap_or(0.0)
        };
        (0..frames)
            .map(|i| {
                let position = i as f64 * speed;
                let base = position.floor() as isize;
                let t = (position - base as f64) as f32;
                let (y0, y1, y2, y3) = (get(base - 1), get(base), get(base + 1), get(base + 2));
                // Catmull-Rom.
                let a = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
                let b = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                let c = -0.5 * y0 + 0.5 * y2;
                ((a * t + b) * t + c) * t + y1
            })
            .collect()
    };
    if buffer.is_stereo() {
        SampleBuffer::stereo(read(&buffer.left), read(&buffer.right))
    } else {
        SampleBuffer::mono(read(&buffer.left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, seconds: f64, rate: u32) -> SampleBuffer {
        let frames = (seconds * f64::from(rate)) as usize;
        SampleBuffer::mono(
            (0..frames)
                .map(|i| {
                    (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5
                })
                .collect(),
        )
    }

    /// The strongest frequency in the middle of a buffer, by zero crossings.
    fn frequency(buffer: &SampleBuffer, rate: u32) -> f64 {
        let samples = &buffer.left[buffer.len() / 4..buffer.len() * 3 / 4];
        let crossings = samples
            .windows(2)
            .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
            .count();
        crossings as f64 / (samples.len() as f64 / f64::from(rate))
    }

    #[test]
    fn stretching_keeps_the_pitch_and_changes_the_length() {
        let rate = 48_000;
        let input = tone(220.0, 1.0, rate);
        for stretch in [0.5, 1.5, 2.0] {
            let output = process(&input, rate, stretch, 0.0);
            assert_eq!(output.len(), (48_000.0 * stretch) as usize);
            let hz = frequency(&output, rate);
            assert!((hz - 220.0).abs() < 4.0, "stretch {stretch}: {hz} Hz");
        }
    }

    #[test]
    fn pitch_moves_by_semitones_and_keeps_the_length() {
        let rate = 48_000;
        let input = tone(220.0, 1.0, rate);
        for (semitones, wanted) in [(12.0, 440.0), (-12.0, 110.0), (7.0, 329.6)] {
            let output = process(&input, rate, 1.0, semitones);
            assert_eq!(output.len(), 48_000);
            let hz = frequency(&output, rate);
            assert!((hz - wanted).abs() < wanted * 0.02, "{semitones}: {hz} Hz");
        }
    }

    #[test]
    fn the_same_input_gives_the_same_output() {
        let rate = 48_000;
        let input = tone(330.0, 0.5, rate);
        assert_eq!(
            process(&input, rate, 1.3, 3.0).left,
            process(&input, rate, 1.3, 3.0).left
        );
    }

    #[test]
    fn a_stretched_tone_keeps_its_level() {
        let rate = 48_000;
        let input = tone(220.0, 1.0, rate);
        let output = process(&input, rate, 1.7, 0.0);
        let middle = &output.left[output.len() / 4..output.len() * 3 / 4];
        let peak = middle.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.05, "{peak}");
    }
}
