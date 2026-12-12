//! Audio clips on audio tracks: where each one plays, in frames, and its loaded file.
//!
//! Regions are rebuilt with every program, off the audio thread, so the audio thread only
//! reads them. Playback is stateless: a region's output at a frame depends only on that
//! frame, so seeking, looping and any buffer size give the same samples.

use crate::sample::{SampleBuffer, SampleCache};
use justice_core::{Clip, Project, Track, TrackKind, ticks_to_frames};
use justice_dsp::math::db_to_linear;
use std::sync::Arc;

/// One audio clip, ready to play.
#[derive(Clone, Debug)]
pub struct AudioRegion {
    /// First frame in the arrangement.
    pub start: u64,
    /// Frame after the last.
    pub end: u64,
    /// Frames into the file the clip starts at.
    pub offset: u64,
    pub gain: f32,
    /// The clip's volume line, and ticks a frame to read it: empty when flat.
    pub points: Arc<[justice_core::GainPoint]>,
    pub ticks_per_frame: f64,
    /// Fade lengths in frames.
    pub fade_in: u64,
    pub fade_out: u64,
    pub buffer: Arc<SampleBuffer>,
}

/// The shortest fade, in seconds, where a clip cuts into its file (its start is past the
/// file's first frame, or its end before the last): without one the cut clicks. A clip that
/// plays its file from the very start keeps its attack.
pub const EDGE_FADE_SECONDS: f64 = 0.002;

/// How long audio clips fade when playback stops, loops or jumps in the middle of them.
pub const STOP_FADE_SECONDS: f64 = 0.003;

/// The regions of a track's audio clips whose files load.
pub fn regions(track: &Track, project: &Project, samples: &mut SampleCache) -> Vec<AudioRegion> {
    if track.kind != TrackKind::Audio {
        return Vec::new();
    }
    let rate = project.sample_rate;
    let frames = |ticks| ticks_to_frames(ticks, rate, project.tempo);
    let ms = |ms: f32| (f64::from(ms.max(0.0)) / 1_000.0 * rate.as_f64()) as u64;
    track
        .clips
        .iter()
        .filter_map(|clip| match clip {
            Clip::Audio(clip) if !clip.muted => Some(clip),
            _ => None,
        })
        .filter_map(|clip| {
            let buffer = samples.processed(&clip.source, clip.stretch, clip.pitch_semitones)?;
            // Where the clip starts in what plays: the file's frames, stretched.
            let offset = (clip.offset_frames as f64 * clip.stretch).round() as u64;
            let start = frames(clip.start_tick);
            let end = frames(clip.start_tick + clip.length_ticks);
            let edge = (EDGE_FADE_SECONDS * rate.as_f64()).round() as u64;
            let mut fade_in = ms(clip.fade_in_ms);
            let mut fade_out = ms(clip.fade_out_ms);
            if offset > 0 {
                fade_in = fade_in.max(edge);
            }
            if offset + (end - start) < buffer.len() as u64 {
                fade_out = fade_out.max(edge);
            }
            Some(AudioRegion {
                start,
                end,
                offset,
                gain: db_to_linear(clip.gain_db),
                points: clip.gain_points.clone().into(),
                ticks_per_frame: clip.length_ticks as f64 / (end - start).max(1) as f64,
                fade_in,
                fade_out,
                buffer,
            })
        })
        .collect()
}

/// Adds what the regions play from frame `start` onwards to a stereo pair of buffers (a
/// mono file on both sides).
pub fn render_add(regions: &[AudioRegion], start: u64, left: &mut [f32], right: &mut [f32]) {
    render_add_where(regions, start, left, right, |_| true);
}

/// A fade over a few milliseconds, for playback that stops or jumps in the middle of clips.
#[derive(Clone, Copy, Debug)]
pub enum Ramp {
    /// Fading out: frames already faded, of `length`.
    Out { done: u32, length: u32 },
    /// Fading in after playback resumed at `resume`; only clips that began before it fade.
    In { resume: u64, done: u32, length: u32 },
}

/// Adds what the regions play from `start`, through `ramp` (at most 64 frames).
pub fn render_ramped(
    regions: &[AudioRegion],
    start: u64,
    ramp: Ramp,
    left: &mut [f32],
    right: &mut [f32],
) {
    let frames = left.len().min(right.len()).min(64);
    let (mut faded_l, mut faded_r) = ([0.0_f32; 64], [0.0_f32; 64]);
    let (done, length) = match ramp {
        Ramp::Out { done, length } => {
            render_add(
                regions,
                start,
                &mut faded_l[..frames],
                &mut faded_r[..frames],
            );
            (done, length)
        }
        Ramp::In {
            resume,
            done,
            length,
        } => {
            render_add_where(
                regions,
                start,
                &mut faded_l[..frames],
                &mut faded_r[..frames],
                |region| region.start < resume,
            );
            (done, length)
        }
    };
    let length = length.max(1) as f32;
    for index in 0..frames {
        let through = ((done as usize + index) as f32 / length).min(1.0);
        let gain = match ramp {
            Ramp::Out { .. } => 1.0 - through,
            Ramp::In { .. } => through,
        };
        left[index] += faded_l[index] * gain;
        right[index] += faded_r[index] * gain;
    }
}

/// [`render_add`] for the regions `keep` accepts.
pub fn render_add_where(
    regions: &[AudioRegion],
    start: u64,
    left: &mut [f32],
    right: &mut [f32],
    keep: impl Fn(&AudioRegion) -> bool,
) {
    let end = start + left.len().min(right.len()) as u64;
    for region in regions.iter().filter(|region| keep(region)) {
        let from = region.start.max(start);
        let to = region.end.min(end);
        if from >= to {
            continue;
        }
        let buffer = &region.buffer;
        for frame in from..to {
            let into_clip = frame - region.start;
            let at = (into_clip + region.offset) as usize;
            if at >= buffer.len() {
                break;
            }
            let (value_l, value_r) = buffer.stereo_at(at);
            let mut gain = region.gain;
            if !region.points.is_empty() {
                gain *= justice_core::points_level(
                    &region.points,
                    into_clip as f64 * region.ticks_per_frame,
                );
            }
            if into_clip < region.fade_in {
                gain *= into_clip as f32 / region.fade_in as f32;
            }
            let remaining = region.end - frame;
            if remaining < region.fade_out {
                gain *= remaining as f32 / region.fade_out as f32;
            }
            let index = (frame - start) as usize;
            left[index] += value_l * gain;
            right[index] += value_r * gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_line_shapes_the_clip_and_holds_past_its_points() {
        use justice_core::GainPoint;
        // A fade from 0 dB to silence over frames 100..200 (one tick a frame), then held.
        let region = AudioRegion {
            start: 0,
            end: 300,
            offset: 0,
            gain: 1.0,
            points: Arc::new([
                GainPoint { tick: 100, db: 0.0 },
                GainPoint {
                    tick: 200,
                    db: justice_core::GAIN_POINT_FLOOR_DB,
                },
            ]),
            ticks_per_frame: 1.0,
            fade_in: 0,
            fade_out: 0,
            buffer: Arc::new(SampleBuffer::stereo(vec![1.0; 300], vec![1.0; 300])),
        };
        let (mut left, mut right) = (vec![0.0; 300], vec![0.0; 300]);
        render_add(std::slice::from_ref(&region), 0, &mut left, &mut right);
        assert_eq!(left[50], 1.0, "before the first point it holds");
        assert!(
            (left[150] - 0.5).abs() < 1e-6,
            "half way down: {}",
            left[150]
        );
        assert_eq!(left[250], 0.0, "after the last point it holds");
        assert!(left[100..200].windows(2).all(|pair| pair[1] <= pair[0]));
    }

    #[test]
    fn a_region_plays_its_file_from_its_offset_only_inside_the_clip() {
        let region = AudioRegion {
            start: 100,
            end: 150,
            offset: 10,
            gain: 1.0,
            points: Arc::new([]),
            ticks_per_frame: 1.0,
            fade_in: 0,
            fade_out: 0,
            buffer: Arc::new(SampleBuffer::stereo(
                (0..1_000).map(|i| i as f32).collect(),
                (0..1_000).map(|i| -(i as f32)).collect(),
            )),
        };
        let (mut left, mut right) = (vec![0.0; 64], vec![0.0; 64]);
        render_add(std::slice::from_ref(&region), 96, &mut left, &mut right);
        assert_eq!(&left[..4], &[0.0; 4]);
        assert_eq!(left[4], 10.0);
        assert_eq!(right[4], -10.0, "each channel keeps its own signal");
        assert_eq!(left[53], 59.0);
        assert_eq!(left[54], 0.0);
    }
}
