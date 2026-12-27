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

/// How the Fill Steps panel sets a row: from the row as it was when the panel opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    /// The row's own steps, moved round by this many steps (0 leaves them).
    Keep { shift: u64 },
    /// A step every `every` steps, the first on step `start` (counted from 1); the row's
    /// other steps go.
    Every { every: u64, start: u64 },
}

/// A row set as `fill` says, from `base`, its steps `step` ticks long, up to `length`. A
/// step that keeps a note keeps it (its velocity and length); new ones get `velocity`.
/// Notes hidden past the end stay as they are, and so do the other rows.
#[must_use]
pub fn fill_steps(
    base: &[Note],
    pitch: u8,
    step: u64,
    length: u64,
    fill: Fill,
    velocity: u8,
    mut alloc: impl FnMut() -> u64,
) -> Vec<Note> {
    let step = step.max(1);
    let (every, start) = match fill {
        Fill::Keep { shift } => {
            return shift_row(base, pitch, step, length, i64::try_from(shift).unwrap_or(0));
        }
        Fill::Every { every, start } => {
            let every = every.max(1);
            (every, start.clamp(1, every))
        }
    };
    let ticks: Vec<u64> = (0..)
        .map(|k| (start - 1 + k * every) * step)
        .take_while(|&tick| tick < length)
        .collect();
    let mut out: Vec<Note> = base
        .iter()
        .filter(|note| {
            note.pitch != pitch
                || note.start_tick >= length
                || ticks.binary_search(&note.start_tick).is_ok()
        })
        .cloned()
        .collect();
    for &tick in &ticks {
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
    }
    sorted(out)
}

/// The steps a row plays, counted from 1: those its notes start in, up to `length`.
#[must_use]
pub fn row_steps(notes: &[Note], pitch: u8, step: u64, length: u64) -> Vec<u64> {
    let step = step.max(1);
    let mut steps: Vec<u64> = notes
        .iter()
        .filter(|note| note.pitch == pitch && note.start_tick < length)
        .map(|note| note.start_tick / step + 1)
        .collect();
    steps.sort_unstable();
    steps.dedup();
    steps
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

    fn every(base: &[Note], every: u64, start: u64, step: u64, length: u64) -> Vec<Note> {
        fill_steps(
            base,
            36,
            step,
            length,
            Fill::Every { every, start },
            100,
            ids(),
        )
    }

    #[test]
    fn kick_hats_and_snare_are_one_setting_each() {
        let bar = 16 * S;
        // A kick every 4 from the first, hats every 4 from the third, a snare on 2 and 4.
        assert_eq!(
            row_steps(&every(&[], 4, 1, S, bar), 36, S, bar),
            [1, 5, 9, 13]
        );
        assert_eq!(
            row_steps(&every(&[], 4, 3, S, bar), 36, S, bar),
            [3, 7, 11, 15]
        );
        assert_eq!(row_steps(&every(&[], 8, 5, S, bar), 36, S, bar), [5, 13]);
        // A start past Every is the last step of each group.
        assert_eq!(
            row_steps(&every(&[], 2, 9, S, 8 * S), 36, S, 8 * S),
            [2, 4, 6, 8]
        );
    }

    #[test]
    fn steps_set_keep_their_notes_and_the_other_rows_stay() {
        let other = Note::new(NoteId::new(1), 38, 90, S, S);
        let kept = Note::new(NoteId::new(2), 36, 50, 4 * S, 2 * S);
        let stray = Note::new(NoteId::new(3), 36, 50, 3 * S, S);
        let hidden = Note::new(NoteId::new(4), 36, 50, 20 * S, S);
        let notes = [other.clone(), kept.clone(), stray, hidden.clone()];
        let filled = every(&notes, 4, 1, S, 16 * S);
        assert_eq!(starts(&filled, 36), [0, 4 * S, 8 * S, 12 * S, 20 * S]);
        // Its velocity and length where it is still set.
        assert!(filled.contains(&kept) && filled.contains(&other) && filled.contains(&hidden));
        let new = filled.iter().find(|note| note.start_tick == 0).unwrap();
        assert_eq!((new.velocity, new.duration_ticks), (100, S));
    }

    #[test]
    fn every_that_does_not_divide_the_row_stops_at_its_end() {
        let filled = every(&[], 3, 1, S, 16 * S);
        assert_eq!(row_steps(&filled, 36, S, 16 * S), [1, 4, 7, 10, 13, 16]);
        let filled = every(&[], 5, 4, S, 16 * S);
        assert_eq!(row_steps(&filled, 36, S, 16 * S), [4, 9, 14]);
    }

    #[test]
    fn triplet_steps_and_two_bars() {
        // 1/8 triplets: 12 steps of 160 ticks in a bar.
        let t = crate::TICKS_PER_QUARTER / 3;
        let filled = every(&[], 3, 1, t, 12 * t);
        assert_eq!(starts(&filled, 36), [0, 3 * t, 6 * t, 9 * t]);
        let filled = every(&[], 8, 5, S, 32 * S);
        assert_eq!(row_steps(&filled, 36, S, 32 * S), [5, 13, 21, 29]);
    }

    #[test]
    fn notes_off_the_grid_go_with_every_and_move_with_keep() {
        let off = Note::new(NoteId::new(1), 36, 70, S + 10, S);
        assert_eq!(
            starts(&every(std::slice::from_ref(&off), 4, 2, S, 16 * S), 36),
            [S, 5 * S, 9 * S, 13 * S]
        );
        let moved = fill_steps(&[off], 36, S, 16 * S, Fill::Keep { shift: 2 }, 100, ids());
        assert_eq!(starts(&moved, 36), [3 * S + 10]);
    }

    #[test]
    fn keep_shifts_round_and_zero_changes_nothing() {
        let notes = [
            Note::new(NoteId::new(1), 36, 60, 0, S),
            Note::new(NoteId::new(2), 36, 100, 14 * S, S),
        ];
        let keep = |shift| fill_steps(&notes, 36, S, 16 * S, Fill::Keep { shift }, 100, ids());
        assert_eq!(keep(0), notes);
        assert_eq!(starts(&keep(3), 36), [S, 3 * S]);
        // Velocities travel with their notes.
        let shifted = keep(3);
        assert_eq!(
            shifted
                .iter()
                .find(|n| n.start_tick == 3 * S)
                .unwrap()
                .velocity,
            60
        );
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
