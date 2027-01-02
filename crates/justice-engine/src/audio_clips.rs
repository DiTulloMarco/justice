//! Audio clips on audio tracks: where each one plays, in frames, and its loaded file.
//!
//! Regions are rebuilt with every program, off the audio thread, so the audio thread only
//! reads them. Playback is stateless: a region's output at a frame depends only on that
//! frame, so seeking, looping and any buffer size give the same samples.

use crate::sample::{SampleBuffer, SampleCache};
use justice_core::{Clip, Project, SampleRate, Track, TrackKind};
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
    /// Where the tempo changes inside the clip: (frame into the clip, its tick there, ticks a
    /// frame from there), so the volume line is read on its true beats. Empty without one.
    pub bends: Arc<[(u64, f64, f64)]>,
    /// Fade lengths in frames.
    pub fade_in: u64,
    pub fade_out: u64,
    pub buffer: Arc<SampleBuffer>,
    /// How many times each frame of `buffer` is drawn out: 1, or the clip's stretch while
    /// the stretched file is still being made.
    pub draw_out: f64,
    /// Frames from the clip's start to this region's: a comped clip plays as one region per
    /// segment, and its volume line is read from the clip's start.
    pub clip_from: u64,
    /// Equal-power crossfades with the neighbouring segments of a comp, in frames, centred
    /// on the boundary: 0 at the clip's own edges.
    pub crossfade_in: u64,
    pub crossfade_out: u64,
    /// Whether those crossfades are straight lines instead of equal power (a clip's own
    /// crossfade, [`justice_core::FadeCurve::Linear`]).
    pub linear_in: bool,
    pub linear_out: bool,
    /// A reversed clip's region: the frame of the (stretched) file it reads at its first
    /// frame, reading one earlier each frame after; before the file's start is silence.
    /// None plays forwards from `offset`.
    pub reverse: Option<i64>,
}

impl AudioRegion {
    /// Frames of the file after what the region plays, in the way it reads: what a
    /// crossfade can play on with.
    fn left_after(&self) -> u64 {
        let span = self.end - self.start;
        match self.reverse {
            None => ((self.buffer.len() as f64 * self.draw_out) as u64)
                .saturating_sub(self.offset + span),
            Some(pivot) => (pivot - span as i64 + 1).max(0) as u64,
        }
    }
}

/// How long a comp crossfades from one take to the next, in seconds, centred on the
/// boundary so timing and length stay.
pub const COMP_CROSSFADE_SECONDS: f64 = 0.005;

/// The shortest fade, in seconds, where a clip cuts into its file (its start is past the
/// file's first frame, or its end before the last): without one the cut clicks. A clip that
/// plays its file from the very start keeps its attack.
pub const EDGE_FADE_SECONDS: f64 = 0.002;

/// Pieces of a clip that follows the tempo, cut where the tempo changes (`changes`: frames
/// into the clip and the tempo from there; `first` is the tempo at the clip's start). Each
/// part plays at `stretch × first / tempo`, from the file frame the part before reached.
fn split_at_tempos<'a>(
    pieces: &[(u64, u64, &'a str, f64, f64)],
    changes: &[(u64, f64)],
    first: f64,
) -> Vec<(u64, u64, &'a str, f64, f64)> {
    let mut out = Vec::with_capacity(pieces.len() + changes.len());
    for &(from, to, source, at_start, stretch) in pieces {
        // File frames (unstretched) played from the clip's start to `from`, at each tempo.
        let tempo_at = |frame: u64| {
            changes
                .iter()
                .rev()
                .find(|(at, _)| *at <= frame)
                .map_or(first, |(_, tempo)| *tempo)
        };
        let mut file = 0.0;
        let mut at = 0;
        for &(change, _) in changes.iter().filter(|(change, _)| *change <= from) {
            file += (change - at) as f64 / (stretch * first / tempo_at(at));
            at = change;
        }
        file += (from - at) as f64 / (stretch * first / tempo_at(at));
        let mut part_from = from;
        let cuts = changes
            .iter()
            .map(|(change, _)| *change)
            .filter(|change| *change > from && *change < to)
            .chain(std::iter::once(to));
        for part_to in cuts {
            let part_stretch = stretch * first / tempo_at(part_from);
            // The file frame at the clip's start, as if this stretch held from there.
            out.push((
                part_from,
                part_to,
                source,
                at_start + file - part_from as f64 / part_stretch,
                part_stretch,
            ));
            file += (part_to - part_from) as f64 / part_stretch;
            part_from = part_to;
        }
    }
    out
}

/// The tempo changes inside a clip that change its stretch on the way: where, and the new
/// tempo. None for a clip that keeps its speed, and for a reversed one, which keeps the
/// stretch it starts with.
fn tempos_inside<'a>(
    clip: &justice_core::AudioClip,
    map: &'a justice_core::TempoMap,
) -> impl Iterator<Item = (u64, f64)> + 'a {
    let follows = clip.follow_tempo && !clip.reversed;
    let (from, to) = (clip.start_tick, clip.start_tick + clip.length_ticks);
    map.tempo_change_ticks()
        .filter(move |tick| follows && *tick > from && *tick < to)
        .map(|tick| (tick, map.tempo_at(tick as f64).bpm()))
}

/// The files `clip` can play, each at every stretch it plays them at: [`regions`] asks for
/// these and no others.
pub fn played_stretches<'a>(
    clip: &'a justice_core::AudioClip,
    map: &justice_core::TempoMap,
) -> Vec<(&'a str, f64)> {
    let mut tempos: Vec<f64> = tempos_inside(clip, map).map(|(_, bpm)| bpm).collect();
    if tempos.is_empty() {
        return clip.stretched_sources().collect();
    }
    let first = map.tempo_at(clip.start_tick as f64).bpm();
    tempos.push(first);
    clip.stretched_sources()
        // As `split_at_tempos` computes it, to the bit: the files are kept by it.
        .flat_map(|(source, stretch)| {
            tempos
                .iter()
                .map(move |tempo| (source, stretch * first / tempo))
        })
        .collect()
}

/// Whether an audio clip of `project` plays the processed file `key`.
#[must_use]
pub fn is_played(key: &crate::ProcessKey, project: &Project) -> bool {
    let map = project.tempo_map();
    let clips = project.tracks.iter().flat_map(|track| track.clips.iter());
    clips
        .filter_map(|clip| match clip {
            Clip::Audio(audio) => Some(audio),
            Clip::Midi(_) => None,
        })
        .filter(|audio| audio.pitch_semitones.to_bits() == key.semitones().to_bits())
        .any(|audio| {
            played_stretches(audio, &map)
                .iter()
                .any(|(source, stretch)| {
                    stretch.to_bits() == key.stretch().to_bits() && key.path.ends_with(source)
                })
        })
}

/// How long audio clips fade when playback stops, loops or jumps in the middle of them.
pub const STOP_FADE_SECONDS: f64 = 0.003;

/// The regions of a track's audio clips whose files load. A clip plays up to where the next
/// one starts, should it reach further (after a tempo change that made it longer in beats).
/// They are timed at the rate of `samples`, whose files are at that rate; `project`'s own
/// rate is what its clips' frames of a file count in.
pub fn regions(track: &Track, project: &Project, samples: &mut SampleCache) -> Vec<AudioRegion> {
    if track.kind != TrackKind::Audio {
        return Vec::new();
    }
    let rate = SampleRate::new(samples.rate()).unwrap_or(project.sample_rate);
    // A frame of the song's file in the files the engine plays (1 where they are the same).
    let file_scale = rate.as_f64() / project.sample_rate.as_f64();
    let in_files = |frame: f64| {
        if rate == project.sample_rate {
            frame
        } else {
            frame * file_scale
        }
    };
    let map = project.tempo_map();
    let frames = |ticks| map.tick_to_frame(ticks, rate);
    let ms = |ms: f32| (f64::from(ms.max(0.0)) / 1_000.0 * rate.as_f64()) as u64;
    let edge = (EDGE_FADE_SECONDS * rate.as_f64()).round() as u64;
    let crossfade = (COMP_CROSSFADE_SECONDS * rate.as_f64()).round() as u64;
    let mut regions = Vec::new();
    // Whether each is from a clip with takes.
    let mut from_takes = Vec::new();
    // For a clip's first region: its crossfade from the clip before (frames, linear).
    let mut crossfades: Vec<Option<(u64, bool)>> = Vec::new();
    // In order of start: each clip's crossfade pairs it with the region before it.
    let mut audio: Vec<&justice_core::AudioClip> = track
        .clips
        .iter()
        .filter_map(|clip| match clip {
            Clip::Audio(clip) if !clip.muted => Some(clip),
            _ => None,
        })
        .collect();
    audio.sort_by_key(|clip| (clip.start_tick, clip.id));
    for clip in audio {
        let start = frames(clip.start_tick);
        let end = frames(clip.start_tick + clip.length_ticks);
        let length = end - start;
        let next = track
            .clips
            .iter()
            .map(Clip::start_tick)
            .filter(|tick| *tick > clip.start_tick)
            .min();
        let limit = next.map_or(length, |tick| {
            frames(tick).saturating_sub(start).min(length)
        });
        let ticks_per_frame = clip.length_ticks as f64 / length.max(1) as f64;
        let bends: Arc<[(u64, f64, f64)]> = if map.is_steady() {
            Arc::from([])
        } else {
            let end_tick = clip.start_tick + clip.length_ticks;
            let edges: Vec<u64> = std::iter::once(clip.start_tick)
                .chain(
                    map.tempo_change_ticks()
                        .filter(|tick| *tick > clip.start_tick && *tick < end_tick),
                )
                .collect();
            if edges.len() == 1 {
                Arc::from([])
            } else {
                edges
                    .iter()
                    .map(|&tick| {
                        let at = frames(tick) - start;
                        let per = 1.0 / map.frames_per_tick_at(tick as f64, rate);
                        (at, (tick - clip.start_tick) as f64, per)
                    })
                    .collect()
            }
        };
        // What plays: one stretch of one file per segment of the comp; the whole clip from
        // its own file without takes. Each: (from, to) frames into the clip, the source,
        // the file frame at the clip's start (negative: it begins later) and the stretch.
        let mut pieces: Vec<(u64, u64, &str, f64, f64)> = Vec::new();
        if clip.takes.is_empty() {
            pieces.push((
                0,
                length,
                &clip.source,
                in_files(clip.offset_frames as f64),
                clip.stretch,
            ));
        } else {
            let bounds: Vec<(u64, usize)> = clip
                .comp
                .iter()
                .map(|segment| {
                    let at = frames(clip.start_tick + segment.from_tick) - start;
                    (at.min(length), segment.take as usize)
                })
                .filter(|(at, _)| *at < length)
                .collect();
            for (index, &(from, take)) in bounds.iter().enumerate() {
                let to = bounds.get(index + 1).map_or(length, |next| next.0);
                if let Some(take) = clip.takes.get(take)
                    && to > from
                {
                    pieces.push((
                        from,
                        to,
                        &take.source,
                        in_files(take.frame_at_start() as f64),
                        clip.take_stretch(take),
                    ));
                }
            }
        }
        // A clip that follows the tempo plays at its stretch where it starts; past a tempo
        // change inside it, each stretch at that tempo's share, the file going on from where
        // it was. A reversed one keeps the stretch it starts with.
        let changes: Vec<(u64, f64)> = tempos_inside(clip, &map)
            .map(|(tick, bpm)| (frames(tick) - start, bpm))
            .collect();
        if !changes.is_empty() {
            let first = map.tempo_at(clip.start_tick as f64).bpm();
            pieces = split_at_tempos(&pieces, &changes, first);
        }
        // Half of each inner boundary's crossfade, no more than half of either side.
        let half = |at: usize| -> u64 {
            if at == 0 || at >= pieces.len() {
                return 0;
            }
            let before = pieces[at - 1].1 - pieces[at - 1].0;
            let after = pieces[at].1 - pieces[at].0;
            (crossfade / 2).min(before / 2).min(after / 2)
        };
        for (index, &(from, to, source, at_start, stretch)) in pieces.iter().enumerate() {
            let Some((buffer, draw_out)) = samples.playable(source, stretch, clip.pitch_semitones)
            else {
                continue;
            };
            let (lead, tail) = (half(index), half(index + 1));
            // In the stretched file: where the take's audio is at the clip's start.
            let at_start = (at_start * stretch).round() as i64;
            // Reversed, a take that begins later is silent at its reading's end instead.
            let delay = if clip.reversed {
                0
            } else {
                (-at_start).max(0) as u64
            };
            let mut region_from = from - lead;
            let mut crossfade_in = 2 * lead;
            if region_from < delay {
                // A take that begins later: nothing to fade in from before it.
                region_from = delay;
                crossfade_in = 0;
            }
            let cut = to + tail > limit;
            let region_to = (to + tail).min(limit);
            if region_from >= region_to {
                continue;
            }
            let ends = (buffer.len() as f64 * draw_out) as u64;
            // Reversed: the file frame at the clip's start is read first, then one earlier
            // each frame.
            let reverse = clip.reversed.then(|| at_start - region_from as i64);
            let offset = if reverse.is_some() {
                0
            } else {
                (at_start + region_from as i64).max(0) as u64
            };
            // Whether it begins, or ends, inside the file rather than at its edge.
            let (cut_in, cut_out) = match reverse {
                None => (offset > 0, offset + (region_to - region_from) < ends),
                Some(pivot) => (
                    pivot + 1 < ends as i64,
                    pivot - (region_to - region_from) as i64 + 1 > 0,
                ),
            };
            let (mut fade_in, mut fade_out) = (0, 0);
            if region_from == 0 {
                fade_in = ms(clip.fade_in_ms);
                if cut_in {
                    fade_in = fade_in.max(edge);
                }
            } else if crossfade_in == 0 {
                fade_in = edge;
            }
            if cut {
                fade_out = edge;
            } else if region_to == length {
                fade_out = ms(clip.fade_out_ms);
                if cut_out {
                    fade_out = fade_out.max(edge);
                }
            }
            from_takes.push(!clip.takes.is_empty());
            regions.push(AudioRegion {
                start: start + region_from,
                end: start + region_to,
                offset,
                gain: db_to_linear(clip.gain_db),
                points: clip.gain_points.clone().into(),
                ticks_per_frame,
                bends: bends.clone(),
                fade_in,
                fade_out,
                buffer,
                draw_out,
                clip_from: region_from,
                crossfade_in,
                crossfade_out: if cut { 0 } else { 2 * tail },
                linear_in: false,
                linear_out: false,
                reverse,
            });
            crossfades.push(if region_from == 0 && clip.crossfade.ms > 0.0 {
                Some((
                    ms(clip.crossfade.ms),
                    clip.crossfade.curve == justice_core::FadeCurve::Linear,
                ))
            } else {
                None
            });
        }
    }
    // A clip's crossfade: the clip that stops where it starts plays on under it, its file
    // going on, fading out as this one fades in. Inside the crossfade it replaces both clips'
    // own fades there (the earlier one's fade-out, this one's fade-in). Without one (0, every
    // song saved before crossfades) nothing changes.
    for (index, cross) in crossfades.iter().enumerate().skip(1) {
        let Some((frames, linear)) = *cross else {
            continue;
        };
        let (before, after) = regions.split_at_mut(index);
        let (Some(a), Some(b)) = (before.last_mut(), after.first_mut()) else {
            continue;
        };
        if a.end != b.start || b.crossfade_in != 0 || a.crossfade_out != 0 {
            continue;
        }
        let left = a.left_after();
        let fade = frames.min(b.end - b.start).min(left);
        if fade == 0 {
            continue;
        }
        a.end += fade;
        a.fade_out = 0;
        a.crossfade_out = fade;
        a.linear_out = linear;
        b.fade_in = 0;
        b.crossfade_in = fade;
        b.linear_in = linear;
    }
    // A clip that carries on where the one before it stops (a clip cut in two) plays on:
    // the short fades against clicks would dip there.
    for index in 1..regions.len() {
        let (before, after) = regions.split_at_mut(index);
        let (Some(a), Some(b)) = (before.last_mut(), after.first_mut()) else {
            continue;
        };
        let next = a.offset + (a.end - a.start);
        let span = (a.end - a.start) as i64;
        let touching = a.end == b.start
            && a.crossfade_out == 0
            && b.crossfade_in == 0
            && a.fade_out <= edge
            && b.fade_in <= edge;
        if !touching {
            continue;
        }
        let same_file = Arc::ptr_eq(&a.buffer, &b.buffer) && a.draw_out == b.draw_out;
        let reversed_on = match (a.reverse, b.reverse) {
            (Some(pa), Some(pb)) => (pa - span).abs_diff(pb) <= 1,
            _ => false,
        };
        if same_file && a.reverse.is_none() && b.reverse.is_none() && next.abs_diff(b.offset) <= 1 {
            b.offset = next;
            a.fade_out = 0;
            b.fade_in = 0;
        } else if same_file && reversed_on {
            b.reverse = a.reverse.map(|pivot| pivot - span);
            a.fade_out = 0;
            b.fade_in = 0;
        } else if from_takes[index - 1] && from_takes[index] {
            // Another take after the cut: they cross as inside a comp, the first playing on
            // over the start of the second.
            let fade = crossfade
                .min((a.end - a.start) / 2)
                .min((b.end - b.start) / 2);
            let left = a.left_after();
            if fade > 0 && left > fade {
                a.end += fade;
                a.fade_out = 0;
                a.crossfade_out = fade;
                b.fade_in = 0;
                b.crossfade_in = fade;
            }
        }
    }
    regions
}

/// Adds what the regions play from frame `start` onwards to a stereo pair of buffers (a
/// mono file on both sides).
pub fn render_add(regions: &[AudioRegion], start: u64, left: &mut [f32], right: &mut [f32]) {
    render_add_where(regions, start, left, right, |_| true);
}

/// Whether `before` at one frame and `after` at another are in the same place of the same
/// files, with the same crossfades, so going from one to the other makes no jump.
pub fn carries_on(before: (&[AudioRegion], u64), after: (&[AudioRegion], u64)) -> bool {
    type Sounding = (usize, f64, (u64, u64, bool, bool, bool));
    fn sounding((regions, frame): (&[AudioRegion], u64)) -> impl Iterator<Item = Sounding> {
        regions
            .iter()
            .filter(move |region| (region.start..region.end).contains(&frame))
            .map(move |region| {
                let into = frame - region.start;
                let read = match region.reverse {
                    None => (into + region.offset) as f64,
                    Some(pivot) => (pivot - into as i64) as f64,
                };
                let at = read / region.draw_out;
                let fades = (
                    region.crossfade_in,
                    region.crossfade_out,
                    region.linear_in,
                    region.linear_out,
                    region.reverse.is_some(),
                );
                (Arc::as_ptr(&region.buffer) as usize, at, fades)
            })
    }
    let (mut before, mut after) = (sounding(before), sounding(after));
    loop {
        match (before.next(), after.next()) {
            (None, None) => return true,
            (Some((file, at, fades)), Some((next_file, next_at, next_fades)))
                if file == next_file && (at - next_at).abs() < 1.0 && fades == next_fades => {}
            _ => return false,
        }
    }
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
            let at = match region.reverse {
                None => into_clip + region.offset,
                Some(pivot) => {
                    // Backwards: before the file's first frame there is nothing more.
                    let at = pivot - into_clip as i64;
                    if at < 0 {
                        break;
                    }
                    at as u64
                }
            };
            let (value_l, value_r) = if region.draw_out == 1.0 {
                let at = at as usize;
                if at >= buffer.len() {
                    // Backwards, the file comes later; forwards it is over.
                    if region.reverse.is_some() {
                        continue;
                    }
                    break;
                }
                buffer.stereo_at(at)
            } else {
                // Between the two frames around the place in the file.
                let place = at as f64 / region.draw_out;
                let at = place as usize;
                if at + 1 >= buffer.len() {
                    if region.reverse.is_some() {
                        continue;
                    }
                    break;
                }
                let part = (place - at as f64) as f32;
                let (a, b) = (buffer.stereo_at(at), buffer.stereo_at(at + 1));
                (a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part)
            };
            let mut gain = region.gain;
            if !region.points.is_empty() {
                let at = into_clip + region.clip_from;
                let tick = match region.bends.iter().rev().find(|(from, ..)| *from <= at) {
                    Some(&(from, tick, per)) => tick + (at - from) as f64 * per,
                    None => at as f64 * region.ticks_per_frame,
                };
                gain *= justice_core::points_level(&region.points, tick);
            }
            if into_clip < region.fade_in {
                gain *= into_clip as f32 / region.fade_in as f32;
            }
            let remaining = region.end - frame;
            if remaining < region.fade_out {
                gain *= remaining as f32 / region.fade_out as f32;
            }
            // Equal power across a comp boundary: sin in, cos out, their squares summing
            // to one at every frame of the crossfade.
            // A linear crossfade: straight lines summing to one.
            if into_clip < region.crossfade_in {
                let through = (into_clip as f32 + 0.5) / region.crossfade_in as f32;
                gain *= if region.linear_in {
                    through
                } else {
                    (through * std::f32::consts::FRAC_PI_2).sin()
                };
            }
            if remaining <= region.crossfade_out {
                let through = (region.crossfade_out - remaining) as f32 + 0.5;
                let through = through / region.crossfade_out as f32;
                gain *= if region.linear_out {
                    1.0 - through
                } else {
                    (through * std::f32::consts::FRAC_PI_2).cos()
                };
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
    use justice_core::{AudioClip, AudioTake, ClipId, Project, SampleRate, Tempo, TrackId};

    /// A project at 48 kHz and 120 bpm (one tick = 25 frames) with one audio track whose
    /// clip comps two constant files: take 0 plays 1.0, take 1 plays -0.5 (as 0.5 here).
    fn comped(edit: impl FnOnce(&mut AudioClip)) -> (Vec<AudioRegion>, Vec<f32>) {
        let mut project = Project::new(
            "Comp",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut clip = AudioClip::new(ClipId::new(2), "Voice", 0, 960, "a.wav");
        clip.add_take(AudioTake::at("Take 2", "b.wav", 0), None);
        edit(&mut clip);
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        let frames = 48_000;
        samples.insert(
            "a.wav",
            Arc::new(SampleBuffer::stereo(vec![1.0; frames], vec![1.0; frames])),
        );
        samples.insert(
            "b.wav",
            Arc::new(SampleBuffer::stereo(vec![0.5; frames], vec![0.5; frames])),
        );
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        render_add(&regions, 0, &mut left, &mut right);
        (regions, left)
    }

    /// One second of file under a clip two beats long, in a song that halves its tempo
    /// after the first beat (tick 960, frame 24 000).
    fn across_a_change(follow: bool) -> Vec<AudioRegion> {
        let mut project = Project::new(
            "Change",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 960,
            tempo: Tempo::new(60.0).expect("tempo"),
        }];
        let mut clip = AudioClip::new(ClipId::new(2), "Loop", 0, 1_920, "a.wav");
        clip.follow_tempo = follow;
        let mut track = Track::new(TrackId::new(1), "Loop", TrackKind::Audio);
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        let ramp: Vec<f32> = (0..48_000).map(|i| i as f32 / 48_000.0).collect();
        samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ramp.clone(), ramp)));
        regions(&project.tracks[0], &project, &mut samples)
    }

    #[test]
    fn a_clip_that_follows_the_tempo_plays_each_side_of_a_change_at_its_stretch() {
        let regions = across_a_change(true);
        assert_eq!(regions.len(), 2);
        // Before the change the file as it is; after it, drawn out twice as long, going on
        // from the frame the first part reached.
        // The two cross in 5 ms centred on the change.
        assert_eq!((regions[0].start, regions[0].end), (0, 24_120));
        assert_eq!(regions[0].buffer.len(), 48_000);
        assert_eq!((regions[1].start, regions[1].end), (23_880, 72_000));
        assert!(
            regions[1].buffer.len() > 90_000,
            "{}",
            regions[1].buffer.len()
        );
        // At the change, frame 24 000 of the file, stretched twice: 48 000.
        assert_eq!(regions[1].offset + (24_000 - regions[1].start), 48_000);
    }

    #[test]
    fn a_following_clip_cut_after_a_change_sounds_as_it_did_uncut() {
        let render = |cut: bool| {
            let mut project = Project::new(
                "Cut",
                SampleRate::new(48_000).expect("rate"),
                Tempo::new(120.0).expect("tempo"),
            );
            project.tempo_changes = vec![justice_core::TempoChange {
                tick: 960,
                tempo: Tempo::new(60.0).expect("tempo"),
            }];
            let clip = AudioClip::new(ClipId::new(2), "Loop", 0, 1_920, "a.wav");
            let mut track = Track::new(TrackId::new(1), "Loop", TrackKind::Audio);
            track.clips.push(Clip::Audio(clip));
            project.tracks.push(Arc::new(track));
            if cut {
                let ids = std::collections::BTreeSet::from([ClipId::new(2)]);
                let time = justice_core::Timing::of(&project);
                let (tracks, _) =
                    justice_core::arrange::split_clips(&project.tracks, &ids, 1_440, || 9, &time);
                project.tracks = tracks;
            }
            let mut samples = SampleCache::new(48_000);
            let ramp: Vec<f32> = (0..48_000).map(|i| i as f32 / 48_000.0).collect();
            samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ramp.clone(), ramp)));
            let regions = regions(&project.tracks[0], &project, &mut samples);
            let (mut left, mut right) = (vec![0.0; 72_000], vec![0.0; 72_000]);
            render_add(&regions, 0, &mut left, &mut right);
            left
        };
        let (whole, cut) = (render(false), render(true));
        // The cut at tick 1440 is frame 48 000; apart from its short fades, the same.
        for (frame, (a, b)) in whole.iter().zip(&cut).enumerate() {
            if frame.abs_diff(48_000) > 200 {
                assert!((a - b).abs() < 1e-3, "frame {frame}: {a} {b}");
            }
        }
    }

    #[test]
    fn the_volume_line_is_read_on_its_beats_across_a_change() {
        let mut project = Project::new(
            "Line",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 960,
            tempo: Tempo::new(60.0).expect("tempo"),
        }];
        let mut clip = AudioClip::new(ClipId::new(2), "Line", 0, 1_920, "a.wav");
        clip.follow_tempo = false;
        // Full until tick 1440, then silent: frame 48 000 (24 000 + 480 ticks at 50 frames).
        clip.gain_points = vec![
            justice_core::GainPoint { tick: 0, db: 0.0 },
            justice_core::GainPoint {
                tick: 1_440,
                db: 0.0,
            },
            justice_core::GainPoint {
                tick: 1_441,
                db: justice_core::GAIN_POINT_FLOOR_DB,
            },
        ];
        let mut track = Track::new(TrackId::new(1), "Line", TrackKind::Audio);
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        samples.insert(
            "a.wav",
            Arc::new(SampleBuffer::stereo(vec![1.0; 96_000], vec![1.0; 96_000])),
        );
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 72_000], vec![0.0; 72_000]);
        render_add(&regions, 0, &mut left, &mut right);
        assert!(left[47_900] > 0.9, "{}", left[47_900]);
        assert!(left[48_200] < 0.01, "{}", left[48_200]);
    }

    #[test]
    fn a_clip_that_keeps_its_speed_plays_on_through_a_change() {
        let regions = across_a_change(false);
        assert_eq!(regions.len(), 1);
        assert_eq!((regions[0].start, regions[0].end), (0, 72_000));
        assert_eq!(regions[0].buffer.len(), 48_000);
        assert_eq!(regions[0].offset, 0);
    }

    #[test]
    fn a_take_recorded_over_a_stretched_clip_plays_as_recorded() {
        let (regions, _) = comped(|clip| {
            clip.stretch = 2.0;
            clip.takes[1].stretch = 0.5;
            clip.takes[1].offset_frames = 1_000;
            clip.comp_range(0, 960, 0);
            clip.comp_range(480, 960, 1);
        });
        // The first take plays a file stretched to twice its length; the second its own.
        assert!(
            regions[0].buffer.len() > 90_000,
            "{}",
            regions[0].buffer.len()
        );
        assert_eq!(regions[1].buffer.len(), 48_000);
        assert_eq!(regions[1].offset, regions[1].clip_from + 1_000);
    }

    #[test]
    fn a_clip_cut_in_two_plays_on_without_a_dip() {
        let mut project = Project::new(
            "Cut",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip::new(
            ClipId::new(2),
            "Voice",
            0,
            960,
            "a.wav",
        )));
        let ids = std::collections::BTreeSet::from([ClipId::new(2)]);
        let (cut, _) = justice_core::arrange::split_clips(
            &[Arc::new(track)],
            &ids,
            480,
            || 9,
            &justice_core::Timing::steady(25.0),
        );
        project.tracks = cut;
        let mut samples = SampleCache::new(48_000);
        let ones = vec![1.0; 48_000];
        samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ones.clone(), ones)));
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 20_000], vec![0.0; 20_000]);
        render_add(&regions, 0, &mut left, &mut right);
        assert_eq!(regions.len(), 2);
        assert!(left.iter().all(|value| (value - 1.0).abs() < 1e-6));
    }

    #[test]
    fn two_takes_cross_where_a_clip_was_cut() {
        let mut project = Project::new(
            "Cut",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut clip = AudioClip::new(ClipId::new(2), "Voice", 0, 960, "a.wav");
        clip.add_take(AudioTake::at("Take 2", "b.wav", 0), None);
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips.push(Clip::Audio(clip));
        let ids = std::collections::BTreeSet::from([ClipId::new(2)]);
        let (mut cut, _) = justice_core::arrange::split_clips(
            &[Arc::new(track)],
            &ids,
            480,
            || 9,
            &justice_core::Timing::steady(25.0),
        );
        let Clip::Audio(second) = &mut Arc::make_mut(&mut cut[0]).clips[1] else {
            panic!("audio");
        };
        second.play_take_at(0, 0);
        project.tracks = cut;
        let mut samples = SampleCache::new(48_000);
        for (name, level) in [("a.wav", 1.0), ("b.wav", 0.5)] {
            let all = vec![level; 48_000];
            samples.insert(name, Arc::new(SampleBuffer::stereo(all.clone(), all)));
        }
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        render_add(&regions, 0, &mut left, &mut right);
        assert_eq!(regions[1].start, 12_000, "the cut stays");
        let around = &left[11_000..13_000];
        assert!(around.iter().all(|value| *value > 0.49), "no dip");
        assert!(
            around
                .windows(2)
                .all(|pair| (pair[0] - pair[1]).abs() < 0.01),
            "no step"
        );
        assert!((left[11_900] - 0.5).abs() < 1e-6 && (left[12_300] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_comp_crossfades_on_its_boundaries_without_moving_them() {
        // Take 0 from tick 480 (frame 12000) on.
        let (regions, out) = comped(|clip| clip.comp_range(480, 960, 0));
        assert_eq!(regions.len(), 2);
        assert_eq!(
            (regions[0].start, regions[1].end),
            (0, 24_000),
            "length kept"
        );
        let fade = (COMP_CROSSFADE_SECONDS * 48_000.0).round() as u64;
        assert_eq!(regions[0].end, 12_000 + fade / 2, "centred on the boundary");
        assert_eq!(regions[1].start, 12_000 - fade / 2);
        assert!((out[11_000] - 0.5).abs() < 1.0e-6 && (out[13_000] - 1.0).abs() < 1.0e-6);
        // Equal power: the two gains' squares sum to one through the crossfade.
        let first = (12_000 - fade / 2) as usize;
        for (frame, sample) in out.iter().enumerate().skip(first).take(fade as usize) {
            let into = (frame as u64 - regions[1].start) as f32 + 0.5;
            let gain_in = (into / fade as f32 * std::f32::consts::FRAC_PI_2).sin();
            let gain_out = (into / fade as f32 * std::f32::consts::FRAC_PI_2).cos();
            assert!((gain_in.powi(2) + gain_out.powi(2) - 1.0).abs() < 1.0e-5);
            let want = 1.0 * gain_in + 0.5 * gain_out;
            assert!((sample - want).abs() < 1.0e-5, "frame {frame}");
        }
    }

    #[test]
    fn a_segment_shorter_than_the_fade_fades_within_itself() {
        // Take 0 for 2 ticks (50 frames), shorter than the 240-frame crossfade.
        let (regions, out) = comped(|clip| clip.comp_range(480, 482, 0));
        assert_eq!(regions.len(), 3);
        let short = &regions[1];
        assert_eq!((short.start, short.end), (12_000 - 25, 12_050 + 25));
        assert!(short.crossfade_in + short.crossfade_out <= short.end - short.start);
        // Equal power over correlated signals peaks at sqrt(1² + 0.5²), never past it.
        assert!(
            out.iter()
                .all(|s| s.is_finite() && *s <= 1.25_f32.sqrt() + 1.0e-5)
        );
        assert!((out[11_000] - 0.5).abs() < 1.0e-6 && (out[13_000] - 0.5).abs() < 1.0e-6);
    }

    #[test]
    fn a_take_that_begins_later_is_silent_until_it_does() {
        // Take 2 begins 6000 frames into the clip.
        let (regions, out) = comped(|clip| {
            clip.takes[1] = AudioTake::at("Take 2", "b.wav", -6_000);
            clip.sync_from_comp();
        });
        assert_eq!(regions[0].start, 6_000);
        assert!(out[..6_000].iter().all(|s| *s == 0.0));
        assert!((out[7_000] - 0.5).abs() < 1.0e-6);
    }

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
            bends: Arc::from([]),
            fade_in: 0,
            fade_out: 0,
            buffer: Arc::new(SampleBuffer::stereo(vec![1.0; 300], vec![1.0; 300])),
            draw_out: 1.0,
            clip_from: 0,
            crossfade_in: 0,
            crossfade_out: 0,
            linear_in: false,
            linear_out: false,
            reverse: None,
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
            bends: Arc::from([]),
            fade_in: 0,
            fade_out: 0,
            draw_out: 1.0,
            buffer: Arc::new(SampleBuffer::stereo(
                (0..1_000).map(|i| i as f32).collect(),
                (0..1_000).map(|i| -(i as f32)).collect(),
            )),
            clip_from: 0,
            crossfade_in: 0,
            crossfade_out: 0,
            linear_in: false,
            linear_out: false,
            reverse: None,
        };
        let (mut left, mut right) = (vec![0.0; 64], vec![0.0; 64]);
        render_add(std::slice::from_ref(&region), 96, &mut left, &mut right);
        assert_eq!(&left[..4], &[0.0; 4]);
        assert_eq!(left[4], 10.0);
        assert_eq!(right[4], -10.0, "each channel keeps its own signal");
        assert_eq!(left[53], 59.0);
        assert_eq!(left[54], 0.0);
    }

    /// One clip of two ramps laid end to end on a track, and a cache that has their file.
    fn neighbours(stretch: f64) -> (Project, SampleCache) {
        let mut project = Project::new(
            "Two",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        for (id, start) in [(2, 0), (3, 480)] {
            let mut clip = AudioClip::new(ClipId::new(id), "Voice", start, 960, "a.wav");
            clip.stretch = stretch;
            track.clips.push(Clip::Audio(clip));
        }
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        let ramp: Vec<f32> = (0..48_000).map(|frame| frame as f32 / 48_000.0).collect();
        samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ramp.clone(), ramp)));
        (project, samples)
    }

    #[test]
    fn a_clip_stops_where_the_next_one_starts() {
        let (project, mut samples) = neighbours(1.0);
        let regions = regions(&project.tracks[0], &project, &mut samples);
        // Tick 480 is frame 12000; the second plays its whole length.
        assert_eq!((regions[0].start, regions[0].end), (0, 12_000));
        assert_eq!((regions[1].start, regions[1].end), (12_000, 36_000));
        assert!(regions[0].fade_out > 0, "the cut does not click");
    }

    #[test]
    fn a_clip_keeps_time_while_its_stretched_file_is_made() {
        let (project, mut samples) = neighbours(2.0);
        samples.defer_processing();
        let regions = regions(&project.tracks[0], &project, &mut samples);
        assert_eq!(samples.take_wanted().len(), 1, "it is asked for");
        let (mut left, mut right) = (vec![0.0; 8_000], vec![0.0; 8_000]);
        render_add(&regions, 0, &mut left, &mut right);
        // Frame 6001 of the stretched clip is halfway between the file's 3000 and 3001.
        assert!((left[6_001] - 3_000.5 / 48_000.0).abs() < 1.0e-5);
    }

    #[test]
    fn every_file_asked_for_counts_as_played_across_tempo_changes() {
        let (mut project, mut samples) = neighbours(1.25);
        // 97 is no neat share of 120: the stretches must agree to the bit.
        for (tick, bpm) in [(240, 97.0), (700, 90.0)] {
            project.tempo_changes.push(justice_core::TempoChange {
                tick,
                tempo: Tempo::new(bpm).expect("tempo"),
            });
        }
        let track = Arc::make_mut(&mut project.tracks[0]);
        for clip in &mut track.clips {
            if let Clip::Audio(audio) = clip {
                audio.follow_tempo = true;
            }
        }
        samples.defer_processing();
        let _ = regions(&project.tracks[0], &project, &mut samples);
        // Dropped here, a file is never made and the clip stays at the wrong pitch.
        samples.keep_processed_for(&project);
        let wanted = samples.take_wanted();
        assert_eq!(wanted.len(), 4, "{wanted:?}");
        assert!(wanted.iter().all(|key| is_played(key, &project)));
        // At one tempo the sections' files are not played any more.
        project.tempo_changes.clear();
        let played = wanted.iter().filter(|key| is_played(key, &project));
        assert!(played.count() <= 1);
    }

    /// Two clips end to end at 48 kHz and 120 bpm (a tick is 25 frames): "a" plays 1.0 over
    /// ticks 0..480 (frames 0..12 000), "b" plays 0.5 from there to tick 960.
    fn end_to_end(
        edit: impl FnOnce(&mut AudioClip, &mut AudioClip),
    ) -> (Vec<AudioRegion>, Vec<f32>) {
        let mut project = Project::new(
            "Cross",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut a = AudioClip::new(ClipId::new(2), "A", 0, 480, "a.wav");
        let mut b = AudioClip::new(ClipId::new(3), "B", 480, 480, "b.wav");
        edit(&mut a, &mut b);
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips.push(Clip::Audio(a));
        track.clips.push(Clip::Audio(b));
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        let frames = 48_000;
        samples.insert(
            "a.wav",
            Arc::new(SampleBuffer::stereo(vec![1.0; frames], vec![1.0; frames])),
        );
        samples.insert(
            "b.wav",
            Arc::new(SampleBuffer::stereo(vec![0.5; frames], vec![0.5; frames])),
        );
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        render_add(&regions, 0, &mut left, &mut right);
        (regions, left)
    }

    fn crossfade(ms: f32, curve: justice_core::FadeCurve) -> justice_core::Crossfade {
        justice_core::Crossfade { ms, curve }
    }

    #[test]
    fn without_a_crossfade_the_clip_before_stops_where_the_next_starts() {
        let (regions, out) = end_to_end(|_, _| {});
        assert_eq!(regions[0].end, 12_000);
        assert_eq!(regions[1].crossfade_in, 0);
        assert!((out[12_240] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn an_equal_power_crossfade_plays_the_clip_before_on_under_the_next() {
        use justice_core::FadeCurve;
        let (regions, out) =
            end_to_end(|_, b| b.crossfade = crossfade(10.0, FadeCurve::EqualPower));
        assert_eq!(regions[0].end, 12_480);
        assert_eq!(
            (regions[0].crossfade_out, regions[1].crossfade_in),
            (480, 480)
        );
        // Half way: both at cos(π/4) = sin(π/4).
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!((out[12_240] - half * 1.5).abs() < 0.01, "{}", out[12_240]);
        assert!(
            (out[12_600] - 0.5).abs() < 1e-6,
            "after it only the next clip"
        );
        assert!(
            (out[11_000] - 1.0).abs() < 1e-6,
            "before it only the clip before"
        );
    }

    #[test]
    fn a_linear_crossfade_runs_straight() {
        use justice_core::FadeCurve;
        let (regions, out) = end_to_end(|_, b| b.crossfade = crossfade(10.0, FadeCurve::Linear));
        assert!(regions[0].linear_out && regions[1].linear_in);
        assert!((out[12_240] - 0.75).abs() < 0.01, "{}", out[12_240]);
    }

    #[test]
    fn inside_a_crossfade_it_wins_over_the_clips_own_fades() {
        use justice_core::FadeCurve;
        let (regions, _) = end_to_end(|a, b| {
            a.fade_out_ms = 50.0;
            b.fade_in_ms = 50.0;
            b.crossfade = crossfade(10.0, FadeCurve::EqualPower);
        });
        assert_eq!((regions[0].fade_out, regions[1].fade_in), (0, 0));
        let (plain, _) = end_to_end(|a, b| {
            a.fade_out_ms = 50.0;
            b.fade_in_ms = 50.0;
        });
        assert_eq!((plain[0].fade_out, plain[1].fade_in), (2_400, 2_400));
    }

    #[test]
    fn a_changed_crossfade_does_not_carry_on() {
        use justice_core::FadeCurve;
        let (before, _) = end_to_end(|_, b| b.crossfade = crossfade(10.0, FadeCurve::EqualPower));
        let (after, _) = end_to_end(|_, b| b.crossfade = crossfade(10.0, FadeCurve::Linear));
        assert!(carries_on((&before, 12_100), (&before, 12_100)));
        assert!(!carries_on((&before, 12_100), (&after, 12_100)));
    }
    #[test]
    fn clips_pair_by_start_even_when_stored_out_of_order() {
        use justice_core::FadeCurve;
        let (regions, _) = end_to_end(|a, b| {
            // Swap what they are: b first in the list, starting later.
            std::mem::swap(a, b);
            a.crossfade = crossfade(10.0, FadeCurve::EqualPower);
        });
        let later = regions.iter().find(|r| r.start == 12_000).expect("later");
        assert_eq!(later.crossfade_in, 480);
    }

    #[test]
    fn a_short_clip_with_a_crossfade_at_both_ends_keeps_them_apart() {
        use justice_core::FadeCurve;
        let mut project = Project::new(
            "Short",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        // a 0..480, b 480..500 (500 frames), c from 500; both crossfades 10 ms (480 frames).
        let a = AudioClip::new(ClipId::new(2), "A", 0, 480, "a.wav");
        let mut b = AudioClip::new(ClipId::new(3), "B", 480, 20, "b.wav");
        let mut c = AudioClip::new(ClipId::new(4), "C", 500, 480, "a.wav");
        b.crossfade = crossfade(10.0, FadeCurve::EqualPower);
        c.crossfade = crossfade(10.0, FadeCurve::EqualPower);
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips = vec![Clip::Audio(a), Clip::Audio(b), Clip::Audio(c)];
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        for name in ["a.wav", "b.wav"] {
            samples.insert(
                name,
                Arc::new(SampleBuffer::stereo(vec![0.5; 48_000], vec![0.5; 48_000])),
            );
        }
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let b = &regions[1];
        // b fades in over its own 500 frames at most, and out after its end, into c.
        assert_eq!(b.crossfade_in, 480);
        assert_eq!((b.start, b.end - b.crossfade_out), (12_000, 12_500));
        assert!(b.crossfade_in <= 12_500 - b.start);
        let (mut left, mut right) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        render_add(&regions, 0, &mut left, &mut right);
        assert!(left.iter().all(|s| s.is_finite() && *s <= 1.0));
    }

    /// One track at 48 kHz and 120 bpm (a tick is 25 frames) over a ramp file (frame n plays
    /// n / 48 000) with the clips `clips` makes, rendered from frame 0 for `frames`.
    fn over_a_ramp(
        clips: Vec<AudioClip>,
        frames: usize,
        defer: bool,
    ) -> (Vec<AudioRegion>, Vec<f32>) {
        let mut project = Project::new(
            "Back",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips = clips.into_iter().map(Clip::Audio).collect();
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        if defer {
            samples.defer_processing();
        }
        let ramp: Vec<f32> = (0..48_000).map(|frame| frame as f32 / 48_000.0).collect();
        samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ramp.clone(), ramp)));
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        render_add(&regions, 0, &mut left, &mut right);
        (regions, left)
    }

    fn reversed(id: u64, start: u64, length: u64, offset: u64) -> AudioClip {
        let mut clip = AudioClip::new(ClipId::new(id), "Back", start, length, "a.wav");
        clip.offset_frames = offset;
        clip.reversed = true;
        clip
    }

    #[test]
    fn a_reversed_clip_plays_its_part_of_the_file_backwards() {
        // Ticks 0..480 are frames 0..12 000; from file frame 12 999 down to 1000.
        let (_, left) = over_a_ramp(vec![reversed(2, 0, 480, 12_999)], 12_000, false);
        let at = |frame: f32| frame / 48_000.0;
        // Past the edge fades: frame 200 reads file frame 12 999 - 200.
        assert!((left[200] - at(12_799.0)).abs() < 1.0e-6);
        assert!((left[11_000] - at(1_999.0)).abs() < 1.0e-6);
    }

    #[test]
    fn a_reversed_clip_cut_in_two_sounds_as_it_did_whole() {
        let (_, whole) = over_a_ramp(vec![reversed(2, 0, 960, 23_999)], 24_000, false);
        // Split at tick 480: the second piece starts 12 000 frames earlier in the file.
        let (regions, cut) = over_a_ramp(
            vec![reversed(2, 0, 480, 23_999), reversed(3, 480, 480, 11_999)],
            24_000,
            false,
        );
        assert_eq!(regions[0].fade_out, 0, "they play on across the cut");
        for frame in 100..23_900 {
            assert!((whole[frame] - cut[frame]).abs() < 1.0e-6, "frame {frame}");
        }
    }

    #[test]
    fn a_crossfade_out_of_a_reversed_clip_is_silent_before_the_file() {
        // The reversed clip reads file frames 11 999 down to 0; its crossfade would read on
        // below 0, where the file has nothing: the crossfade gets no room.
        let mut after = AudioClip::new(ClipId::new(3), "After", 480, 480, "a.wav");
        after.crossfade = justice_core::Crossfade {
            ms: 50.0,
            curve: justice_core::FadeCurve::EqualPower,
        };
        let (regions, left) =
            over_a_ramp(vec![reversed(2, 0, 480, 0), after.clone()], 24_000, false);
        assert_eq!(
            regions[0].end, 12_000,
            "nothing before the file to play on with"
        );
        assert!(left.iter().all(|value| value.is_finite()));
        // With sound before its part of the file, it plays on backwards under the next.
        let (regions, left) = over_a_ramp(vec![reversed(2, 0, 480, 17_999), after], 24_000, false);
        assert_eq!(regions[0].end, 12_000 + 2_400, "50 ms");
        // A moment into the crossfade the clip before reads file frame 17 999 - 12 100.
        let before = regions[0].clone();
        let (mut l, mut r) = (vec![0.0; 1], vec![0.0; 1]);
        render_add(std::slice::from_ref(&before), 12_100, &mut l, &mut r);
        let expected = 5_899.0 / 48_000.0;
        assert!(l[0] > 0.0 && l[0] < expected, "faded down from {expected}");
        assert!(left[12_100] > 0.0);
    }

    #[test]
    fn a_stretched_reversed_clip_reads_its_stretched_file_backwards() {
        let mut clip = reversed(2, 0, 480, 6_000);
        clip.stretch = 2.0;
        let (_, left) = over_a_ramp(vec![clip], 12_000, true);
        // From stretched frame 12 000 (file 6000), drawn out twice: frame 1001 reads stretched
        // 10 999, halfway between file frames 5499 and 5500.
        assert!((left[1_001] - 5_499.5 / 48_000.0).abs() < 1.0e-5);
    }

    #[test]
    fn reversed_clips_play_the_same_in_blocks_of_64() {
        let clips = vec![reversed(2, 0, 480, 20_000), reversed(3, 480, 480, 8_000)];
        let (regions, whole) = over_a_ramp(clips, 24_000, false);
        let (mut left, mut right) = (vec![0.0; 24_000], vec![0.0; 24_000]);
        for start in (0..24_000).step_by(64) {
            let end = (start + 64).min(24_000);
            render_add(
                &regions,
                start as u64,
                &mut left[start..end],
                &mut right[start..end],
            );
        }
        assert_eq!(left, whole);
    }

    #[test]
    fn reversing_does_not_carry_on() {
        let (forwards, _) = over_a_ramp(
            vec![AudioClip::new(ClipId::new(2), "F", 0, 480, "a.wav")],
            10,
            false,
        );
        let (backwards, _) = over_a_ramp(vec![reversed(2, 0, 480, 12_000)], 10, false);
        assert!(!carries_on((&forwards, 6_000), (&backwards, 6_000)));
        assert!(carries_on((&backwards, 6_000), (&backwards, 6_000)));
    }

    #[test]
    fn a_clip_starts_at_its_moment_of_the_file_on_a_device_at_another_rate() {
        // The song at 44.1 kHz, the engine (and its files) at 48 kHz.
        let mut project = Project::new(
            "Rates",
            SampleRate::new(44_100).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut clip = AudioClip::new(ClipId::new(2), "Late", 0, 960, "a.wav");
        // One second into the file, in the song's frames.
        clip.offset_frames = 44_100;
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.clips = vec![Clip::Audio(clip)];
        project.tracks.push(Arc::new(track));
        let mut samples = SampleCache::new(48_000);
        let ramp: Vec<f32> = (0..96_000).map(|frame| frame as f32 / 96_000.0).collect();
        samples.insert("a.wav", Arc::new(SampleBuffer::stereo(ramp.clone(), ramp)));
        let regions = regions(&project.tracks[0], &project, &mut samples);
        let (mut left, mut right) = (vec![0.0; 2_000], vec![0.0; 2_000]);
        render_add(&regions, 0, &mut left, &mut right);
        // Past the edge fade, frame 1000 at 48 kHz is one second and 1000 frames in.
        assert!(
            (left[1_000] - 49_000.0 / 96_000.0).abs() < 1.0e-5,
            "{}",
            left[1_000]
        );
        // And it lasts its beat at 120 bpm: half a second at the engine's rate.
        assert_eq!(regions[0].end - regions[0].start, 24_000);
    }
}
