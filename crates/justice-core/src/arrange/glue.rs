//! Glue: two or more MIDI clips of one track become one clip.
//!
//! The glued clip takes the first clip's id, name and swing, starts where the earliest starts
//! and ends where the latest ends; every note keeps its id (ids are unique in the project) and
//! moves to the new clip's time. A note a clip kept past its own end (not played) is left
//! out, and one crossing a clip's end is cut there, so the glued clip plays what the clips
//! played. A muted clip's notes come in muted; the glued clip is muted only if all were.
//! Clips with different swing are refused: one swing can't play both.

use crate::controls::{Control, ControlLane};
use crate::{Clip, ClipId, MidiClip, Note, Track, notes};
use std::{collections::BTreeSet, sync::Arc};

/// Why clips can't be glued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlueError {
    /// Fewer than two MIDI clips of one track are selected.
    TooFew,
    /// The selection spans tracks, or takes in audio clips.
    Mixed,
    /// The clips have different swing.
    SwingDiffers,
}

/// Glues the selected MIDI clips, all on one track, into one. Returns the new tracks and the
/// glued clip's id.
///
/// # Errors
/// [`GlueError`] when the selection can't be glued; nothing changes then.
pub fn glue_midi(
    base: &[Arc<Track>],
    selected: &BTreeSet<ClipId>,
) -> Result<(Vec<Arc<Track>>, ClipId), GlueError> {
    let holders: Vec<usize> = base
        .iter()
        .enumerate()
        .filter(|(_, track)| track.clips.iter().any(|clip| selected.contains(&clip.id())))
        .map(|(index, _)| index)
        .collect();
    let [index] = holders[..] else {
        return Err(if holders.is_empty() {
            GlueError::TooFew
        } else {
            GlueError::Mixed
        });
    };
    let track = &base[index];
    if selected.len() < 2 {
        return Err(GlueError::TooFew);
    }
    let mut chosen: Vec<&MidiClip> = Vec::new();
    for clip in track
        .clips
        .iter()
        .filter(|clip| selected.contains(&clip.id()))
    {
        match clip {
            Clip::Midi(midi) => chosen.push(midi),
            Clip::Audio(_) => return Err(GlueError::Mixed),
        }
    }
    if chosen.len() < 2 {
        return Err(GlueError::TooFew);
    }
    chosen.sort_by_key(|clip| (clip.start_tick, clip.id));
    if chosen.iter().any(|clip| clip.swing != chosen[0].swing) {
        return Err(GlueError::SwingDiffers);
    }
    let start = chosen[0].start_tick;
    let end = chosen
        .iter()
        .map(|clip| clip.start_tick + clip.length_ticks)
        .max()
        .unwrap_or(start);
    let all_muted = chosen.iter().all(|clip| clip.muted);
    let mut glued_notes: Vec<Note> = Vec::new();
    for clip in &chosen {
        let shift = clip.start_tick - start;
        for note in clip
            .notes
            .iter()
            .filter(|note| note.start_tick < clip.length_ticks)
        {
            let mut note = note.clone();
            note.duration_ticks = note
                .duration_ticks
                .min(clip.length_ticks - note.start_tick)
                .max(1);
            note.start_tick += shift;
            note.muted |= clip.muted && !all_muted;
            glued_notes.push(note);
        }
    }
    glued_notes.sort_by_key(|note| (note.start_tick, note.pitch, note.id));
    let first = chosen[0];
    let controls = glued_lanes(&chosen, start);
    let glued = MidiClip {
        controls,
        start_tick: start,
        length_ticks: end - start,
        notes: Arc::new(notes::without_copies(glued_notes, |_| false)),
        muted: all_muted,
        ..first.clone()
    };
    let id = glued.id;
    let mut new_track = (**track).clone();
    new_track.clips = track
        .clips
        .iter()
        .filter_map(|clip| {
            if clip.id() == id {
                Some(Clip::Midi(glued.clone()))
            } else if selected.contains(&clip.id()) {
                None
            } else {
                Some(clip.clone())
            }
        })
        .collect();
    let mut tracks = base.to_vec();
    tracks[index] = Arc::new(new_track);
    Ok((tracks, id))
}

/// One lane per control over all of `chosen`, their ticks from `start`. Where a clip lacks
/// a control its value is the control's rest; each clip's first and last value is pinned by
/// a point, so nothing slides across a seam; in the space between two clips it rests.
fn glued_lanes(chosen: &[&MidiClip], start: u64) -> Vec<ControlLane> {
    let mut controls: Vec<Control> = Vec::new();
    for lane in chosen.iter().flat_map(|clip| clip.controls.iter()) {
        if !controls.contains(&lane.control) {
            controls.push(lane.control);
        }
    }
    controls
        .into_iter()
        .map(|control| {
            let mut out = ControlLane::new(control);
            for (index, clip) in chosen.iter().enumerate() {
                let shift = clip.start_tick - start;
                // Space before the next clip: the control rests there, as it did unglued.
                if let Some(next) = chosen.get(index + 1) {
                    let end = clip.start_tick + clip.length_ticks;
                    if end < next.start_tick {
                        out.put(end - start, control.rest());
                        out.put(next.start_tick - 1 - start, control.rest());
                    }
                }
                let last = clip.length_ticks.saturating_sub(1);
                match clip.controls.iter().find(|lane| lane.control == control) {
                    Some(lane) => {
                        let part = lane.between(0, clip.length_ticks.max(1));
                        for (tick, value) in
                            [(0, part.value_at(0.0)), (last, part.value_at(last as f64))]
                        {
                            if let Some(value) = value {
                                out.put(shift + tick, value);
                            }
                        }
                        for point in &part.points {
                            out.put(shift + point.tick, point.value);
                        }
                    }
                    None => {
                        out.put(shift, control.rest());
                        out.put(shift + last, control.rest());
                    }
                }
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoteId, TrackId, TrackKind};

    fn clip(id: u64, start: u64, length: u64, notes: &[(u64, u64, u64)]) -> Clip {
        let mut clip = MidiClip::new(ClipId::new(id), format!("c{id}"), start, length);
        clip.notes = Arc::new(
            notes
                .iter()
                .map(|(nid, at, len)| Note::new(NoteId::new(*nid), 60, 100, *at, *len))
                .collect(),
        );
        Clip::Midi(clip)
    }

    fn track(clips: Vec<Clip>) -> Vec<Arc<Track>> {
        let mut track = Track::new(TrackId::new(1), "t", TrackKind::Instrument);
        track.clips = clips;
        vec![Arc::new(track)]
    }

    fn pick(ids: &[u64]) -> BTreeSet<ClipId> {
        ids.iter().copied().map(ClipId::new).collect()
    }

    fn midi(tracks: &[Arc<Track>], id: ClipId) -> MidiClip {
        match tracks[0].clips.iter().find(|c| c.id() == id) {
            Some(Clip::Midi(m)) => m.clone(),
            _ => panic!("no midi clip"),
        }
    }

    #[test]
    fn two_clips_become_one_with_notes_in_place() {
        let tracks = track(vec![
            clip(1, 0, 960, &[(1, 0, 240), (2, 900, 200)]),
            clip(2, 1920, 960, &[(3, 0, 240)]),
            clip(3, 5000, 960, &[]),
        ]);
        let (after, id) = glue_midi(&tracks, &pick(&[1, 2])).unwrap();
        assert_eq!(id, ClipId::new(1));
        assert_eq!(after[0].clips.len(), 2);
        let glued = midi(&after, id);
        assert_eq!((glued.start_tick, glued.length_ticks), (0, 2880));
        let placed: Vec<(u64, u64)> = glued
            .notes
            .iter()
            .map(|n| (n.start_tick, n.duration_ticks))
            .collect();
        // The note crossing the first clip's end is cut there.
        assert_eq!(placed, vec![(0, 240), (900, 60), (1920, 240)]);
    }

    #[test]
    fn muted_clips_bring_muted_notes_and_notes_past_an_end_go() {
        let mut quiet = clip(2, 960, 960, &[(3, 0, 240), (4, 2000, 10)]);
        if let Clip::Midi(m) = &mut quiet {
            m.muted = true;
        }
        let tracks = track(vec![clip(1, 0, 960, &[(1, 0, 240)]), quiet]);
        let (after, id) = glue_midi(&tracks, &pick(&[1, 2])).unwrap();
        let glued = midi(&after, id);
        assert!(!glued.muted);
        assert_eq!(glued.notes.len(), 2);
        assert!(
            glued
                .notes
                .iter()
                .any(|n| n.id == NoteId::new(3) && n.muted)
        );
    }

    #[test]
    fn glue_refuses_what_it_cannot_play_alike() {
        let tracks = track(vec![clip(1, 0, 960, &[])]);
        assert_eq!(glue_midi(&tracks, &pick(&[1])), Err(GlueError::TooFew));
        // One audio clip is too few as well, not of the wrong kind.
        let voice = crate::AudioClip::new(ClipId::new(5), "Voice", 0, 960, "a.wav");
        let tracks = track(vec![Clip::Audio(voice)]);
        assert_eq!(glue_midi(&tracks, &pick(&[5])), Err(GlueError::TooFew));
        let mut swung = clip(2, 960, 960, &[]);
        if let Clip::Midi(m) = &mut swung {
            m.swing.amount = 0.3;
        }
        let tracks = track(vec![clip(1, 0, 960, &[]), swung]);
        assert_eq!(
            glue_midi(&tracks, &pick(&[1, 2])),
            Err(GlueError::SwingDiffers)
        );
    }

    #[test]
    fn glued_lanes_keep_each_clip_s_values_and_rest_where_one_has_none() {
        let mut a = MidiClip::new(ClipId::new(1), "a", 0, 960);
        let mut bend = ControlLane::new(Control::PitchBend);
        bend.put(0, 0.5);
        a.controls = vec![bend];
        let b = MidiClip::new(ClipId::new(2), "b", 960, 960);
        let lanes = glued_lanes(&[&a, &b], 0);
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].value_at(0.0), Some(0.5));
        assert_eq!(lanes[0].value_at(959.0), Some(0.5));
        assert_eq!(lanes[0].value_at(960.0), Some(Control::PitchBend.rest()));
        assert_eq!(lanes[0].value_at(1919.0), Some(Control::PitchBend.rest()));
    }

    #[test]
    fn glued_lanes_rest_in_the_space_between_clips() {
        let bent = |id, at| {
            let mut clip = MidiClip::new(ClipId::new(id), "c", at, 960);
            let mut bend = ControlLane::new(Control::PitchBend);
            bend.put(0, 0.5);
            clip.controls = vec![bend];
            clip
        };
        let (a, b) = (bent(1, 0), bent(2, 1920));
        let lanes = glued_lanes(&[&a, &b], 0);
        let rest = Control::PitchBend.rest();
        assert_eq!(lanes[0].value_at(959.0), Some(0.5));
        assert_eq!(lanes[0].value_at(1440.0), Some(rest));
        assert_eq!(lanes[0].value_at(1920.0), Some(0.5));
    }
}
