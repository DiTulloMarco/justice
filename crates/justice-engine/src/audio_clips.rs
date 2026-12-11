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
    /// Fade lengths in frames.
    pub fade_in: u64,
    pub fade_out: u64,
    pub buffer: Arc<SampleBuffer>,
}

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
            Clip::Audio(clip) => Some(clip),
            Clip::Midi(_) => None,
        })
        .filter_map(|clip| {
            let buffer = samples.get(&clip.source)?;
            Some(AudioRegion {
                start: frames(clip.start_tick),
                end: frames(clip.start_tick + clip.length_ticks),
                offset: clip.offset_frames,
                gain: db_to_linear(clip.gain_db),
                fade_in: ms(clip.fade_in_ms),
                fade_out: ms(clip.fade_out_ms),
                buffer,
            })
        })
        .collect()
}

/// Adds what the regions play from frame `start` onwards to a stereo pair of buffers (a
/// mono file on both sides).
pub fn render_add(regions: &[AudioRegion], start: u64, left: &mut [f32], right: &mut [f32]) {
    let end = start + left.len().min(right.len()) as u64;
    for region in regions {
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
    fn a_region_plays_its_file_from_its_offset_only_inside_the_clip() {
        let region = AudioRegion {
            start: 100,
            end: 150,
            offset: 10,
            gain: 1.0,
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
