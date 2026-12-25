//! Drum pattern editing as plain functions, for the drum editor.
//!
//! A row is one pad's notes (its pitch); a step is `step` ticks from the clip's start. Each
//! pattern function takes a clip's notes and returns the new list, sorted as the engine
//! schedules them, for one [`Edit::SetNotes`]. The `*_edit` functions build the undoable
//! steps for a pad's settings and a clip's swing.

use crate::{
    DrumPad, Edit, Instrument, Note, NoteId, Project, Swing, Track, TrackId, ids::ClipId,
    model::Clip,
};
use std::sync::Arc;

/// Pattern lengths offered, in bars.
pub const PATTERN_BARS: [u64; 3] = [1, 2, 4];

fn sorted(mut notes: Vec<Note>) -> Vec<Note> {
    notes.sort_by_key(|note| (note.start_tick, note.pitch, note.id));
    notes
}

/// A note on every `every`th step of a row, from the first, up to `length`; the row's other
/// notes go. A step that has a note already keeps it (its velocity and length).
#[must_use]
pub fn fill_row(
    notes: &[Note],
    pitch: u8,
    step: u64,
    every: u64,
    length: u64,
    velocity: u8,
    mut alloc: impl FnMut() -> u64,
) -> Vec<Note> {
    let (step, every) = (step.max(1), every.max(1));
    let on = |tick: u64| tick < length && (tick / step).is_multiple_of(every);
    let mut out: Vec<Note> = notes
        .iter()
        .filter(|note| note.pitch != pitch || (note.start_tick % step == 0 && on(note.start_tick)))
        .cloned()
        .collect();
    let mut tick = 0;
    while tick < length {
        if !out
            .iter()
            .any(|note| note.pitch == pitch && note.start_tick == tick)
        {
            out.push(Note::new(
                NoteId::new(alloc()),
                pitch,
                velocity,
                tick,
                step.min(length - tick),
            ));
        }
        tick += step * every;
    }
    sorted(out)
}

/// A row moved by `steps` (left when negative), round within the clip's `length`: what
/// goes off one end comes in at the other.
#[must_use]
pub fn shift_row(notes: &[Note], pitch: u8, step: u64, length: u64, steps: i64) -> Vec<Note> {
    let length = length.max(1);
    let by = (i128::from(steps) * i128::from(step)).rem_euclid(i128::from(length)) as u64;
    sorted(
        notes
            .iter()
            .map(|note| {
                if note.pitch != pitch || note.start_tick >= length {
                    return note.clone();
                }
                let start = (note.start_tick + by) % length;
                Note {
                    start_tick: start,
                    duration_ticks: note.duration_ticks.min(length - start).max(1),
                    ..note.clone()
                }
            })
            .collect(),
    )
}

/// A row without its notes.
#[must_use]
pub fn clear_row(notes: &[Note], pitch: u8) -> Vec<Note> {
    notes
        .iter()
        .filter(|note| note.pitch != pitch)
        .cloned()
        .collect()
}

/// The pattern twice: the notes inside `length` repeated after it, with new ids, and the
/// clip's new length. Notes hidden past the old end move past the new one, still hidden.
#[must_use]
pub fn double(notes: &[Note], length: u64, mut alloc: impl FnMut() -> u64) -> (Vec<Note>, u64) {
    let mut out = Vec::with_capacity(notes.len() * 2);
    for note in notes {
        if note.start_tick < length {
            out.push(note.clone());
            out.push(Note {
                id: NoteId::new(alloc()),
                start_tick: note.start_tick + length,
                ..note.clone()
            });
        } else {
            out.push(Note {
                start_tick: note.start_tick + length,
                ..note.clone()
            });
        }
    }
    (sorted(out), length * 2)
}

/// A clip's length for a pattern of `bars` bars. Notes past it stay in the clip, hidden,
/// and come back when it grows again.
#[must_use]
pub fn pattern_length(bars: u64, ticks_per_bar: u64) -> u64 {
    bars.max(1) * ticks_per_bar
}

/// One undoable step changing a drum pad's settings (mute, solo, name…), or
/// `None` when nothing would change. Pan and the knobs go through [`crate::Param::Drum`].
#[must_use]
pub fn pad_edit(
    project: &Project,
    track: TrackId,
    pad: usize,
    label: &'static str,
    change: impl FnOnce(&mut DrumPad),
) -> Option<Edit> {
    edit_track(project, track, label, |track| {
        let Some(Instrument::Drums(drums)) = track.instrument.as_mut() else {
            return;
        };
        if let Some(pad) = drums.pads.get_mut(pad) {
            change(pad);
            pad.mend();
        }
    })
}

/// One undoable step putting a pad in a choke group, or in none ([`crate::DrumSettings::set_choke`]).
#[must_use]
pub fn choke_edit(
    project: &Project,
    track: TrackId,
    pad: usize,
    group: Option<u8>,
) -> Option<Edit> {
    let label = justice_i18n::msg("Set Choke Group");
    edit_track(project, track, label, |track| {
        if let Some(Instrument::Drums(drums)) = track.instrument.as_mut() {
            drums.set_choke(pad, group);
        }
    })
}

/// One undoable step setting a MIDI clip's swing, or `None` when nothing would change.
#[must_use]
pub fn swing_edit(project: &Project, track: TrackId, clip: ClipId, swing: Swing) -> Option<Edit> {
    let mut swing = swing;
    swing.mend();
    edit_track(project, track, justice_i18n::msg("Set Swing"), |track| {
        for one in &mut track.clips {
            if let Clip::Midi(midi) = one
                && midi.id == clip
            {
                midi.swing = swing;
            }
        }
    })
}

fn edit_track(
    project: &Project,
    track: TrackId,
    label: &'static str,
    change: impl FnOnce(&mut Track),
) -> Option<Edit> {
    let index = project.tracks.iter().position(|one| one.id == track)?;
    let mut after = project.tracks.clone();
    change(Arc::make_mut(&mut after[index]));
    (after[index] != project.tracks[index]).then(|| Edit::SetTracks {
        label,
        before: project.tracks.clone(),
        after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DrumSettings, MidiClip, SampleRate, Tempo, TrackKind};

    const S: u64 = 240;

    fn ids() -> impl FnMut() -> u64 {
        let mut next = 100;
        move || {
            next += 1;
            next
        }
    }

    fn starts(notes: &[Note], pitch: u8) -> Vec<u64> {
        notes
            .iter()
            .filter(|note| note.pitch == pitch)
            .map(|note| note.start_tick)
            .collect()
    }

    #[test]
    fn a_row_is_filled_every_second_or_fourth_step() {
        let other = Note::new(NoteId::new(1), 38, 90, S, S);
        let kept = Note::new(NoteId::new(2), 36, 50, 4 * S, S);
        let stray = Note::new(NoteId::new(3), 36, 50, 3 * S, S);
        let notes = [other.clone(), kept.clone(), stray];
        let filled = fill_row(&notes, 36, S, 4, 16 * S, 100, ids());
        assert_eq!(starts(&filled, 36), [0, 4 * S, 8 * S, 12 * S]);
        assert!(filled.contains(&kept) && filled.contains(&other));
        let filled = fill_row(&[], 36, S, 2, 8 * S, 100, ids());
        assert_eq!(starts(&filled, 36), [0, 2 * S, 4 * S, 6 * S]);
    }

    #[test]
    fn a_row_shifts_round() {
        let notes = [
            Note::new(NoteId::new(1), 36, 100, 0, S),
            Note::new(NoteId::new(2), 36, 100, 15 * S, S),
            Note::new(NoteId::new(3), 38, 100, 4 * S, S),
        ];
        let right = shift_row(&notes, 36, S, 16 * S, 1);
        assert_eq!(starts(&right, 36), [0, S]);
        assert_eq!(starts(&right, 38), [4 * S]);
        let left = shift_row(&notes, 36, S, 16 * S, -1);
        assert_eq!(starts(&left, 36), [14 * S, 15 * S]);
        assert_eq!(
            shift_row(&left, 36, S, 16 * S, 1),
            shift_row(&notes, 36, S, 16 * S, 0)
        );
    }

    #[test]
    fn a_row_clears_and_the_others_stay() {
        let notes = [
            Note::new(NoteId::new(1), 36, 100, 0, S),
            Note::new(NoteId::new(2), 38, 100, 0, S),
        ];
        assert_eq!(starts(&clear_row(&notes, 36), 36), [] as [u64; 0]);
        assert_eq!(clear_row(&notes, 36).len(), 1);
    }

    #[test]
    fn doubling_repeats_the_pattern_with_new_ids_and_keeps_hidden_notes_hidden() {
        let notes = [
            Note::new(NoteId::new(1), 36, 100, 0, S),
            Note::new(NoteId::new(2), 38, 100, 4 * S, S),
            Note::new(NoteId::new(3), 36, 100, 20 * S, S),
        ];
        let (doubled, length) = double(&notes, 16 * S, ids());
        assert_eq!(length, 32 * S);
        assert_eq!(starts(&doubled, 36), [0, 16 * S, 36 * S]);
        assert_eq!(starts(&doubled, 38), [4 * S, 20 * S]);
        let mut seen: Vec<_> = doubled.iter().map(|note| note.id).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), doubled.len());
    }

    #[test]
    fn a_pattern_length_is_whole_bars() {
        assert_eq!(pattern_length(2, 3_840), 7_680);
        assert_eq!(pattern_length(0, 3_840), 3_840);
    }

    fn drum_project() -> (Project, TrackId, ClipId) {
        let mut project = Project::new(
            "Test",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        let track = TrackId::new(project.alloc_id());
        let clip = ClipId::new(project.alloc_id());
        let mut drums = Track::new(track, "Drums", TrackKind::Instrument);
        drums.instrument = Some(Instrument::Drums(DrumSettings::default()));
        drums
            .clips
            .push(Clip::Midi(MidiClip::new(clip, "Beat", 0, 3_840)));
        project.tracks.push(Arc::new(drums));
        (project, track, clip)
    }

    #[test]
    fn pad_and_swing_changes_are_undoable_steps() {
        let (mut project, track, clip) = drum_project();
        let edit = pad_edit(&project, track, 0, "Mute Pad", |pad| pad.mute = true).unwrap();
        let before = project.clone();
        edit.apply(&mut project).unwrap();
        assert!(
            project.tracks[0]
                .instrument
                .as_ref()
                .and_then(Instrument::drums)
                .unwrap()
                .pads[0]
                .mute
        );
        edit.revert(&mut project).unwrap();
        assert_eq!(project, before);
        // Nothing to change, no step; a choke group out of range is mended.
        assert!(pad_edit(&project, track, 0, "Mute Pad", |pad| pad.mute = false).is_none());
        let swing = Swing {
            amount: 2.0,
            ..Swing::default()
        };
        let edit = swing_edit(&project, track, clip, swing).unwrap();
        edit.apply(&mut project).unwrap();
        assert_eq!(
            project.midi_clip(track, clip).unwrap().swing.amount,
            Swing::MAX
        );
        assert!(project.validate().is_ok());
    }
}
