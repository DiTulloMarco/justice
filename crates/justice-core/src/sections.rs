//! Editing the song by sections: duplicating, deleting and inserting a stretch of time on
//! every track at once, as verses and choruses are built.
//!
//! Clips are cut at the edges of the stretch, and what lies after it moves with its
//! automation, the master's automation and the punch range. Each function returns one
//! [`Edit`], or `None` when it would change nothing.

use crate::{AutomationLane, Clip, ClipId, Edit, Project, Track, arrange};
use std::{collections::BTreeSet, sync::Arc};

/// Repeats the time from `from` to `to` right after itself.
#[must_use]
pub fn duplicate(
    project: &Project,
    (from, to): (u64, u64),
    alloc: &mut dyn FnMut() -> u64,
) -> Option<Edit> {
    let length = to.checked_sub(from).filter(|length| *length > 0)?;
    let time = crate::SongTime::of(project).duplicate_time(from, to);
    let times = Times::new(project, &time);
    let mut tracks = cut(project, &[from, to], alloc);
    for track in &mut tracks {
        if track.clips.iter().any(|clip| clip.end_tick() > from) {
            let track = Arc::make_mut(track);
            let copies: Vec<Clip> = track
                .clips
                .iter()
                .filter(|clip| (from..to).contains(&clip.start_tick()))
                .map(|clip| {
                    let mut copy = arrange::copy_clip(clip, &mut *alloc);
                    times.move_to(&mut copy, clip.start_tick() + length);
                    copy
                })
                .collect();
            shift(track, to, length, &times);
            track.clips.extend(copies);
            sort(track);
        }
    }
    edit(
        project,
        justice_i18n::msg("Duplicate Time"),
        (from, to),
        (
            crate::markers::duplicate_time(&project.markers, from, to, alloc),
            time,
        ),
        tracks,
        |lane| {
            duplicate_points(lane, from, to);
        },
        |tick| if tick >= to { tick + length } else { tick },
    )
}

/// Removes the time from `from` to `to`: what lies after it closes the gap.
#[must_use]
pub fn delete(
    project: &Project,
    (from, to): (u64, u64),
    alloc: &mut dyn FnMut() -> u64,
) -> Option<Edit> {
    let length = to.checked_sub(from).filter(|length| *length > 0)?;
    let time = crate::SongTime::of(project).delete_time(from, to);
    let times = Times::new(project, &time);
    let mut tracks = cut(project, &[from, to], alloc);
    for track in &mut tracks {
        if track.clips.iter().any(|clip| clip.end_tick() > from) {
            let track = Arc::make_mut(track);
            track
                .clips
                .retain(|clip| !(from..to).contains(&clip.start_tick()));
            for clip in &mut track.clips {
                let start = clip.start_tick();
                if start >= to {
                    times.move_to(clip, start - length);
                }
            }
            sort(track);
        }
    }
    edit(
        project,
        justice_i18n::msg("Delete Time"),
        (from, to),
        (
            crate::markers::delete_time(&project.markers, from, to),
            time,
        ),
        tracks,
        |lane| {
            delete_points(lane, from, to);
        },
        |tick| {
            if tick >= to {
                tick - length
            } else {
                tick.min(from)
            }
        },
    )
}

/// Inserts `length` ticks of empty time at `at`.
#[must_use]
pub fn insert(
    project: &Project,
    at: u64,
    length: u64,
    alloc: &mut dyn FnMut() -> u64,
) -> Option<Edit> {
    if length == 0 {
        return None;
    }
    let time = crate::SongTime::of(project).insert_time(at, length);
    let times = Times::new(project, &time);
    let mut tracks = cut(project, &[at], alloc);
    for track in &mut tracks {
        if track.clips.iter().any(|clip| clip.start_tick() >= at) {
            shift(Arc::make_mut(track), at, length, &times);
        }
    }
    edit(
        project,
        justice_i18n::msg("Insert Time"),
        (at, at + length),
        (
            crate::markers::insert_time(&project.markers, at, length),
            time,
        ),
        tracks,
        |lane| {
            insert_points(lane, at, length);
        },
        |tick| if tick >= at { tick + length } else { tick },
    )
}

/// The tracks with every clip cut where `places` fall inside it.
fn cut(project: &Project, places: &[u64], alloc: &mut dyn FnMut() -> u64) -> Vec<Arc<Track>> {
    let time = crate::Timing::of(project);
    let mut tracks = project.tracks.clone();
    for at in places {
        let all: BTreeSet<ClipId> = tracks
            .iter()
            .flat_map(|track| track.clips.iter().map(Clip::id))
            .collect();
        tracks = arrange::split_clips(&tracks, &all, *at, &mut *alloc, &time).0;
    }
    tracks
}

fn edit(
    project: &Project,
    label: &'static str,
    range: (u64, u64),
    (markers, time): (Vec<crate::Marker>, crate::SongTime),
    mut tracks: Vec<Arc<Track>>,
    points: impl Fn(&mut AutomationLane),
    moved: impl Fn(u64) -> u64,
) -> Option<Edit> {
    for track in &mut tracks {
        if !track.automation.is_empty() {
            Arc::make_mut(track).automation.iter_mut().for_each(&points);
        }
    }
    let mut master = project.master_automation.clone();
    master.iter_mut().for_each(&points);
    let punch = project
        .punch
        .map(|(start, end)| (moved(start), moved(end)))
        .filter(|(start, end)| end > start);
    let edit = Edit::SetTime {
        tracks: Box::new(Edit::SetTracks {
            label,
            before: project.tracks.clone(),
            after: tracks,
        }),
        master_before: project.master_automation.clone(),
        master_after: master,
        punch_before: project.punch,
        punch_after: punch,
        range,
        markers_before: Arc::new(project.markers.clone()),
        markers_after: Arc::new(markers),
        time_before: Arc::new(crate::SongTime::of(project)),
        time_after: Arc::new(time),
    };
    (!edit.is_noop()).then_some(edit)
}

/// The song's time before and after a section edit: a clip it moves lands under the new.
struct Times {
    old: crate::Timing,
    new: crate::Timing,
}

impl Times {
    fn new(project: &Project, time: &crate::SongTime) -> Self {
        Self {
            old: crate::Timing::of(project),
            new: crate::Timing::of_time(time, project.sample_rate),
        }
    }

    /// Moves a clip to `tick`; an audio clip is retimed for where it lands.
    fn move_to(&self, clip: &mut Clip, tick: u64) {
        let from = clip.start_tick();
        set_start(clip, tick);
        if let Clip::Audio(audio) = clip {
            audio.retime(from, &self.old, &self.new);
        }
    }
}

fn set_start(clip: &mut Clip, tick: u64) {
    match clip {
        Clip::Midi(clip) => clip.start_tick = tick,
        Clip::Audio(clip) => clip.start_tick = tick,
    }
}

/// Moves the clips from `at` on by `length` later.
fn shift(track: &mut Track, at: u64, length: u64, times: &Times) {
    for clip in &mut track.clips {
        let start = clip.start_tick();
        if start >= at {
            times.move_to(clip, start + length);
        }
    }
}

fn sort(track: &mut Track) {
    track
        .clips
        .sort_by_key(|clip| (clip.start_tick(), clip.id()));
}

fn shift_points(lane: &mut AutomationLane, at: u64, length: u64) {
    for point in &mut lane.points {
        if point.tick >= at {
            point.tick += length;
        }
    }
}

/// Holds the value at `at` through the new time.
fn insert_points(lane: &mut AutomationLane, at: u64, length: u64) {
    let crosses = lane.points.first().is_some_and(|p| p.tick < at)
        && lane.points.last().is_some_and(|p| p.tick >= at);
    let value = lane.value_at(at as f64);
    shift_points(lane, at, length);
    if let Some(value) = value.filter(|_| crosses) {
        lane.put(at, value);
        lane.put(at + length, value);
    }
}

/// Keeps the values on both sides of the cut: a step, one tick wide, where they differ.
fn delete_points(lane: &mut AutomationLane, from: u64, to: u64) {
    let (Some(first), Some(last)) = (lane.points.first(), lane.points.last()) else {
        return;
    };
    if last.tick < from {
        return;
    }
    let (starts_before, untouched) = (first.tick < from, first.tick >= to);
    let (before, after) = (lane.value_at(from as f64), lane.value_at(to as f64));
    lane.points.retain(|p| p.tick < from || p.tick >= to);
    for point in &mut lane.points {
        if point.tick >= to {
            point.tick -= to - from;
        }
    }
    if untouched {
        return;
    }
    if let (Some(before), Some(after)) = (before, after) {
        if starts_before && before != after {
            lane.put(from - 1, before);
        }
        lane.put(from, after);
    }
}

/// Repeats the values of the stretch, starting again from its first one.
fn duplicate_points(lane: &mut AutomationLane, from: u64, to: u64) {
    let (Some(first), Some(last)) = (lane.points.first(), lane.points.last()) else {
        return;
    };
    if last.tick < from {
        return;
    }
    let (length, untouched) = (to - from, first.tick >= to);
    let at = |tick: u64| lane.value_at(tick as f64);
    let (start, end, after) = (at(from), at(to - 1), at(to));
    let inside: Vec<_> = lane
        .points
        .iter()
        .copied()
        .filter(|p| (from..to).contains(&p.tick))
        .collect();
    shift_points(lane, to, length);
    if untouched {
        return;
    }
    if let (Some(start), Some(end), Some(after)) = (start, end, after) {
        if to - 1 > from && start != end {
            lane.put(to - 1, end);
        }
        lane.put(to, start);
        for point in inside {
            lane.put_curved(point.tick + length, point.value, Some(point.curve));
        }
        if start != end {
            lane.put(to + length - 1, end);
        }
        lane.put(to + length, after);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AudioClip, AutomationPoint, MidiClip, Note, NoteId, Param, SampleRate, Tempo, TrackId,
        TrackKind,
    };

    const BAR: u64 = 3_840;

    /// Bars 1 to 4 of a MIDI clip with a note on each bar, an audio clip over the same four
    /// bars, and a short clip in bar 5.
    fn song() -> Project {
        let mut project = Project::new(
            "Sections",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let notes = (0..4)
            .map(|bar| Note::new(NoteId::new(100 + bar), 60 + bar as u8, 100, bar * BAR, 480))
            .collect();
        let midi = |id, start, length, notes: Vec<Note>| {
            Clip::Midi(MidiClip {
                id: ClipId::new(id),
                name: "Part".into(),
                start_tick: start,
                length_ticks: length,
                notes: Arc::new(notes),
                muted: false,
                swing: crate::Swing::default(),
                controls: Vec::new(),
            })
        };
        let mut keys = Track::new(TrackId::new(1), "Keys", TrackKind::Instrument);
        keys.clips = vec![
            midi(10, 0, 4 * BAR, notes),
            midi(11, 4 * BAR, BAR, Vec::new()),
        ];
        let mut voice = Track::new(TrackId::new(2), "Voice", TrackKind::Audio);
        voice.clips = vec![Clip::Audio(AudioClip::new(
            ClipId::new(12),
            "Voice",
            0,
            4 * BAR,
            "samples/voice.wav",
        ))];
        project.tracks = vec![Arc::new(keys), Arc::new(voice)];
        project.next_id = 1_000;
        project
    }

    fn apply(
        project: &mut Project,
        make: impl Fn(&Project, &mut dyn FnMut() -> u64) -> Option<Edit>,
    ) -> Edit {
        let mut next = project.next_id;
        let edit = make(project, &mut || {
            next += 1;
            next - 1
        })
        .expect("changes the song");
        project.next_id = next;
        edit.apply(project).expect("applies");
        project.validate().expect("valid");
        edit
    }

    /// Where the clips of a track start and end, in bars.
    fn bars(project: &Project, track: usize) -> Vec<(u64, u64)> {
        project.tracks[track]
            .clips
            .iter()
            .map(|clip| (clip.start_tick() / BAR, clip.end_tick() / BAR))
            .collect()
    }

    /// The pitches of a track's notes with the bar each is in.
    fn notes(project: &Project) -> Vec<(u64, u8)> {
        project.tracks[0]
            .midi_clips()
            .flat_map(|clip| {
                clip.notes
                    .iter()
                    .map(|note| ((clip.start_tick + note.start_tick) / BAR, note.pitch))
            })
            .collect()
    }

    #[test]
    fn markers_carried_by_the_time_edits_come_back_on_undo() {
        let marker = |id: u64, bar: u64, name: &str| crate::Marker {
            id: crate::MarkerId::new(id),
            tick: bar * BAR,
            name: name.to_owned(),
            color: None,
        };
        let mut start = song();
        start.markers = vec![
            marker(900, 0, "Intro"),
            marker(901, 2, "Verse"),
            marker(902, 4, "Drop"),
        ];
        let at = |project: &Project| -> Vec<(u64, String)> {
            project
                .markers
                .iter()
                .map(|m| (m.tick / BAR, m.name.clone()))
                .collect()
        };
        let names = |list: &[(u64, &str)]| -> Vec<(u64, String)> {
            list.iter()
                .map(|(bar, name)| (*bar, (*name).to_owned()))
                .collect()
        };
        // Insert a bar at bar 3: Verse (bar 2) and Drop (bar 4) move on.
        let mut project = start.clone();
        let edit = apply(&mut project, |p, alloc| insert(p, 2 * BAR, BAR, alloc));
        assert_eq!(
            at(&project),
            names(&[(0, "Intro"), (3, "Verse"), (5, "Drop")])
        );
        edit.revert(&mut project).expect("undo");
        assert_eq!(project.markers, start.markers);
        // Delete bars 3–4: Verse inside goes, Drop on the end moves to bar 2.
        let mut project = start.clone();
        let edit = apply(&mut project, |p, alloc| {
            delete(p, (2 * BAR, 4 * BAR), alloc)
        });
        assert_eq!(at(&project), names(&[(0, "Intro"), (2, "Drop")]));
        edit.revert(&mut project).expect("undo");
        assert_eq!(project.markers, start.markers);
        // Duplicate bars 3–4: Verse copied with a new id to bar 4, Drop moves to bar 6.
        let mut project = start.clone();
        let edit = apply(&mut project, |p, alloc| {
            duplicate(p, (2 * BAR, 4 * BAR), alloc)
        });
        assert_eq!(
            at(&project),
            names(&[(0, "Intro"), (2, "Verse"), (4, "Verse"), (6, "Drop")])
        );
        assert_ne!(project.markers[1].id, project.markers[2].id);
        edit.revert(&mut project).expect("undo");
        assert_eq!(project.markers, start.markers);
    }

    #[test]
    fn duplicating_time_takes_only_the_bars_of_the_range() {
        let before = song();
        let mut project = before.clone();
        let edit = apply(&mut project, |p, alloc| duplicate(p, (0, 2 * BAR), alloc));
        assert_eq!(bars(&project, 0), [(0, 2), (2, 4), (4, 6), (6, 7)]);
        assert_eq!(
            notes(&project),
            [(0, 60), (1, 61), (2, 60), (3, 61), (4, 62), (5, 63)]
        );
        assert_eq!(bars(&project, 1), [(0, 2), (2, 4), (4, 6)]);
        // The audio: the copy starts its file again, the rest goes on where it was cut.
        let offsets: Vec<u64> = project.tracks[1]
            .clips
            .iter()
            .filter_map(|clip| match clip {
                Clip::Audio(audio) => Some(audio.offset_frames),
                Clip::Midi(_) => None,
            })
            .collect();
        assert_eq!(offsets, [0, 0, 192_000]);
        edit.revert(&mut project).expect("reverts");
        assert_eq!(project.tracks, before.tracks);
    }

    #[test]
    fn deleting_time_closes_the_gap() {
        let mut project = song();
        project.punch = Some((2 * BAR, 5 * BAR));
        let edit = apply(&mut project, |p, alloc| delete(p, (BAR, 3 * BAR), alloc));
        assert_eq!(bars(&project, 0), [(0, 1), (1, 2), (2, 3)]);
        assert_eq!(notes(&project), [(0, 60), (1, 63)]);
        assert_eq!(project.punch, Some((BAR, 3 * BAR)));
        edit.revert(&mut project).expect("reverts");
        assert_eq!(project.punch, Some((2 * BAR, 5 * BAR)));
        assert_eq!(bars(&project, 0), [(0, 4), (4, 5)]);
        // A punch range inside what is deleted goes with it.
        project.punch = Some((BAR, 2 * BAR));
        apply(&mut project, |p, alloc| delete(p, (BAR, 3 * BAR), alloc));
        assert_eq!(project.punch, None);
    }

    #[test]
    fn inserting_time_opens_a_gap() {
        let mut project = song();
        apply(&mut project, |p, alloc| insert(p, 2 * BAR, BAR, alloc));
        assert_eq!(bars(&project, 0), [(0, 2), (3, 5), (5, 6)]);
        assert_eq!(notes(&project), [(0, 60), (1, 61), (3, 62), (4, 63)]);
        // Past the end of everything there is nothing to move.
        let mut ids = || 0;
        assert!(insert(&project, 40 * BAR, BAR, &mut ids).is_none());
        assert!(delete(&project, (BAR, BAR), &mut ids).is_none());
    }

    /// A lane that rises from -20 to 0 dB over four bars.
    fn ramp() -> AutomationLane {
        let mut lane = AutomationLane::new(Param::TrackVolume(TrackId::new(1)));
        lane.points = [(0, -20.0), (4 * BAR, 0.0)]
            .map(|(tick, value)| AutomationPoint {
                tick,
                value,
                curve: 0.0,
            })
            .to_vec();
        lane
    }

    #[test]
    fn automation_moves_with_the_time() {
        let was = ramp();
        let at = |lane: &AutomationLane, tick: u64| lane.value_at(tick as f64).expect("a value");
        // Away from the one-tick steps, the values are those of the bars they came from.
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.2, "{a} {b}");
        let half = BAR / 2;

        let mut lane = ramp();
        duplicate_points(&mut lane, BAR, 2 * BAR);
        for (now, then) in [(0, 0), (1, 1), (2, 1), (3, 2), (4, 3)] {
            close(at(&lane, now * BAR + half), at(&was, then * BAR + half));
        }

        let mut lane = ramp();
        delete_points(&mut lane, BAR, 2 * BAR);
        for (now, then) in [(0, 0), (1, 2), (2, 3)] {
            close(at(&lane, now * BAR + half), at(&was, then * BAR + half));
        }

        let mut lane = ramp();
        insert_points(&mut lane, BAR, BAR);
        close(at(&lane, half), at(&was, half));
        close(at(&lane, BAR + half), at(&was, BAR));
        close(at(&lane, 2 * BAR + half), at(&was, BAR + half));

        // Points all before the time: nothing to do. All after it: they only move.
        let mut lane = ramp();
        duplicate_points(&mut lane, 5 * BAR, 6 * BAR);
        assert_eq!(lane, was);
        lane.points.remove(0);
        insert_points(&mut lane, BAR, BAR);
        assert_eq!(lane.points.len(), 1);
        assert_eq!(lane.points[0].tick, 5 * BAR);
    }

    #[test]
    fn the_masters_automation_moves_and_comes_back() {
        let mut project = song();
        let mut lane = ramp();
        lane.param = Param::MasterVolume;
        project.master_automation = vec![lane.clone()];
        let edit = apply(&mut project, |p, alloc| insert(p, 0, BAR, alloc));
        assert_eq!(project.master_automation[0].points[0].tick, BAR);
        edit.revert(&mut project).expect("reverts");
        assert_eq!(project.master_automation, [lane]);
    }
}
