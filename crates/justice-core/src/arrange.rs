//! Arrangement editing as plain functions over a track list: the arrangement view builds an
//! [`crate::Edit::SetTracks`] from their result. Each takes the tracks as they were when the
//! gesture started, so a drag recomputes from the same base on every pointer move.

use crate::{Clip, ClipId, MidiClip, NoteId, Track, TrackId};
use std::{collections::BTreeSet, sync::Arc};

pub mod glue;

/// The lane holding a clip, and the clip.
#[must_use]
pub fn find(tracks: &[Arc<Track>], id: ClipId) -> Option<(usize, &Clip)> {
    tracks.iter().enumerate().find_map(|(lane, track)| {
        track
            .clips
            .iter()
            .find(|clip| clip.id() == id)
            .map(|clip| (lane, clip))
    })
}

/// The clip on a lane under a tick, the last drawn (topmost) first.
#[must_use]
pub fn clip_at(tracks: &[Arc<Track>], lane: usize, tick: u64) -> Option<&Clip> {
    tracks
        .get(lane)?
        .clips
        .iter()
        .rev()
        .find(|clip| (clip.start_tick()..clip.end_tick()).contains(&tick))
}

fn set_start(clip: &mut Clip, tick: u64) {
    match clip {
        Clip::Midi(clip) => clip.start_tick = tick,
        Clip::Audio(clip) => clip.start_tick = tick,
    }
}

fn set_length(clip: &mut Clip, ticks: u64) {
    match clip {
        Clip::Midi(clip) => clip.length_ticks = ticks,
        Clip::Audio(clip) => clip.length_ticks = ticks,
    }
}

fn sort(track: &mut Track) {
    track
        .clips
        .sort_by_key(|clip| (clip.start_tick(), clip.id()));
}

/// A copy of a clip with a new id, and new ids for its notes: ids are unique in a project.
#[must_use]
pub fn copy_clip(clip: &Clip, mut alloc: impl FnMut() -> u64) -> Clip {
    match clip {
        Clip::Midi(midi) => {
            let notes = midi
                .notes
                .iter()
                .map(|note| crate::Note {
                    id: NoteId::new(alloc()),
                    ..note.clone()
                })
                .collect();
            Clip::Midi(MidiClip {
                id: ClipId::new(alloc()),
                notes: Arc::new(notes),
                ..midi.clone()
            })
        }
        Clip::Audio(audio) => Clip::Audio(crate::AudioClip {
            id: ClipId::new(alloc()),
            ..audio.clone()
        }),
    }
}

/// Adds a clip to a lane.
#[must_use]
pub fn add_clip(base: &[Arc<Track>], lane: usize, clip: Clip) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    if let Some(track) = tracks.get_mut(lane) {
        let track = Arc::make_mut(track);
        track.clips.push(clip);
        sort(track);
    }
    tracks
}

/// Removes clips.
#[must_use]
pub fn remove_clips(base: &[Arc<Track>], selected: &BTreeSet<ClipId>) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        if track.clips.iter().any(|clip| selected.contains(&clip.id())) {
            Arc::make_mut(track)
                .clips
                .retain(|clip| !selected.contains(&clip.id()));
        }
    }
    tracks
}

/// Whether moving the selected clips by `lanes` keeps them all off return tracks (which
/// play no clips). Lanes past the track list count as allowed: the move clamps them.
#[must_use]
pub fn lanes_take_clips(base: &[Arc<Track>], selected: &BTreeSet<ClipId>, lanes: i32) -> bool {
    base.iter()
        .enumerate()
        .filter(|(_, track)| track.clips.iter().any(|clip| selected.contains(&clip.id())))
        .all(|(lane, _)| {
            let target = lane as i64 + i64::from(lanes);
            usize::try_from(target)
                .ok()
                .and_then(|target| base.get(target))
                .is_none_or(|track| {
                    !matches!(track.kind, crate::TrackKind::Bus | crate::TrackKind::Group)
                })
        })
}

/// Moves clips as a block by `ticks` and `lanes`, clamped so that none starts before zero or
/// leaves the track list. A move that would put a clip on a return keeps them on their lanes.
#[must_use]
pub fn move_clips(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    ticks: i64,
    lanes: i32,
    time: &crate::Timing,
) -> Vec<Arc<Track>> {
    let moving: Vec<(usize, &Clip)> = base
        .iter()
        .enumerate()
        .flat_map(|(lane, track)| track.clips.iter().map(move |clip| (lane, clip)))
        .filter(|(_, clip)| selected.contains(&clip.id()))
        .collect();
    let Some(earliest) = moving.iter().map(|(_, clip)| clip.start_tick()).min() else {
        return base.to_vec();
    };
    let ticks = ticks.max(-(earliest as i64));
    let (top, bottom) = moving
        .iter()
        .fold((usize::MAX, 0), |(top, bottom), (lane, _)| {
            (top.min(*lane), bottom.max(*lane))
        });
    let last = base.len().saturating_sub(1) as i64;
    let lanes = i64::from(lanes).clamp(-(top as i64), last - bottom as i64);
    let lanes = if lanes_take_clips(base, selected, lanes as i32) {
        lanes
    } else {
        0
    };

    let mut tracks = remove_clips(base, selected);
    for (lane, clip) in moving {
        let mut clip = clip.clone();
        let from = clip.start_tick();
        let start = (from as i64 + ticks) as u64;
        set_start(&mut clip, start);
        // Under another tempo there: stretched, or given the ticks its seconds take.
        if let Clip::Audio(audio) = &mut clip {
            audio.retime(from, time, time);
        }
        let track = Arc::make_mut(&mut tracks[(lane as i64 + lanes) as usize]);
        track.clips.push(clip);
    }
    for track in &mut tracks {
        if track
            .clips
            .windows(2)
            .any(|pair| (pair[0].start_tick(), pair[0].id()) > (pair[1].start_tick(), pair[1].id()))
        {
            sort(Arc::make_mut(track));
        }
    }
    tracks
}

/// Changes the length of clips by `ticks`, each at least `min_length` long. A reversed audio
/// clip reads backwards from its start frame, so it grows only as far as its file's start.
#[must_use]
pub fn resize_clips(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    ticks: i64,
    min_length: u64,
    time: &crate::Timing,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        if !track.clips.iter().any(|clip| selected.contains(&clip.id())) {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            if selected.contains(&clip.id()) {
                let mut length = (clip.length_ticks() as i64 + ticks).max(min_length as i64);
                if let Clip::Audio(audio) = clip
                    && audio.reversed
                {
                    // Frames up to and with its start frame, at its stretch, in ticks.
                    let most = ((audio.offset_frames + 1) as f64 * audio.source_stretch()
                        / time
                            .frames_per_tick_at(audio.start_tick)
                            .max(f64::MIN_POSITIVE))
                    .floor() as i64;
                    length = length.min(most.max(audio.length_ticks as i64));
                }
                set_length(clip, length as u64);
            }
        }
    }
    tracks
}

/// Moves the starts of clips by `ticks`, their ends staying: later shortens them, earlier
/// uncovers more. A MIDI clip's notes keep their place in the song: notes before the new
/// start go, and one that crosses it starts there. An audio clip starts as far into its
/// file as its start moved (never before the file's start), with its volume line and its
/// fade-out where they were. Each stays at least `min_length` long and starts at or after 0.
#[must_use]
pub fn trim_starts(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    ticks: i64,
    min_length: u64,
    time: &crate::Timing,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        if !track.clips.iter().any(|clip| selected.contains(&clip.id())) {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            if !selected.contains(&clip.id()) {
                continue;
            }
            let (start, end) = (clip.start_tick() as i64, clip.end_tick() as i64);
            // Earliest: the song's start, and for audio the file's start.
            let earliest = match clip {
                // Backwards, an earlier start plays later in the file: on to its end, then
                // silence.
                Clip::Audio(audio) if audio.reversed => 0,
                Clip::Audio(audio) => {
                    let before = (audio.offset_frames as f64 * audio.source_stretch()
                        / time
                            .frames_per_tick_at(audio.start_tick)
                            .max(f64::MIN_POSITIVE))
                    .floor() as i64;
                    (start - before).max(0)
                }
                Clip::Midi(_) => 0,
            };
            let latest = end - min_length.max(1) as i64;
            if latest < earliest {
                continue;
            }
            let new_start = (start + ticks).clamp(earliest, latest.max(earliest));
            let moved = new_start - start;
            if moved == 0 {
                continue;
            }
            match clip {
                Clip::Midi(midi) => {
                    midi.start_tick = new_start as u64;
                    midi.length_ticks = (end - new_start) as u64;
                    midi.controls = trimmed_lanes(&midi.controls, moved, midi.length_ticks);
                    midi.notes = Arc::new(
                        midi.notes
                            .iter()
                            .filter(|note| (note.start_tick + note.duration_ticks) as i64 > moved)
                            .map(|note| {
                                let from = note.start_tick as i64 - moved;
                                let cut = (-from).max(0);
                                crate::Note {
                                    start_tick: from.max(0) as u64,
                                    duration_ticks: (note.duration_ticks as i64 - cut).max(1)
                                        as u64,
                                    ..note.clone()
                                }
                            })
                            .collect(),
                    );
                }
                Clip::Audio(audio) => {
                    let length = (end - new_start) as u64;
                    audio.length_ticks = length;
                    audio.shift_start(moved, start as u64, time);
                    audio.gain_points = if moved > 0 {
                        audio.points_between(moved as u64, length)
                    } else {
                        audio
                            .gain_points
                            .iter()
                            .map(|point| crate::GainPoint {
                                tick: point.tick + (-moved) as u64,
                                db: point.db,
                            })
                            .collect()
                    };
                    audio.start_tick = new_start as u64;
                    audio.length_ticks = length;
                    audio.restretch(start as u64, time);
                }
            }
        }
    }
    tracks
}

/// Stretches clips by `ticks` at their ends (at least `min_length` long): the content
/// stretches with them. An audio clip plays the same part of its file slower or faster,
/// at the same pitch (within [`crate::STRETCH_RANGE`], which may stop it short); a MIDI
/// clip's notes move and lengthen in proportion. Volume points keep their place.
#[must_use]
pub fn stretch_clips(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    ticks: i64,
    min_length: u64,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        if !track.clips.iter().any(|clip| selected.contains(&clip.id())) {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            if !selected.contains(&clip.id()) {
                continue;
            }
            let old = clip.length_ticks().max(1);
            let wanted = (old as i64 + ticks).max(min_length.max(1) as i64) as u64;
            let factor = wanted as f64 / old as f64;
            match clip {
                Clip::Audio(audio) => {
                    audio.stretch_to(audio.stretch * factor);
                }
                Clip::Midi(midi) => {
                    midi.length_ticks = wanted;
                    midi.controls = midi
                        .controls
                        .iter()
                        .map(|lane| {
                            let mut out = crate::controls::ControlLane::new(lane.control);
                            for point in &lane.points {
                                // Two on one tick: the later stays (put replaces).
                                out.put((point.tick as f64 * factor).round() as u64, point.value);
                            }
                            out
                        })
                        .collect();
                    midi.notes = Arc::new(
                        midi.notes
                            .iter()
                            .map(|note| crate::Note {
                                start_tick: (note.start_tick as f64 * factor).round() as u64,
                                duration_ticks: ((note.duration_ticks as f64 * factor).round()
                                    as u64)
                                    .max(1),
                                ..note.clone()
                            })
                            .collect(),
                    );
                }
            }
        }
    }
    tracks
}

/// The tracks after the tempo goes from `from` to `to`: an audio clip that follows it is
/// stretched to stay on the same beats (within [`crate::STRETCH_RANGE`]; past that it ends
/// early or late); any other keeps its speed, so its length in ticks changes. Clips keep
/// where they start. Tracks without audio clips are shared.
#[must_use]
pub fn follow_tempo(base: &[Arc<Track>], from: crate::Tempo, to: crate::Tempo) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    if from == to {
        return tracks;
    }
    // How many more ticks the same seconds are.
    let faster = to.bpm() / from.bpm();
    for track in &mut tracks {
        if !track
            .clips
            .iter()
            .any(|clip| matches!(clip, Clip::Audio(_)))
        {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            let Clip::Audio(audio) = clip else {
                continue;
            };
            let factor = if audio.follow_tempo {
                let (shortest, longest) = audio.stretch_range();
                let wanted = audio.stretch / faster;
                let mut stretch = wanted.max(shortest).min(longest);
                // Back at the tempo it was made at, the file plays as it is.
                if (stretch - 1.0).abs() < 1e-9 {
                    stretch = 1.0;
                }
                audio.stretch = stretch;
                stretch / wanted
            } else {
                faster
            };
            audio.scale_ticks(factor);
        }
    }
    tracks
}

/// The tracks after the song's time goes from the map `from` to `to`, as
/// [`follow_tempo`] with one tempo: an audio clip that follows the tempo is stretched for
/// the tempo where it starts (where the tempo changes inside it, the engine plays each
/// stretch at its own); any other keeps its speed, so its length in ticks is the same
/// seconds under the new map. Clips keep where they start.
#[must_use]
pub fn follow_time(
    base: &[Arc<Track>],
    from: &crate::TempoMap,
    to: &crate::TempoMap,
) -> Vec<Arc<Track>> {
    if from == to {
        return base.to_vec();
    }
    if from.is_steady() && to.is_steady() {
        return follow_tempo(base, from.tempo_at(0.0), to.tempo_at(0.0));
    }
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        if !track
            .clips
            .iter()
            .any(|clip| matches!(clip, Clip::Audio(_)))
        {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            if let Clip::Audio(audio) = clip {
                audio.retime_in(audio.start_tick, from, to);
            }
        }
    }
    tracks
}

/// [`follow_time`] for a change of the song's first tempo, from `from` to `to`, with its
/// later changes as they are: what setting the tempo does to the audio clips.
#[must_use]
pub fn follow_first_tempo(
    base: &[Arc<Track>],
    project: &crate::Project,
    from: crate::Tempo,
    to: crate::Tempo,
) -> Vec<Arc<Track>> {
    let mut before = crate::SongTime::of(project);
    before.tempo = from;
    let mut after = before.clone();
    after.tempo = to;
    follow_time(base, &before.map(), &after.map())
}

/// Copies of clips, in place over their originals: the copies are what a duplicating drag
/// then moves. Returns the tracks and each original with its copy's id.
#[must_use]
pub fn copy_in_place(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Arc<Track>>, Vec<(ClipId, ClipId)>) {
    let mut tracks = base.to_vec();
    let mut pairs = Vec::new();
    for track in &mut tracks {
        let copies: Vec<Clip> = track
            .clips
            .iter()
            .filter(|clip| selected.contains(&clip.id()))
            .map(|clip| {
                let copy = copy_clip(clip, &mut alloc);
                pairs.push((clip.id(), copy.id()));
                copy
            })
            .collect();
        if !copies.is_empty() {
            let track = Arc::make_mut(track);
            track.clips.extend(copies);
            sort(track);
        }
    }
    (tracks, pairs)
}

/// Duplicates clips right after themselves (Ctrl+D): the copies, as a block, start where the
/// block ends. Returns the tracks and the copies' ids.
#[must_use]
pub fn duplicate_after(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    alloc: impl FnMut() -> u64,
    time: &crate::Timing,
) -> (Vec<Arc<Track>>, Vec<(ClipId, ClipId)>) {
    let chosen = || {
        base.iter()
            .flat_map(|track| track.clips.iter())
            .filter(|clip| selected.contains(&clip.id()))
    };
    let (Some(start), Some(end)) = (
        chosen().map(Clip::start_tick).min(),
        chosen().map(Clip::end_tick).max(),
    ) else {
        return (base.to_vec(), Vec::new());
    };
    let (tracks, pairs) = copy_in_place(base, selected, alloc);
    let copies: BTreeSet<ClipId> = pairs.iter().map(|(_, copy)| *copy).collect();
    (
        move_clips(&tracks, &copies, (end - start) as i64, 0, time),
        pairs,
    )
}

/// A MIDI clip's lanes after its start moved `moved` ticks (later when positive), `length`
/// ticks long now: they keep their place in the song. Moved earlier, the first value holds
/// over the uncovered part.
fn trimmed_lanes(
    lanes: &[crate::controls::ControlLane],
    moved: i64,
    length: u64,
) -> Vec<crate::controls::ControlLane> {
    lanes
        .iter()
        .map(|lane| {
            if moved >= 0 {
                let from = moved as u64;
                lane.between(from, from + length.max(1))
            } else {
                let mut out = lane.clone();
                for point in &mut out.points {
                    point.tick += moved.unsigned_abs();
                }
                out
            }
        })
        .collect()
}

/// The part of a MIDI clip from `cut` ticks into it onwards, as a clip of its own starting
/// there: notes that began before the cut are left out, the rest move with it.
fn tail(clip: &MidiClip, cut: u64) -> MidiClip {
    let notes = clip
        .notes
        .iter()
        .filter(|note| note.start_tick >= cut)
        .map(|note| crate::Note {
            start_tick: note.start_tick - cut,
            ..note.clone()
        })
        .collect();
    MidiClip {
        start_tick: clip.start_tick + cut,
        length_ticks: clip.length_ticks.saturating_sub(cut),
        notes: Arc::new(notes),
        controls: clip
            .controls
            .iter()
            .map(|lane| lane.between(cut, clip.length_ticks.max(cut + 1)))
            .collect(),
        ..clip.clone()
    }
}

/// Splits the clips in `selected` that `at` falls inside (not on their edges) into two:
/// the first keeps its id and ends at `at`, the second is a new clip (ids from `alloc`) from
/// `at` to the old end. A MIDI clip's notes go to the part they start in; notes that run
/// past the cut end there. An audio clip's second part plays on from the same moment of the
/// file, with its share of the volume line. Returns the tracks and the new clips' ids.
#[must_use]
pub fn split_clips(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    at: u64,
    mut alloc: impl FnMut() -> u64,
    time: &crate::Timing,
) -> (Vec<Arc<Track>>, Vec<ClipId>) {
    let mut tracks = base.to_vec();
    let mut made = Vec::new();
    for track in &mut tracks {
        let inside = |clip: &Clip| {
            selected.contains(&clip.id()) && clip.start_tick() < at && at < clip.end_tick()
        };
        if !track.clips.iter().any(inside) {
            continue;
        }
        let mut clips = Vec::with_capacity(track.clips.len() + 1);
        for clip in &track.clips {
            if !inside(clip) {
                clips.push(clip.clone());
                continue;
            }
            let into = at - clip.start_tick();
            match clip {
                Clip::Midi(midi) => {
                    let mut first = midi.clone();
                    first.length_ticks = into;
                    first.controls = midi
                        .controls
                        .iter()
                        .map(|lane| lane.between(0, into))
                        .collect();
                    first.notes = Arc::new(
                        midi.notes
                            .iter()
                            .filter(|note| note.start_tick < into)
                            .map(|note| crate::Note {
                                duration_ticks: note
                                    .duration_ticks
                                    .min(into - note.start_tick)
                                    .max(1),
                                ..note.clone()
                            })
                            .collect(),
                    );
                    let second = copy_clip(&Clip::Midi(tail(midi, into)), &mut alloc);
                    made.push(second.id());
                    clips.push(Clip::Midi(first));
                    clips.push(second);
                }
                Clip::Audio(audio) => {
                    let rest = audio.length_ticks - into;
                    let mut first = audio.clone();
                    first.length_ticks = into;
                    first.sync_from_comp();
                    first.gain_points = audio.points_between(0, into);
                    first.fade_out_ms = 0.0;
                    let mut second = audio.clone();
                    second.start_tick = at;
                    second.length_ticks = rest;
                    second.shift_start(into as i64, audio.start_tick, time);
                    second.restretch(audio.start_tick, time);
                    second.gain_points = audio.points_between(into, rest);
                    second.fade_in_ms = 0.0;
                    // It carries on from the first half: no crossfade from it.
                    second.crossfade = crate::Crossfade::default();
                    let second = copy_clip(&Clip::Audio(second), &mut alloc);
                    made.push(second.id());
                    clips.push(Clip::Audio(first));
                    clips.push(second);
                }
            }
        }
        let track = Arc::make_mut(track);
        track.clips = clips;
        sort(track);
    }
    (tracks, made)
}

/// Records over part of track `index`: the audio clips there are cut at the ends of
/// `from..to`, and each piece inside gets the new takes, the one at `plays` playing; what
/// was empty becomes new clips named `name`. `take_at` gives the takes for a clip starting
/// that many ticks after `from`. No clip shorter than `sliver` ticks is made: a recording
/// that ends that close to a clip's edge ends on it, and what a cut would leave of an older
/// clip goes. Returns the tracks and the clips that hold the recording.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn record_over(
    base: &[Arc<Track>],
    index: usize,
    (recorded_from, to): (u64, u64),
    sliver: u64,
    name: &str,
    plays: usize,
    take_at: impl Fn(u64) -> Vec<crate::AudioTake>,
    mut alloc: impl FnMut() -> u64,
    time: &crate::Timing,
) -> (Vec<Arc<Track>>, BTreeSet<ClipId>) {
    // Only ever shorter than what was recorded: past its end there may be another pass.
    let edges = || {
        let clips = base[index].clips.iter();
        clips.flat_map(|clip| [clip.start_tick(), clip.end_tick()])
    };
    let start = edges()
        .filter(|edge| (recorded_from..=recorded_from + sliver).contains(edge))
        .max();
    let end = edges()
        .filter(|edge| (to.saturating_sub(sliver)..=to).contains(edge))
        .min();
    let (from, to) = match (start.unwrap_or(recorded_from), end.unwrap_or(to)) {
        (from, to) if from < to => (from, to),
        _ => (recorded_from, to),
    };
    let under = |tracks: &[Arc<Track>]| -> BTreeSet<ClipId> {
        tracks[index]
            .clips
            .iter()
            .filter(|clip| clip.start_tick() < to && from < clip.end_tick())
            .map(Clip::id)
            .collect()
    };
    let (tracks, _) = split_clips(base, &under(base), from, &mut alloc, time);
    let (mut tracks, _) = split_clips(&tracks, &under(&tracks), to, &mut alloc, time);
    let mut placed = under(&tracks);
    let track = Arc::make_mut(&mut tracks[index]);
    let whole = |clip: &Clip| {
        let mut before = base[index].clips.iter();
        before.any(|b| (b.start_tick(), b.end_tick()) == (clip.start_tick(), clip.end_tick()))
    };
    track.clips.retain(|clip| {
        placed.contains(&clip.id())
            || clip.end_tick() - clip.start_tick() > sliver
            || !(clip.end_tick() == from || clip.start_tick() == to)
            || whole(clip)
    });
    let mut empty = from;
    let mut gaps = Vec::new();
    for clip in &mut track.clips {
        let (start, end) = (clip.start_tick(), clip.end_tick());
        let Clip::Audio(audio) = clip else { continue };
        if !placed.contains(&audio.id) {
            continue;
        }
        if start > empty {
            gaps.push((empty, start));
        }
        empty = empty.max(end);
        let first = audio.takes.len().max(1);
        for (n, mut take) in take_at(start - recorded_from).into_iter().enumerate() {
            take.name = format!("Take {}", first + n + 1);
            // Played at this tempo: as recorded, whatever stretched the clip.
            take.stretch = 1.0 / audio.stretch;
            audio.add_take(take, None);
        }
        audio.comp_range(0, audio.length_ticks, first + plays);
    }
    if empty < to {
        gaps.push((empty, to));
    }
    for (start, end) in gaps {
        let id = ClipId::new(alloc());
        let mut clip = crate::AudioClip::new(id, name, start, end - start, "");
        clip.follow_tempo = true;
        clip.takes = take_at(start - recorded_from);
        clip.comp_range(0, end - start, plays);
        clip.settle_single_take();
        placed.insert(id);
        track.clips.push(Clip::Audio(clip));
    }
    sort(track);
    (tracks, placed)
}

/// Where a drop's audio clips overlap one end of a neighbouring audio clip, as
/// [`clear_under`] turns them into crossfades.
#[derive(Default)]
struct Overlaps {
    /// A later clip the drop covers the start of: its id, and the tick the drop ends at.
    later: std::collections::HashMap<ClipId, u64>,
    /// A dropped clip: where it must end (a later clip's start), if earlier than its end.
    ends: std::collections::HashMap<ClipId, u64>,
    /// A dropped clip over the end of an earlier one: its id and that clip's end.
    earlier: std::collections::HashMap<ClipId, u64>,
}

impl Overlaps {
    /// Ends a dropped clip where a later one starts, and gives it a crossfade over the end
    /// of the earlier one it covers.
    fn shape_winner(&self, audio: &mut crate::AudioClip, time: &crate::Timing) {
        if let Some(end) = self.ends.get(&audio.id) {
            audio.length_ticks = end - audio.start_tick;
            audio.sync_from_comp();
            audio.fade_out_ms = 0.0;
        }
        if let Some(earlier_end) = self.earlier.get(&audio.id) {
            let end = (*earlier_end).min(audio.start_tick + audio.length_ticks);
            audio.crossfade.ms = time.ms_between(audio.start_tick, end);
        }
    }
}

/// The overlaps on `track` of the audio clips in `winners` with one end of another audio
/// clip. Only a clip overlapped by one dropped clip, at one end, counts; one the drop covers
/// or sits inside is cut as before.
fn crossfade_overlaps(track: &Track, winners: &BTreeSet<ClipId>) -> Overlaps {
    let mut out = Overlaps::default();
    let audio = |clip: &Clip| matches!(clip, Clip::Audio(_));
    for clip in track
        .clips
        .iter()
        .filter(|c| audio(c) && !winners.contains(&c.id()))
    {
        let (start, end) = (clip.start_tick(), clip.end_tick());
        let over: Vec<&Clip> = track
            .clips
            .iter()
            .filter(|w| winners.contains(&w.id()))
            .filter(|w| w.start_tick() < end && start < w.end_tick())
            .collect();
        let [winner] = over[..] else {
            continue;
        };
        if !audio(winner) {
            continue;
        }
        let (w_start, w_end) = (winner.start_tick(), winner.end_tick());
        if start < w_start && end <= w_end {
            // Over the end of an earlier clip: it is cut back to the drop's start as before.
            out.earlier.insert(winner.id(), end);
        } else if w_start < start && w_end < end {
            // Over the start of a later clip: it stays, the drop ends where it starts.
            out.later.insert(clip.id(), w_end);
            out.ends
                .entry(winner.id())
                .and_modify(|at: &mut u64| *at = (*at).min(start))
                .or_insert(start);
        }
    }
    out
}

/// Clears the space under the clips in `winners` on their own tracks, as Ableton does when
/// a clip is dropped over others: a clip they cover entirely goes, one they overlap is cut
/// back to where they start or made to begin where they end, and one they sit inside is
/// split around them (the part after them is a new clip, with ids from `alloc`).
#[must_use]
///
/// `time` (the project's sample rate and tempo map) places the file inside an audio clip's
/// later pieces: each starts as far into the file as it starts into the clip.
pub fn clear_under(
    base: &[Arc<Track>],
    winners: &BTreeSet<ClipId>,
    mut alloc: impl FnMut() -> u64,
    time: &crate::Timing,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        let spans: Vec<(u64, u64)> = track
            .clips
            .iter()
            .filter(|clip| winners.contains(&clip.id()))
            .map(|clip| (clip.start_tick(), clip.end_tick()))
            .collect();
        // Audio over the end of an earlier audio clip, or over the start of a later one:
        // the overlap becomes the later clip's crossfade.
        let overlaps = crossfade_overlaps(track, winners);
        let covered = |clip: &Clip| {
            !winners.contains(&clip.id())
                && spans
                    .iter()
                    .any(|(start, end)| clip.start_tick() < *end && *start < clip.end_tick())
        };
        if !track.clips.iter().any(covered) {
            continue;
        }
        let mut clips: Vec<Clip> = Vec::with_capacity(track.clips.len() + 1);
        for clip in &track.clips {
            if winners.contains(&clip.id()) {
                let mut clip = clip.clone();
                if let Clip::Audio(audio) = &mut clip {
                    overlaps.shape_winner(audio, time);
                }
                clips.push(clip);
                continue;
            }
            if let Some(cross) = overlaps.later.get(&clip.id()) {
                // A later clip keeps its start; the clip dropped over it ends there.
                let mut clip = clip.clone();
                if let Clip::Audio(audio) = &mut clip {
                    audio.crossfade.ms = time.ms_between(audio.start_tick, *cross);
                }
                clips.push(clip);
                continue;
            }
            // What is left of this clip: pieces as (start, end) in project ticks.
            let mut pieces = vec![(clip.start_tick(), clip.end_tick())];
            for &(start, end) in &spans {
                pieces = pieces
                    .into_iter()
                    .flat_map(|(from, to)| {
                        if to <= start || end <= from {
                            vec![(from, to)]
                        } else {
                            [(from, start.min(to)), (end.max(from), to)]
                                .into_iter()
                                .filter(|(a, b)| b > a)
                                .collect()
                        }
                    })
                    .collect();
            }
            for (index, (from, to)) in pieces.into_iter().enumerate() {
                let piece = match clip {
                    Clip::Midi(midi) => {
                        let mut piece = tail(midi, from - midi.start_tick);
                        piece.length_ticks = to - from;
                        if index > 0 {
                            // A second piece is a clip of its own.
                            piece = match copy_clip(&Clip::Midi(piece), &mut alloc) {
                                Clip::Midi(copy) => copy,
                                Clip::Audio(_) => unreachable!(),
                            };
                        }
                        Clip::Midi(piece)
                    }
                    // Audio: each piece plays the part of the file under it. The fades
                    // the cut makes are the engine's short edge fades.
                    Clip::Audio(audio) => {
                        let into = from - audio.start_tick;
                        let mut piece = audio.clone();
                        piece.start_tick = from;
                        piece.length_ticks = to - from;
                        piece.shift_start(into as i64, audio.start_tick, time);
                        piece.restretch(audio.start_tick, time);
                        // The volume line goes with the part of the clip it was over.
                        piece.gain_points = audio.points_between(into, to - from);
                        if into > 0 {
                            piece.fade_in_ms = 0.0;
                            piece.crossfade = crate::Crossfade::default();
                        }
                        if to < audio.start_tick + audio.length_ticks {
                            piece.fade_out_ms = 0.0;
                        }
                        if index > 0 {
                            piece.id = ClipId::new(alloc());
                        }
                        Clip::Audio(piece)
                    }
                };
                clips.push(piece);
            }
        }
        let track = Arc::make_mut(track);
        track.clips = clips;
        sort(track);
    }
    drop_loose_crossfades(&mut tracks);
    tracks
}

/// Clears the crossfade of an audio clip that no clip ends at the start of any more (the one
/// before it moved away): it would do nothing now, and would come back as a surprise when a
/// clip is put there later.
fn drop_loose_crossfades(tracks: &mut [Arc<Track>]) {
    for track in tracks {
        let loose = |clip: &Clip| match clip {
            Clip::Audio(audio) if !audio.crossfade.is_none() => !track
                .clips
                .iter()
                .any(|other| other.id() != audio.id && other.end_tick() == audio.start_tick),
            _ => false,
        };
        let ids: Vec<ClipId> = track
            .clips
            .iter()
            .filter(|clip| loose(clip))
            .map(Clip::id)
            .collect();
        if ids.is_empty() {
            continue;
        }
        for clip in &mut Arc::make_mut(track).clips {
            if let Clip::Audio(audio) = clip
                && ids.contains(&audio.id)
            {
                audio.crossfade = crate::Crossfade::default();
            }
        }
    }
}

/// Inserts a track at `index` (or at the end).
#[must_use]
pub fn insert_track(base: &[Arc<Track>], index: usize, track: Track) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    let returns = first_return(&tracks);
    let index = if track.kind == crate::TrackKind::Bus {
        index.max(returns)
    } else {
        index.min(returns)
    };
    let index = index.min(tracks.len());
    let mut track = track;
    if track.color.is_none() {
        track.color = Some(new_color(&tracks, index));
    }
    tracks.insert(index, Arc::new(track));
    tracks
}

/// A colour for a new track at `index`: the least used, not a neighbour's.
fn new_color(tracks: &[Arc<Track>], index: usize) -> u8 {
    let beside = |slot: usize| {
        [index.checked_sub(1), Some(index)]
            .into_iter()
            .flatten()
            .filter_map(|at| tracks.get(at))
            .any(|track| track.color_slot() == slot)
    };
    (0..crate::TRACK_COLORS)
        .min_by_key(|&color| {
            let slot = usize::from(color);
            let used = tracks.iter().filter(|t| t.color_slot() == slot).count();
            (beside(slot), used)
        })
        .unwrap_or(0)
}

/// Moves the tracks in `ids`, in their order, to where track `at` is: before it when they
/// come from below, after it from above; `None` puts them last. Return tracks stay after the
/// others.
#[must_use]
pub fn place_tracks(
    base: &[Arc<Track>],
    ids: &BTreeSet<TrackId>,
    at: Option<usize>,
) -> Vec<Arc<Track>> {
    let (moved, mut tracks): (Vec<_>, Vec<_>) = base
        .iter()
        .cloned()
        .partition(|track| ids.contains(&track.id));
    let place = match at.and_then(|at| base.get(at).map(|track| (at, track.id))) {
        // Dropped on itself.
        Some((_, target)) if ids.contains(&target) => return base.to_vec(),
        Some((at, target)) => {
            let from_above = base[..at].iter().any(|track| ids.contains(&track.id));
            tracks
                .iter()
                .position(|track| track.id == target)
                .map_or(tracks.len(), |place| place + usize::from(from_above))
        }
        None => tracks.len(),
    };
    tracks.splice(place..place, moved);
    // They join the group they land on or in; out of every group, they leave theirs.
    let output = at.and_then(|at| base.get(at)).and_then(|target| {
        if target.kind == crate::TrackKind::Group {
            Some(target.id)
        } else {
            target.output
        }
    });
    crate::groups::set_output(&tracks, ids, output)
}

/// Where the return tracks start: they come after the others ([`returns_last`]).
#[must_use]
pub fn first_return(tracks: &[Arc<Track>]) -> usize {
    tracks
        .iter()
        .position(|track| track.kind == crate::TrackKind::Bus)
        .unwrap_or(tracks.len())
}

/// Puts the return tracks after the others, each group in its order. Returns whether any
/// track moved.
pub fn returns_last(tracks: &mut [Arc<Track>]) -> bool {
    let is_return = |track: &Arc<Track>| track.kind == crate::TrackKind::Bus;
    if tracks.is_sorted_by_key(is_return) {
        return false;
    }
    tracks.sort_by_key(is_return);
    true
}

/// A copy of `track` with fresh ids from `alloc` (the track, its clips, their notes and its
/// effects), named `name`, with its automation on the copy. Plugin states are copied as the model
/// holds them.
#[must_use]
pub fn duplicate_track(track: &Track, name: String, mut alloc: impl FnMut() -> u64) -> Track {
    let mut copy = track.clone();
    copy.id = crate::TrackId::new(alloc());
    copy.name = name;
    // One of its own, to tell the two apart.
    copy.color = None;
    for clip in &mut copy.clips {
        *clip = copy_clip(clip, &mut alloc);
    }
    if let Some(frozen) = &mut copy.frozen {
        frozen.clip.id = ClipId::new(alloc());
    }
    let mut renumbered = std::collections::HashMap::new();
    for effect in &mut copy.effects {
        let id = crate::EffectId::new(alloc());
        renumbered.insert(effect.id, id);
        effect.id = id;
    }
    let to = copy.id;
    for lane in &mut copy.automation {
        lane.param = lane
            .param
            .on_track(to, |id| renumbered.get(&id).copied().unwrap_or(id));
    }
    copy
}

/// Moves the tracks in `ids` one row up (`up`) or down, keeping their order and gaps; the
/// tracks they pass move the other way. None when one of them is already at that edge.
#[must_use]
pub fn move_tracks(
    base: &[Arc<Track>],
    ids: &BTreeSet<crate::TrackId>,
    up: bool,
) -> Option<Vec<Arc<Track>>> {
    let mut tracks = base.to_vec();
    let chosen: Vec<usize> = (0..tracks.len())
        .filter(|&i| ids.contains(&tracks[i].id))
        .collect();
    if chosen.is_empty() {
        return None;
    }
    if up {
        if chosen[0] == 0 {
            return None;
        }
        for &i in &chosen {
            tracks.swap(i - 1, i);
        }
    } else {
        if *chosen.last()? + 1 >= tracks.len() {
            return None;
        }
        for &i in chosen.iter().rev() {
            tracks.swap(i, i + 1);
        }
    }
    Some(tracks)
}

/// Removes a track, and the other tracks' sends to it (with their automation).
#[must_use]
pub fn remove_track(base: &[Arc<Track>], id: TrackId) -> Vec<Arc<Track>> {
    // A group's members play on where it played.
    let output = base
        .iter()
        .find(|track| track.id == id)
        .and_then(|track| track.output);
    base.iter()
        .filter(|track| track.id != id)
        .map(|track| {
            if track.send_to(id).is_none() && track.output != Some(id) {
                return Arc::clone(track);
            }
            let mut track = (**track).clone();
            if track.output == Some(id) {
                track.output = output;
            }
            track.sends.retain(|send| send.to != id);
            track
                .automation
                .retain(|lane| !matches!(lane.param, crate::Param::Send(_, to) if to == id));
            Arc::new(track)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioClip, Note, TrackKind};

    #[test]
    fn dropped_tracks_take_the_place_and_returns_stay_last() {
        let tracks: Vec<Arc<Track>> = [(1, false), (2, false), (3, false), (4, true)]
            .map(|(id, bus)| {
                let kind = if bus {
                    crate::TrackKind::Bus
                } else {
                    crate::TrackKind::Audio
                };
                Arc::new(Track::new(TrackId::new(id), "T", kind))
            })
            .to_vec();
        let place = |ids: &[u64], at| -> Vec<u64> {
            let ids = ids.iter().map(|id| TrackId::new(*id)).collect();
            let after = place_tracks(&tracks, &ids, at);
            after.iter().map(|track| track.id.get()).collect()
        };
        assert_eq!(place(&[1], Some(2)), [2, 3, 1, 4], "down: after it");
        assert_eq!(place(&[3], Some(0)), [3, 1, 2, 4], "up: before it");
        assert_eq!(place(&[1, 2], Some(2)), [3, 1, 2, 4]);
        assert_eq!(place(&[1], None), [2, 3, 1, 4], "returns stay last");
        assert_eq!(place(&[1, 2], Some(1)), [1, 2, 3, 4], "on itself");
    }

    #[test]
    fn new_tracks_look_unlike_their_neighbours() {
        let mut tracks = Vec::new();
        // Ids that all fall on one colour.
        for n in 0..6 {
            let track = Track::new(TrackId::new(1 + n * 6), "T", crate::TrackKind::Audio);
            tracks = insert_track(&tracks, tracks.len(), track);
        }
        let mut colors: Vec<usize> = tracks.iter().map(|track| track.color_slot()).collect();
        colors.sort_unstable();
        assert_eq!(colors, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn returns_come_after_the_other_tracks() {
        let track = |id, kind| Track::new(TrackId::new(id), "t", kind);
        let ids = |tracks: &[Arc<Track>]| tracks.iter().map(|t| t.id.get()).collect::<Vec<_>>();
        let mut tracks = vec![
            Arc::new(track(1, TrackKind::Bus)),
            Arc::new(track(2, TrackKind::Audio)),
            Arc::new(track(3, TrackKind::Bus)),
            Arc::new(track(4, TrackKind::Instrument)),
        ];
        assert!(returns_last(&mut tracks));
        assert_eq!(ids(&tracks), [2, 4, 1, 3]);
        assert!(!returns_last(&mut tracks));
        assert_eq!(first_return(&tracks), 2);
        // Wherever a track is asked to go, it stays in its group.
        let after = insert_track(&tracks, 4, track(5, TrackKind::Audio));
        assert_eq!(ids(&after), [2, 4, 5, 1, 3]);
        let after = insert_track(&after, 0, track(6, TrackKind::Bus));
        assert_eq!(ids(&after), [2, 4, 5, 6, 1, 3]);
    }

    #[test]
    fn removing_a_return_removes_the_sends_to_it() {
        let bus = TrackId::new(2);
        let mut source = Track::new(TrackId::new(1), "Lead", TrackKind::Instrument);
        source
            .clips
            .push(Clip::Midi(MidiClip::new(ClipId::new(9), "c", 0, 960)));
        source.sends.push(crate::TrackSend {
            to: bus,
            level_db: -6.0,
            pre_fader: false,
        });
        source
            .automation
            .push(crate::AutomationLane::new(crate::Param::Send(
                source.id, bus,
            )));
        let tracks = vec![
            Arc::new(source),
            Arc::new(Track::new(bus, "Return", TrackKind::Bus)),
        ];
        // A clip moved onto the return stays on its lane (and still moves in time).
        let selected = BTreeSet::from([ClipId::new(9)]);
        assert!(!lanes_take_clips(&tracks, &selected, 1));
        let moved = move_clips(&tracks, &selected, 960, 1, &crate::Timing::steady(1.0));
        assert!(moved[1].clips.is_empty());
        assert_eq!(moved[0].clips[0].start_tick(), 960);
        let after = remove_track(&tracks, bus);
        assert_eq!(after.len(), 1);
        assert!(after[0].sends.is_empty());
        assert!(after[0].automation.is_empty());
    }

    fn clip(id: u64, start: u64, notes: &[u64]) -> Clip {
        Clip::Midi(MidiClip {
            id: ClipId::new(id),
            name: format!("c{id}"),
            start_tick: start,
            length_ticks: 960,
            notes: Arc::new(
                notes
                    .iter()
                    .map(|&note| Note::new(NoteId::new(note), 60, 100, 0, 240))
                    .collect(),
            ),
            muted: false,
            swing: crate::Swing::default(),
            controls: Vec::new(),
        })
    }

    fn tracks() -> Vec<Arc<Track>> {
        let mut a = Track::new(TrackId::new(1), "a", TrackKind::Instrument);
        a.clips = vec![clip(10, 0, &[11]), clip(20, 960, &[21])];
        let mut b = Track::new(TrackId::new(2), "b", TrackKind::Instrument);
        b.clips = vec![clip(30, 0, &[31])];
        vec![Arc::new(a), Arc::new(b)]
    }

    fn ids(set: &[u64]) -> BTreeSet<ClipId> {
        set.iter().map(|&id| ClipId::new(id)).collect()
    }

    fn spans(track: &Track) -> Vec<(u64, u64, u64)> {
        track
            .clips
            .iter()
            .map(|clip| (clip.id().get(), clip.start_tick(), clip.end_tick()))
            .collect()
    }

    #[test]
    fn a_dropped_clip_clears_the_space_under_it() {
        // Lane a: c10 0..960, c20 960..1920. Move c20 back by half a clip: c10 is cut short.
        let moved = move_clips(&tracks(), &ids(&[20]), -480, 0, &crate::Timing::steady(1.0));
        let after = clear_under(&moved, &ids(&[20]), || 99, &crate::Timing::steady(1.0));
        assert_eq!(spans(&after[0]), [(10, 0, 480), (20, 480, 1440)]);
        // Covering c10 entirely removes it.
        let over = move_clips(&tracks(), &ids(&[20]), -960, 0, &crate::Timing::steady(1.0));
        assert_eq!(
            spans(&clear_under(&over, &ids(&[20]), || 99, &crate::Timing::steady(1.0))[0]),
            [(20, 0, 960)]
        );
        // Untouched lanes are shared, not copied.
        assert!(Arc::ptr_eq(&after[1], &moved[1]));
    }

    fn xf_lane(clips: &[(u64, u64, u64)]) -> Vec<Arc<Track>> {
        let mut lane = Track::new(TrackId::new(1), "a", TrackKind::Audio);
        lane.clips = clips
            .iter()
            .map(|&(id, start, length)| {
                Clip::Audio(crate::AudioClip::new(
                    ClipId::new(id),
                    "c",
                    start,
                    length,
                    "samples/a.wav",
                ))
            })
            .collect();
        vec![Arc::new(lane)]
    }

    fn audio_of(tracks: &[Arc<Track>], id: u64) -> crate::AudioClip {
        match tracks[0].clips.iter().find(|c| c.id() == ClipId::new(id)) {
            Some(Clip::Audio(a)) => a.clone(),
            _ => panic!("no audio clip {id}"),
        }
    }

    #[test]
    fn audio_dropped_over_an_end_of_another_becomes_a_crossfade() {
        // 25 frames a tick at 48 kHz: 48 ticks are 25 ms.
        let time = crate::Timing::steady(25.0);
        // Over the end of the earlier clip: it is cut back, the drop crosses into it.
        let after = clear_under(
            &xf_lane(&[(10, 0, 960), (20, 912, 960)]),
            &ids(&[20]),
            || 99,
            &time,
        );
        assert_eq!(audio_of(&after, 10).length_ticks, 912);
        assert!((audio_of(&after, 20).crossfade.ms - 25.0).abs() < 1e-3);
        // Over the start of a later clip: it keeps its start, the drop ends there.
        let after = clear_under(
            &xf_lane(&[(10, 960, 960), (20, 48, 960)]),
            &ids(&[20]),
            || 99,
            &time,
        );
        let (later, dropped) = (audio_of(&after, 10), audio_of(&after, 20));
        assert_eq!((later.start_tick, later.length_ticks), (960, 960));
        assert_eq!(dropped.start_tick + dropped.length_ticks, 960);
        assert!((later.crossfade.ms - 25.0).abs() < 1e-3);
        assert!(dropped.crossfade.is_none());
    }

    #[test]
    fn a_crossfade_goes_when_the_clip_before_moves_away() {
        let time = crate::Timing::steady(25.0);
        let crossed = clear_under(
            &xf_lane(&[(10, 0, 960), (20, 912, 960)]),
            &ids(&[20]),
            || 99,
            &time,
        );
        assert!(!audio_of(&crossed, 20).crossfade.is_none());
        let moved = move_clips(&crossed, &ids(&[20]), 960, 0, &time);
        let after = clear_under(&moved, &ids(&[20]), || 99, &time);
        assert!(audio_of(&after, 20).crossfade.is_none());
    }

    #[test]
    fn audio_dropped_inside_another_is_cut_without_a_crossfade() {
        let after = clear_under(
            &xf_lane(&[(10, 0, 1920), (20, 480, 480)]),
            &ids(&[20]),
            || 99,
            &crate::Timing::steady(25.0),
        );
        assert_eq!(after[0].clips.len(), 3);
        assert!(after[0].clips.iter().all(|clip| match clip {
            Clip::Audio(a) => a.crossfade.is_none(),
            Clip::Midi(_) => false,
        }));
    }

    #[test]
    fn a_clip_dropped_inside_an_audio_clip_keeps_the_rest_of_the_file_after_it() {
        let mut lane = Track::new(TrackId::new(1), "a", TrackKind::Audio);
        let song = crate::AudioClip {
            id: ClipId::new(10),
            name: "song".to_owned(),
            start_tick: 0,
            length_ticks: 1920,
            source: "samples/song.wav".to_owned(),
            offset_frames: 100,
            gain_db: -3.0,
            fade_in_ms: 5.0,
            fade_out_ms: 5.0,
            gain_points: Vec::new(),
            pitch_semitones: 0.0,
            stretch: 1.0,
            follow_tempo: false,
            muted: false,
            takes: Vec::new(),
            comp: Vec::new(),
            crossfade: Default::default(),
            reversed: false,
        };
        let mut small = song.clone();
        small.id = ClipId::new(20);
        small.start_tick = 480;
        small.length_ticks = 480;
        lane.clips = vec![Clip::Audio(song), Clip::Audio(small)];
        let mut next = 100;
        // 25 frames a tick.
        let after = clear_under(
            &[Arc::new(lane)],
            &ids(&[20]),
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        let pieces: Vec<_> = after[0]
            .clips
            .iter()
            .map(|clip| match clip {
                Clip::Audio(a) => (a.id.get(), a.start_tick, a.length_ticks, a.offset_frames),
                Clip::Midi(_) => unreachable!(),
            })
            .collect();
        assert_eq!(
            pieces,
            [
                (10, 0, 480, 100),
                (20, 480, 480, 100),
                (101, 960, 960, 100 + 960 * 25)
            ]
        );
        let Clip::Audio(tail) = &after[0].clips[2] else {
            unreachable!()
        };
        // The cut has no fade-in of its own; the end keeps the clip's fade-out and volume.
        assert_eq!(
            (tail.fade_in_ms, tail.fade_out_ms, tail.gain_db),
            (0.0, 5.0, -3.0)
        );
    }

    #[test]
    fn a_clip_dropped_inside_another_splits_it_and_moves_the_notes() {
        let mut long = Track::new(TrackId::new(1), "a", TrackKind::Instrument);
        let mut host = MidiClip::new(ClipId::new(10), "host", 0, 1920);
        Arc::make_mut(&mut host.notes).extend([
            Note::new(NoteId::new(1), 60, 100, 0, 240),
            Note::new(NoteId::new(2), 62, 100, 1440, 240),
        ]);
        let mut small = MidiClip::new(ClipId::new(20), "small", 480, 480);
        Arc::make_mut(&mut small.notes).push(Note::new(NoteId::new(3), 64, 100, 0, 240));
        long.clips = vec![Clip::Midi(host), Clip::Midi(small)];
        let mut next = 100;
        let after = clear_under(
            &[Arc::new(long)],
            &ids(&[20]),
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(1.0),
        );
        let pieces = spans(&after[0]);
        assert_eq!(pieces[0], (10, 0, 480));
        assert_eq!(pieces[1], (20, 480, 960));
        assert_eq!(
            (pieces[2].1, pieces[2].2),
            (960, 1920),
            "the rest after the small clip"
        );
        assert!(pieces[2].0 > 100, "the second piece has a new id");
        let tail_notes = after[0].clips[2].notes().unwrap();
        assert_eq!(tail_notes.len(), 1);
        assert_eq!(
            tail_notes[0].start_tick, 480,
            "1440 in the host, 960 into the tail"
        );
        assert_ne!(tail_notes[0].id, NoteId::new(2), "copied notes get new ids");
    }

    fn starts(tracks: &[Arc<Track>]) -> Vec<Vec<(u64, u64)>> {
        tracks
            .iter()
            .map(|track| {
                track
                    .clips
                    .iter()
                    .map(|clip| (clip.id().get(), clip.start_tick()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_block_moves_in_time_and_across_lanes_without_leaving_the_arrangement() {
        let base = tracks();
        let moved = move_clips(&base, &ids(&[10]), 480, 1, &crate::Timing::steady(1.0));
        assert_eq!(starts(&moved), [vec![(20, 960)], vec![(30, 0), (10, 480)]]);
        // Before zero and past the last lane: the block stops at the edge.
        let clamped = move_clips(&base, &ids(&[20]), -5_000, 3, &crate::Timing::steady(1.0));
        assert_eq!(starts(&clamped), [vec![(10, 0)], vec![(20, 0), (30, 0)]]);
        let stuck = move_clips(
            &base,
            &ids(&[20, 30]),
            -5_000,
            3,
            &crate::Timing::steady(1.0),
        );
        assert_eq!(
            starts(&stuck),
            starts(&base),
            "a block on both lanes cannot go down"
        );
        assert!(
            Arc::ptr_eq(
                &base[0],
                &move_clips(&base, &ids(&[30]), 10, 0, &crate::Timing::steady(1.0))[0]
            ),
            "untouched tracks are shared"
        );
    }

    #[test]
    fn duplicating_after_places_the_copies_where_the_block_ends_with_new_ids() {
        let base = tracks();
        let mut next = 100;
        let (after, copies) = duplicate_after(
            &base,
            &ids(&[10, 20]),
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(1.0),
        );
        assert_eq!(copies.len(), 2);
        let lane: Vec<u64> = after[0].clips.iter().map(Clip::start_tick).collect();
        assert_eq!(lane, [0, 960, 1_920, 2_880]);
        let mut seen = BTreeSet::new();
        for clip in after.iter().flat_map(|track| track.clips.iter()) {
            assert!(seen.insert(clip.id().get()), "clip ids are unique");
            for note in clip.notes().unwrap_or_default() {
                assert!(seen.insert(note.id.get()), "note ids are unique");
            }
        }
    }

    #[test]
    fn resizing_keeps_a_minimum_length_and_removing_leaves_the_rest() {
        let base = tracks();
        let shorter = resize_clips(
            &base,
            &ids(&[10]),
            -2_000,
            240,
            &crate::Timing::steady(25.0),
        );
        assert_eq!(shorter[0].clips[0].length_ticks(), 240);
        let removed = remove_clips(&base, &ids(&[20, 30]));
        assert_eq!(starts(&removed), [vec![(10, 0)], vec![]]);
        let found = find(&base, ClipId::new(30)).map(|(lane, _)| lane);
        assert_eq!(found, Some(1));
        assert_eq!(
            clip_at(&base, 0, 1_000).map(Clip::id),
            Some(ClipId::new(20))
        );
    }

    fn audio_lane() -> Vec<Arc<Track>> {
        let mut lane = Track::new(TrackId::new(1), "a", TrackKind::Audio);
        let mut song = crate::AudioClip::new(ClipId::new(10), "song", 0, 1920, "samples/s.wav");
        song.offset_frames = 100;
        song.stretch = 2.0;
        lane.clips.push(Clip::Audio(song));
        vec![Arc::new(lane)]
    }

    #[test]
    fn moving_tracks_keeps_their_order_and_stops_at_the_edges() {
        let make = |id: u64| Arc::new(Track::new(TrackId::new(id), "t", TrackKind::Instrument));
        let base: Vec<Arc<Track>> = (1..=5).map(make).collect();
        let order = |tracks: &[Arc<Track>]| -> Vec<u64> {
            tracks.iter().map(|track| track.id.get()).collect()
        };
        let chosen = BTreeSet::from([TrackId::new(2), TrackId::new(4)]);
        let up = move_tracks(&base, &chosen, true).expect("moves up");
        assert_eq!(order(&up), [2, 1, 4, 3, 5]);
        assert!(move_tracks(&up, &chosen, true).is_none(), "2 is at the top");
        let down = move_tracks(&base, &chosen, false).expect("moves down");
        assert_eq!(order(&down), [1, 3, 2, 5, 4]);
        assert!(
            move_tracks(&down, &chosen, false).is_none(),
            "4 is at the bottom"
        );
    }

    #[test]
    fn a_duplicated_track_gets_fresh_ids_and_its_own_automation() {
        let mut track = tracks()[0].as_ref().clone();
        track.effects.push(crate::Effect::new(
            crate::EffectId::new(70),
            crate::EffectKind::Eq(crate::EqSettings::default()),
        ));
        track
            .automation
            .push(crate::AutomationLane::new(crate::Param::Effect(
                track.id,
                crate::EffectId::new(70),
                crate::EffectParam::Enabled,
            )));
        let mut next = 100;
        let copy = duplicate_track(&track, "a 2".into(), || {
            next += 1;
            next
        });
        assert_eq!(copy.name, "a 2");
        assert_eq!(copy.id, TrackId::new(101));
        let effect = copy.effects[0].id;
        assert!(effect.get() > 100);
        assert_eq!(
            copy.automation[0].param,
            crate::Param::Effect(TrackId::new(101), effect, crate::EffectParam::Enabled)
        );
        assert_eq!(copy.clips[0].start_tick(), track.clips[0].start_tick());
    }

    #[test]
    fn a_project_with_every_track_duplicated_is_valid() {
        let mut project = crate::demo_project(
            "Copies",
            crate::SampleRate::new(48_000).expect("rate"),
            crate::Tempo::new(120.0).expect("tempo"),
        );
        for track in project.tracks.clone() {
            let copy = duplicate_track(&track, "copy".into(), || project.alloc_id());
            project.tracks.push(Arc::new(copy));
        }
        assert_eq!(project.validate(), Ok(()));
    }

    #[test]
    fn trimming_a_start_keeps_audio_and_notes_in_place_in_the_song() {
        let mut tracks = tracks();
        // An audio clip at tick 1000, 960 long, 6000 frames into its file, 10 frames a tick.
        let mut audio = AudioClip::new(ClipId::new(50), "a", 1_000, 960, "a.wav");
        audio.offset_frames = 6_000;
        Arc::make_mut(&mut tracks[0]).clips.push(Clip::Audio(audio));
        let selected = BTreeSet::from([ClipId::new(50)]);
        let after = trim_starts(&tracks, &selected, 240, 1, &crate::Timing::steady(10.0));
        let Clip::Audio(audio) = after[0]
            .clips
            .iter()
            .find(|clip| clip.id() == ClipId::new(50))
            .expect("audio")
        else {
            panic!("audio clip");
        };
        assert_eq!((audio.start_tick, audio.length_ticks), (1_240, 720));
        assert_eq!(audio.offset_frames, 8_400);
        // Earlier than the file's start: it stops there (6000 frames = 600 ticks back).
        let after = trim_starts(&tracks, &selected, -5_000, 1, &crate::Timing::steady(10.0));
        let audio = after[0]
            .clips
            .iter()
            .find(|clip| clip.id() == ClipId::new(50))
            .expect("audio");
        assert_eq!(audio.start_tick(), 400);
        // The MIDI clip at 0 with a note at 0, 240 long: trimmed by 100, the note starts at
        // the new start, 100 shorter; trimmed by 300, it is gone.
        let midi = |after: &[Arc<Track>]| match after[0]
            .clips
            .iter()
            .find(|clip| clip.id() == ClipId::new(10))
        {
            Some(Clip::Midi(midi)) => midi.clone(),
            _ => panic!("midi clip"),
        };
        let selected = BTreeSet::from([ClipId::new(10)]);
        let trimmed = midi(&trim_starts(
            &tracks,
            &selected,
            100,
            1,
            &crate::Timing::steady(10.0),
        ));
        assert_eq!((trimmed.start_tick, trimmed.length_ticks), (100, 860));
        let notes: Vec<(u64, u64)> = trimmed
            .notes
            .iter()
            .map(|note| (note.start_tick, note.duration_ticks))
            .collect();
        assert_eq!(notes, [(0, 140)]);
        assert!(
            midi(&trim_starts(
                &tracks,
                &selected,
                300,
                1,
                &crate::Timing::steady(10.0)
            ))
            .notes
            .is_empty()
        );
    }

    #[test]
    fn splitting_an_audio_clip_plays_on_from_the_same_moment_of_the_file() {
        let mut next = 50;
        let (after, made) = split_clips(
            &audio_lane(),
            &BTreeSet::from([ClipId::new(10)]),
            480,
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        assert_eq!(made.len(), 1);
        let clips = &after[0].clips;
        assert_eq!(clips.len(), 2);
        let (Clip::Audio(first), Clip::Audio(second)) = (&clips[0], &clips[1]) else {
            panic!("audio clips");
        };
        assert_eq!((first.start_tick, first.length_ticks), (0, 480));
        assert_eq!((second.start_tick, second.length_ticks), (480, 1440));
        // 480 ticks at 25 frames a tick, played at half speed: 6000 frames of the file.
        assert_eq!(second.offset_frames, 100 + 6000);
        assert_eq!(second.id, made[0]);
    }

    #[test]
    fn splitting_a_midi_clip_cuts_the_notes_that_cross() {
        let mut lane = Track::new(TrackId::new(1), "m", TrackKind::Instrument);
        let mut clip = MidiClip::new(ClipId::new(10), "m", 0, 1920);
        let note = |id, start, duration| crate::Note {
            id: NoteId::new(id),
            pitch: 60,
            velocity: 100,
            start_tick: start,
            duration_ticks: duration,
            muted: false,
            chance: 100,
            ratchet: 1,
            offset: 0,
        };
        clip.notes = Arc::new(vec![note(1, 0, 960), note(2, 1000, 100)]);
        lane.clips.push(Clip::Midi(clip));
        let mut next = 50;
        let (after, _) = split_clips(
            &[Arc::new(lane)],
            &BTreeSet::from([ClipId::new(10)]),
            480,
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        let (Clip::Midi(first), Clip::Midi(second)) = (&after[0].clips[0], &after[0].clips[1])
        else {
            panic!("midi clips");
        };
        assert_eq!(first.notes.len(), 1);
        assert_eq!(first.notes[0].duration_ticks, 480);
        assert_eq!(second.notes.len(), 1);
        assert_eq!(second.notes[0].start_tick, 520);
    }

    #[test]
    fn recording_over_part_of_a_clip_keeps_both() {
        use crate::AudioTake;
        let mut tracks = audio_lane();
        let old = crate::AudioClip::new(ClipId::new(10), "Voice", 0, 960, "samples/old.wav");
        Arc::make_mut(&mut tracks[0]).clips = vec![Clip::Audio(old)];
        let mut next = 100;
        // From the middle of the clip to 480 ticks past its end.
        let (after, placed) = record_over(
            &tracks,
            0,
            (480, 1_440),
            0,
            "New",
            0,
            |into| vec![AudioTake::at("Take 1", "samples/new.wav", into as i64 * 25)],
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        let clips: Vec<_> = after[0]
            .clips
            .iter()
            .map(|clip| match clip {
                Clip::Audio(a) => (
                    a.start_tick,
                    a.length_ticks,
                    a.source.clone(),
                    a.takes.len(),
                ),
                Clip::Midi(_) => unreachable!(),
            })
            .collect();
        let named = |name: &str| format!("samples/{name}.wav");
        assert_eq!(
            clips,
            [
                (0, 480, named("old"), 0),
                (480, 480, named("new"), 2),
                (960, 480, named("new"), 0),
            ]
        );
        assert_eq!(placed.len(), 2);
        // The old audio is still there, on the same moments; the new one runs on.
        let (Clip::Audio(over), Clip::Audio(past)) = (&after[0].clips[1], &after[0].clips[2])
        else {
            unreachable!()
        };
        assert_eq!(over.takes[0].offset_frames, 480 * 25);
        assert_eq!(over.takes[1].offset_frames, 0);
        assert_eq!(past.offset_frames, 480 * 25);
    }

    #[test]
    fn loop_passes_stay_inside_the_loop() {
        use crate::AudioTake;
        let mut tracks = audio_lane();
        let old = crate::AudioClip::new(ClipId::new(10), "Voice", 0, 2_400, "samples/old.wav");
        Arc::make_mut(&mut tracks[0]).clips = vec![Clip::Audio(old)];
        let mut next = 100;
        // Three passes of a loop in the middle of the clip, all in one file.
        let (after, placed) = record_over(
            &tracks,
            0,
            (480, 960),
            0,
            "New",
            1,
            |into| {
                (0..3)
                    .map(|pass| {
                        let at = (pass * 480 + into as i64) * 25;
                        AudioTake::at("Take", "samples/new.wav", at)
                    })
                    .collect()
            },
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        let clips: Vec<_> = after[0]
            .clips
            .iter()
            .map(|clip| match clip {
                Clip::Audio(a) => (a.start_tick, a.length_ticks, a.takes.len()),
                Clip::Midi(_) => unreachable!(),
            })
            .collect();
        // Past the loop's end a pass's file holds the next pass: no take reaches there.
        assert_eq!(clips, [(0, 480, 0), (480, 480, 4), (960, 1_440, 0)]);
        assert_eq!(placed.len(), 1);
        let Clip::Audio(over) = &after[0].clips[1] else {
            unreachable!()
        };
        assert!(over.plays_take(2) && over.takes[2].offset_frames == 480 * 25);
    }

    #[test]
    fn a_recording_near_a_clips_edge_leaves_no_sliver() {
        use crate::AudioTake;
        let record = |from: u64, to: u64| -> Vec<(u64, u64, usize, u64)> {
            let mut tracks = audio_lane();
            let clip = |id, start| {
                let source = "samples/old.wav";
                Clip::Audio(crate::AudioClip::new(
                    ClipId::new(id),
                    "Voice",
                    start,
                    960,
                    source,
                ))
            };
            Arc::make_mut(&mut tracks[0]).clips = vec![clip(10, 960), clip(11, 2_880)];
            let mut next = 100;
            let (after, _) = record_over(
                &tracks,
                0,
                (from, to),
                38,
                "New",
                0,
                |into| vec![AudioTake::at("Take", "samples/new.wav", into as i64 * 25)],
                || {
                    next += 1;
                    next
                },
                &crate::Timing::steady(25.0),
            );
            let clips = after[0].clips.iter().map(|clip| match clip {
                Clip::Audio(a) => {
                    let new = a.takes.last().map_or(0, |take| take.offset_frames / 25);
                    (a.start_tick, a.length_ticks, a.takes.len(), new)
                }
                Clip::Midi(_) => unreachable!(),
            });
            clips.collect()
        };
        let other = (2_880, 960, 0, 0);
        // Exactly over the clip; past its ends by a little; short of them by a little.
        assert_eq!(record(960, 1_920), [(960, 960, 2, 0), other]);
        assert_eq!(record(950, 1_929), [(960, 960, 2, 10), other]);
        assert_eq!(record(968, 1_909), [(968, 941, 2, 0), other]);
        // Into the next clip by a little: it stays whole, with the gap before it recorded.
        let gap = (1_920, 960, 0, 0);
        assert_eq!(record(960, 2_890), [(960, 960, 2, 0), gap, other]);
        // More than a little is a piece of its own.
        assert_eq!(record(960, 1_800)[1], (1_800, 120, 0, 0));
    }

    #[test]
    fn takes_recorded_at_different_tempos_stay_on_their_beats() {
        use crate::{AudioTake, Tempo};
        let tempo = |bpm| Tempo::new(bpm).expect("tempo");
        let mut tracks = audio_lane();
        let clip = |tracks: &[Arc<Track>]| match &tracks[0].clips[0] {
            Clip::Audio(audio) => audio.clone(),
            Clip::Midi(_) => panic!("audio"),
        };
        if let Clip::Audio(audio) = &mut Arc::make_mut(&mut tracks[0]).clips[0] {
            audio.follow_tempo = true;
            (audio.stretch, audio.length_ticks) = (1.0, 3_840);
        }
        // Half the tempo, then a second take at that tempo.
        let mut slow = follow_tempo(&tracks, tempo(120.0), tempo(60.0));
        if let Clip::Audio(audio) = &mut Arc::make_mut(&mut slow[0]).clips[0] {
            let mut take = AudioTake::at("Take 2", "samples/b.wav", 0);
            take.stretch = 1.0 / audio.stretch;
            audio.add_take(take, None);
        }
        let audio = clip(&slow);
        assert_eq!(audio.take_stretch(&audio.takes[0]), 2.0);
        assert_eq!(audio.take_stretch(&audio.takes[1]), 1.0);
        assert_eq!(audio.source_stretch(), 1.0, "the comp starts with take 2");
        // Back at 120: the first plays as it is, the second twice as fast.
        let audio = clip(&follow_tempo(&slow, tempo(60.0), tempo(120.0)));
        assert_eq!(audio.take_stretch(&audio.takes[0]), 1.0);
        assert_eq!(audio.take_stretch(&audio.takes[1]), 0.5);
        // No take leaves the range: the second is at its shortest at 240.
        let audio = clip(&follow_tempo(&slow, tempo(60.0), tempo(480.0)));
        assert_eq!(audio.take_stretch(&audio.takes[1]), 0.25);
        assert_eq!(audio.take_stretch(&audio.takes[0]), 0.5);
        // A cut moves each take by its own frames: 480 ticks are 24000 at 60 bpm.
        let mut cut = clip(&slow);
        let before = cut.takes.clone();
        cut.shift_start(480, cut.start_tick, &crate::Timing::steady(50.0));
        assert_eq!(cut.takes[0].offset_frames, before[0].offset_frames + 12_000);
        assert_eq!(cut.takes[1].offset_frames, before[1].offset_frames + 24_000);
    }

    #[test]
    fn stretching_an_audio_clip_keeps_its_part_of_the_file() {
        let after = stretch_clips(&audio_lane(), &BTreeSet::from([ClipId::new(10)]), 1920, 1);
        let Clip::Audio(clip) = &after[0].clips[0] else {
            panic!("audio clip");
        };
        assert_eq!(clip.length_ticks, 3840);
        assert!((clip.stretch - 4.0).abs() < 1e-9);
        // Past the longest stretch it stops.
        let after = stretch_clips(&after, &BTreeSet::from([ClipId::new(10)]), 3840, 1);
        let Clip::Audio(clip) = &after[0].clips[0] else {
            panic!("audio clip");
        };
        assert_eq!(clip.length_ticks, 3840);
    }

    #[test]
    fn audio_follows_the_tempo_or_keeps_its_seconds() {
        let tempo = |bpm| crate::Tempo::new(bpm).expect("tempo");
        let clip = |tracks: &[Arc<Track>]| match &tracks[0].clips[0] {
            Clip::Audio(clip) => clip.clone(),
            Clip::Midi(_) => panic!("audio clip"),
        };
        let mut base = audio_lane();
        {
            let Clip::Audio(clip) = &mut Arc::make_mut(&mut base[0]).clips[0] else {
                panic!("audio clip");
            };
            (clip.stretch, clip.length_ticks) = (1.0, 3_840);
            clip.gain_points = vec![crate::GainPoint {
                tick: 960,
                db: -3.0,
            }];
        }
        // Two bars at 120 last four seconds: at 90 that is a bar and a half.
        let kept = clip(&follow_tempo(&base, tempo(120.0), tempo(90.0)));
        assert_eq!((kept.stretch, kept.length_ticks), (1.0, 2_880));
        assert_eq!(kept.gain_points[0].tick, 720);
        assert_eq!(kept.start_tick, clip(&base).start_tick);
        // One that follows stays two bars, its sound a third longer.
        if let Clip::Audio(clip) = &mut Arc::make_mut(&mut base[0]).clips[0] {
            clip.follow_tempo = true;
        }
        let slower = follow_tempo(&base, tempo(120.0), tempo(90.0));
        assert_eq!(clip(&slower).length_ticks, 3_840);
        assert!((clip(&slower).stretch - 4.0 / 3.0).abs() < 1e-9);
        // And back: the file as recorded.
        let back = follow_tempo(&slower, tempo(90.0), tempo(120.0));
        assert_eq!(clip(&back), clip(&base));
        // Past the longest stretch it ends early.
        let slow = clip(&follow_tempo(&base, tempo(120.0), tempo(24.0)));
        assert_eq!((slow.stretch, slow.length_ticks), (4.0, 3_072));
    }

    #[test]
    fn a_split_and_a_trim_keep_a_bend_where_it_was_in_the_song() {
        use crate::controls::{Control, ControlLane};
        let mut clip = MidiClip::new(ClipId::new(1), "c", 960, 1920);
        let mut bend = ControlLane::new(Control::PitchBend);
        bend.put(0, -1.0);
        bend.put(1920, 1.0);
        clip.controls = vec![bend.clone()];
        let mut lane = Track::new(TrackId::new(1), "t", TrackKind::Instrument);
        lane.clips.push(Clip::Midi(clip));
        let base = vec![Arc::new(lane)];
        let heard = |tracks: &[Arc<Track>], song: u64| -> f32 {
            tracks[0]
                .clips
                .iter()
                .find_map(|clip| match clip {
                    Clip::Midi(m)
                        if (m.start_tick..m.start_tick + m.length_ticks).contains(&song) =>
                    {
                        m.controls[0].value_at((song - m.start_tick) as f64)
                    }
                    _ => None,
                })
                .expect("a clip there")
        };
        let mut next = 50;
        let (split, _) = split_clips(
            &base,
            &BTreeSet::from([ClipId::new(1)]),
            1920,
            || {
                next += 1;
                next
            },
            &crate::Timing::steady(25.0),
        );
        for song in [960, 1440, 1919, 1920, 2400, 2879] {
            let before = bend.value_at((song - 960) as f64).unwrap();
            assert!(
                (heard(&split, song) - before).abs() < 1e-3,
                "split at {song}"
            );
        }
        let trimmed = trim_starts(
            &base,
            &BTreeSet::from([ClipId::new(1)]),
            480,
            1,
            &crate::Timing::steady(25.0),
        );
        for song in [1440, 1920, 2879] {
            let before = bend.value_at((song - 960) as f64).unwrap();
            assert!(
                (heard(&trimmed, song) - before).abs() < 1e-3,
                "trim at {song}"
            );
        }
    }

    #[test]
    fn reversing_twice_gives_the_clip_back_and_a_cut_reads_on_backwards() {
        let time = crate::Timing::steady(25.0);
        let mut clip = AudioClip::new(ClipId::new(2), "a", 0, 960, "a.wav");
        clip.offset_frames = 1_000;
        let before = clip.clone();
        clip.set_reversed(true, &time);
        // 960 ticks are 24 000 frames: it starts on the last of them.
        assert_eq!(clip.offset_frames, 1_000 + 23_999);
        let mut back = clip.clone();
        back.set_reversed(false, &time);
        assert_eq!(back, before);
        let mut lane = Track::new(TrackId::new(1), "t", TrackKind::Audio);
        lane.clips.push(Clip::Audio(clip));
        let mut next = 50;
        let (after, _) = split_clips(
            &[Arc::new(lane)],
            &ids(&[2]),
            480,
            || {
                next += 1;
                next
            },
            &time,
        );
        let offsets: Vec<u64> = after[0]
            .clips
            .iter()
            .map(|clip| match clip {
                Clip::Audio(audio) => audio.offset_frames,
                Clip::Midi(_) => unreachable!(),
            })
            .collect();
        assert_eq!(offsets, vec![24_999, 24_999 - 12_000]);
    }

    #[test]
    fn a_reversed_clip_grows_only_to_its_file_s_start_and_turns_back_in_place() {
        let time = crate::Timing::steady(25.0);
        let mut clip = AudioClip::new(ClipId::new(2), "a", 0, 480, "a.wav");
        clip.reversed = true;
        // It starts on file frame 23 999: 24 000 frames, 960 ticks, reach back to frame 0.
        clip.offset_frames = 23_999;
        let mut lane = Track::new(TrackId::new(1), "t", TrackKind::Audio);
        lane.clips.push(Clip::Audio(clip));
        let after = resize_clips(&[Arc::new(lane)], &ids(&[2]), 2_000, 1, &time);
        let Clip::Audio(grown) = &after[0].clips[0] else {
            unreachable!()
        };
        assert_eq!(grown.length_ticks, 960);
        let mut forwards = grown.clone();
        forwards.set_reversed(false, &time);
        assert_eq!(
            forwards.offset_frames, 0,
            "it plays the same frames, forwards"
        );
        let mut back = forwards.clone();
        back.set_reversed(true, &time);
        assert_eq!(back.offset_frames, 23_999);
    }
}
