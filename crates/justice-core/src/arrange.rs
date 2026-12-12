//! Arrangement editing as plain functions over a track list: the arrangement view builds an
//! [`crate::Edit::SetTracks`] from their result. Each takes the tracks as they were when the
//! gesture started, so a drag recomputes from the same base on every pointer move.

use crate::{Clip, ClipId, MidiClip, NoteId, Track, TrackId};
use std::{collections::BTreeSet, sync::Arc};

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

/// Moves clips as a block by `ticks` and `lanes`, clamped so that none starts before zero or
/// leaves the track list.
#[must_use]
pub fn move_clips(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
    ticks: i64,
    lanes: i32,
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

    let mut tracks = remove_clips(base, selected);
    for (lane, clip) in moving {
        let mut clip = clip.clone();
        let start = (clip.start_tick() as i64 + ticks) as u64;
        set_start(&mut clip, start);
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

/// Changes the length of clips by `ticks`, each at least `min_length` long.
#[must_use]
pub fn resize_clips(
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
            if selected.contains(&clip.id()) {
                let length = (clip.length_ticks() as i64 + ticks).max(min_length as i64);
                set_length(clip, length as u64);
            }
        }
    }
    tracks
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
) -> (Vec<Arc<Track>>, BTreeSet<ClipId>) {
    let chosen = || {
        base.iter()
            .flat_map(|track| track.clips.iter())
            .filter(|clip| selected.contains(&clip.id()))
    };
    let (Some(start), Some(end)) = (
        chosen().map(Clip::start_tick).min(),
        chosen().map(Clip::end_tick).max(),
    ) else {
        return (base.to_vec(), BTreeSet::new());
    };
    let (tracks, pairs) = copy_in_place(base, selected, alloc);
    let copies: BTreeSet<ClipId> = pairs.iter().map(|(_, copy)| *copy).collect();
    (
        move_clips(&tracks, &copies, (end - start) as i64, 0),
        copies,
    )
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
        ..clip.clone()
    }
}

/// Clears the space under the clips in `winners` on their own tracks, as Ableton does when
/// a clip is dropped over others: a clip they cover entirely goes, one they overlap is cut
/// back to where they start or made to begin where they end, and one they sit inside is
/// split around them (the part after them is a new clip, with ids from `alloc`).
#[must_use]
///
/// `frames_per_tick` (the project's sample rate and tempo) places the file inside an audio
/// clip's later pieces: each starts as far into the file as it starts into the clip.
pub fn clear_under(
    base: &[Arc<Track>],
    winners: &BTreeSet<ClipId>,
    mut alloc: impl FnMut() -> u64,
    frames_per_tick: f64,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    for track in &mut tracks {
        let spans: Vec<(u64, u64)> = track
            .clips
            .iter()
            .filter(|clip| winners.contains(&clip.id()))
            .map(|clip| (clip.start_tick(), clip.end_tick()))
            .collect();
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
                clips.push(clip.clone());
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
                        piece.offset_frames = audio.offset_frames
                            + (into as f64 * frames_per_tick).round().max(0.0) as u64;
                        // The volume line goes with the part of the clip it was over.
                        piece.gain_points = audio.points_between(into, to - from);
                        if into > 0 {
                            piece.fade_in_ms = 0.0;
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
    tracks
}

/// Inserts a track at `index` (or at the end).
#[must_use]
pub fn insert_track(base: &[Arc<Track>], index: usize, track: Track) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    tracks.insert(index.min(tracks.len()), Arc::new(track));
    tracks
}

/// Removes a track.
#[must_use]
pub fn remove_track(base: &[Arc<Track>], id: TrackId) -> Vec<Arc<Track>> {
    base.iter()
        .filter(|track| track.id != id)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Note, TrackKind};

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
        let moved = move_clips(&tracks(), &ids(&[20]), -480, 0);
        let after = clear_under(&moved, &ids(&[20]), || 99, 1.0);
        assert_eq!(spans(&after[0]), [(10, 0, 480), (20, 480, 1440)]);
        // Covering c10 entirely removes it.
        let over = move_clips(&tracks(), &ids(&[20]), -960, 0);
        assert_eq!(
            spans(&clear_under(&over, &ids(&[20]), || 99, 1.0)[0]),
            [(20, 0, 960)]
        );
        // Untouched lanes are shared, not copied.
        assert!(Arc::ptr_eq(&after[1], &moved[1]));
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
            25.0,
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
            1.0,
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
        let moved = move_clips(&base, &ids(&[10]), 480, 1);
        assert_eq!(starts(&moved), [vec![(20, 960)], vec![(30, 0), (10, 480)]]);
        // Before zero and past the last lane: the block stops at the edge.
        let clamped = move_clips(&base, &ids(&[20]), -5_000, 3);
        assert_eq!(starts(&clamped), [vec![(10, 0)], vec![(20, 0), (30, 0)]]);
        let stuck = move_clips(&base, &ids(&[20, 30]), -5_000, 3);
        assert_eq!(
            starts(&stuck),
            starts(&base),
            "a block on both lanes cannot go down"
        );
        assert!(
            Arc::ptr_eq(&base[0], &move_clips(&base, &ids(&[30]), 10, 0)[0]),
            "untouched tracks are shared"
        );
    }

    #[test]
    fn duplicating_after_places_the_copies_where_the_block_ends_with_new_ids() {
        let base = tracks();
        let mut next = 100;
        let (after, copies) = duplicate_after(&base, &ids(&[10, 20]), || {
            next += 1;
            next
        });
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
        let shorter = resize_clips(&base, &ids(&[10]), -2_000, 240);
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
}
