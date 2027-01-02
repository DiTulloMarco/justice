//! Note editing as plain functions over a clip's notes: the piano roll's operations.
//!
//! Each takes the notes as they were when a gesture started and returns the new list, so a
//! drag recomputes from its starting point on every pointer move and never accumulates
//! rounding. Notes stay inside the clip (`0..length`) and the MIDI range, and the list stays
//! sorted by start, then pitch, which is the order the engine schedules them in.

use crate::{Note, NoteId};
use std::collections::BTreeSet;

pub mod steps;
pub mod tools;

/// Highest MIDI pitch.
pub const MAX_PITCH: u8 = 127;
/// Velocity of a newly drawn note.
pub const DEFAULT_VELOCITY: u8 = 100;

/// The note under a point, if any: the one drawn last (on top) wins.
#[must_use]
pub fn note_at(notes: &[Note], tick: u64, pitch: u8) -> Option<&Note> {
    notes.iter().rev().find(|note| {
        note.pitch == pitch
            && (note.start_tick..note.start_tick + note.duration_ticks).contains(&tick)
    })
}

/// Sorts notes into schedule order.
fn sorted(mut notes: Vec<Note>) -> Vec<Note> {
    notes.sort_by_key(|note| (note.start_tick, note.pitch, note.id));
    notes
}

/// Adds a note, kept inside the clip.
#[must_use]
pub fn add(notes: &[Note], note: Note, clip_length: u64) -> Vec<Note> {
    let mut note = note;
    note.start_tick = note.start_tick.min(clip_length.saturating_sub(1));
    note.duration_ticks = note
        .duration_ticks
        .clamp(1, clip_length.saturating_sub(note.start_tick).max(1));
    let mut out = notes.to_vec();
    out.push(note);
    sorted(out)
}

/// Moves the selected notes by `ticks` and `semitones`. The selection moves as a block: the
/// offsets are limited so that no selected note leaves the clip or the MIDI range, which keeps
/// the shape of a chord or phrase intact at the edges.
#[must_use]
pub fn shift(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    ticks: i64,
    semitones: i32,
    clip_length: u64,
) -> Vec<Note> {
    let moving = || notes.iter().filter(|note| selected.contains(&note.id));
    let Some(earliest) = moving().map(|note| note.start_tick).min() else {
        return notes.to_vec();
    };
    let latest_end = moving()
        .map(|note| note.start_tick + note.duration_ticks)
        .max()
        .unwrap_or(0);
    let lowest = moving().map(|note| note.pitch).min().unwrap_or(0);
    let highest = moving().map(|note| note.pitch).max().unwrap_or(0);
    let room_after = clip_length.saturating_sub(latest_end);
    let ticks = ticks.clamp(
        -i64::try_from(earliest).unwrap_or(i64::MAX),
        i64::try_from(room_after).unwrap_or(i64::MAX),
    );
    let semitones = semitones.clamp(-i32::from(lowest), i32::from(MAX_PITCH - highest));
    sorted(
        notes
            .iter()
            .map(|note| {
                let mut note = note.clone();
                if selected.contains(&note.id) {
                    note.start_tick = note.start_tick.saturating_add_signed(ticks);
                    note.pitch = (i32::from(note.pitch) + semitones) as u8;
                }
                note
            })
            .collect(),
    )
}

/// Lengthens or shortens the selected notes by `ticks`, each at least `min_length` long and
/// none past the clip's end.
#[must_use]
pub fn resize(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    ticks: i64,
    min_length: u64,
    clip_length: u64,
) -> Vec<Note> {
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if selected.contains(&note.id) {
                let room = clip_length.saturating_sub(note.start_tick).max(1);
                note.duration_ticks = note
                    .duration_ticks
                    .saturating_add_signed(ticks)
                    .clamp(min_length.clamp(1, room), room);
            }
            note
        })
        .collect()
}

/// Removes the selected notes.
#[must_use]
pub fn remove(notes: &[Note], selected: &BTreeSet<NoteId>) -> Vec<Note> {
    notes
        .iter()
        .filter(|note| !selected.contains(&note.id))
        .cloned()
        .collect()
}

/// Sets the velocity of the selected notes, kept in `1..=127`.
#[must_use]
pub fn set_velocity(notes: &[Note], selected: &BTreeSet<NoteId>, velocity: u8) -> Vec<Note> {
    let velocity = velocity.clamp(1, 127);
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if selected.contains(&note.id) {
                note.velocity = velocity;
            }
            note
        })
        .collect()
}

/// Duplicates the selected notes after themselves (Ctrl+D): the block, from its first note's
/// start to its last note's end (rounded up to whole `step`s, so the copy stays on the grid),
/// is copied right after itself, with new ids. Returns the notes and the copies' ids.
#[must_use]
pub fn duplicate_after(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    step: u64,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Note>, BTreeSet<NoteId>) {
    let step = step.max(1);
    let chosen = || notes.iter().filter(|note| selected.contains(&note.id));
    let (Some(first), Some(last)) = (
        chosen().map(|note| note.start_tick).min(),
        chosen()
            .map(|note| note.start_tick + note.duration_ticks)
            .max(),
    ) else {
        return (notes.to_vec(), BTreeSet::new());
    };
    let offset = (last - first).div_ceil(step) * step;
    let mut copies = BTreeSet::new();
    let mut all = notes.to_vec();
    for note in chosen() {
        let id = NoteId::new(alloc());
        copies.insert(id);
        all.push(Note {
            id,
            start_tick: note.start_tick + offset,
            ..note.clone()
        });
    }
    (sorted(all), copies)
}

/// Moves note starts to the nearest step (Ctrl+U): the selected notes, or all when none is.
#[must_use]
pub fn quantize(notes: &[Note], selected: &BTreeSet<NoteId>, step: u64) -> Vec<Note> {
    let step = step.max(1);
    sorted(
        notes
            .iter()
            .map(|note| {
                let mut note = note.clone();
                if selected.is_empty() || selected.contains(&note.id) {
                    note.start_tick = (note.start_tick + step / 2) / step * step;
                }
                note
            })
            .collect(),
    )
}

/// Rounds note lengths to whole steps, at least one: the selection, or every note.
pub fn quantize_lengths(notes: &[Note], selected: &BTreeSet<NoteId>, step: u64) -> Vec<Note> {
    let step = step.max(1);
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if selected.is_empty() || selected.contains(&note.id) {
                note.duration_ticks = ((note.duration_ticks + step / 2) / step).max(1) * step;
            }
            note
        })
        .collect()
}

/// Legato: each note (of the selection, or every note) lasts until the next of them starts;
/// notes starting together (a chord) all reach the next start. The last ones keep their
/// length.
pub fn legato(notes: &[Note], selected: &BTreeSet<NoteId>) -> Vec<Note> {
    let chosen = |note: &Note| selected.is_empty() || selected.contains(&note.id);
    let mut starts: Vec<u64> = notes
        .iter()
        .filter(|note| chosen(note))
        .map(|note| note.start_tick)
        .collect();
    starts.sort_unstable();
    starts.dedup();
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if chosen(&note) {
                let next = starts.partition_point(|start| *start <= note.start_tick);
                if let Some(next) = starts.get(next) {
                    note.duration_ticks = next - note.start_tick;
                }
            }
            note
        })
        .collect()
}

/// Changes velocities by `delta`, kept within 1..=127: the selection, or every note.
pub fn nudge_velocity(notes: &[Note], selected: &BTreeSet<NoteId>, delta: i32) -> Vec<Note> {
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if selected.is_empty() || selected.contains(&note.id) {
                note.velocity = (i32::from(note.velocity) + delta).clamp(1, 127) as u8;
            }
            note
        })
        .collect()
}

/// Cuts the notes in `chosen` that `at` falls inside (not on their edges) in two there: the
/// first part keeps its id, the second gets one from `alloc`.
#[must_use]
pub fn split(
    notes: &[Note],
    chosen: &BTreeSet<NoteId>,
    at: u64,
    mut alloc: impl FnMut() -> u64,
) -> Vec<Note> {
    let mut all = Vec::with_capacity(notes.len() + 1);
    for note in notes {
        let end = note.start_tick + note.duration_ticks;
        if !chosen.contains(&note.id) || at <= note.start_tick || at >= end {
            all.push(note.clone());
            continue;
        }
        all.push(Note {
            duration_ticks: at - note.start_tick,
            ..note.clone()
        });
        all.push(Note {
            id: NoteId::new(alloc()),
            start_tick: at,
            duration_ticks: end - at,
            ..note.clone()
        });
    }
    sorted(all)
}

/// A roll: each selected note split into `pieces` equal repeats, back to back over its
/// length, with its pitch and velocity (a note shorter than `pieces` ticks gives one repeat
/// per tick). The first repeat keeps the note's id; the others get new ones from `alloc`.
/// Returns the notes and the ids of every repeat of the selected notes.
#[must_use]
pub fn roll(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    pieces: u32,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Note>, BTreeSet<NoteId>) {
    let mut all = Vec::with_capacity(notes.len());
    let mut repeats = BTreeSet::new();
    for note in notes {
        if !selected.contains(&note.id) {
            all.push(note.clone());
            continue;
        }
        let pieces = u64::from(pieces.max(1)).min(note.duration_ticks.max(1));
        let at = |n: u64| note.start_tick + note.duration_ticks * n / pieces;
        for n in 0..pieces {
            let id = if n == 0 {
                note.id
            } else {
                NoteId::new(alloc())
            };
            repeats.insert(id);
            all.push(Note {
                id,
                start_tick: at(n),
                duration_ticks: (at(n + 1) - at(n)).max(1),
                ..note.clone()
            });
        }
    }
    (sorted(all), repeats)
}

/// `notes` without exact copies: of notes with the same pitch, start and length one is
/// kept (the first `prefer` accepts, else the first). The rest of the order is kept.
#[must_use]
pub fn without_copies(notes: Vec<Note>, prefer: impl Fn(NoteId) -> bool) -> Vec<Note> {
    let place = |note: &Note| (note.pitch, note.start_tick, note.duration_ticks);
    let mut keep: std::collections::HashMap<(u8, u64, u64), usize> =
        std::collections::HashMap::new();
    for (index, note) in notes.iter().enumerate() {
        keep.entry(place(note))
            .and_modify(|kept| {
                if !prefer(notes[*kept].id) && prefer(note.id) {
                    *kept = index;
                }
            })
            .or_insert(index);
    }
    if keep.len() == notes.len() {
        return notes;
    }
    notes
        .into_iter()
        .enumerate()
        .filter(|(index, note)| keep.get(&place(note)) == Some(index))
        .map(|(_, note)| note)
        .collect()
}

/// For each note (in order), how many notes are stacked where it is: notes of its pitch
/// whose spans overlap its own, itself included. 1 for a note alone.
#[must_use]
pub fn stacked(notes: &[Note]) -> Vec<usize> {
    let mut counts = vec![1; notes.len()];
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|&index| (notes[index].pitch, notes[index].start_tick));
    for (position, &a) in order.iter().enumerate() {
        let end = notes[a].start_tick + notes[a].duration_ticks.max(1);
        for &b in &order[position + 1..] {
            if notes[b].pitch != notes[a].pitch || notes[b].start_tick >= end {
                break;
            }
            counts[a] += 1;
            counts[b] += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicating_past_a_clip_end_keeps_the_notes_and_a_valid_project() {
        use crate::{Clip, ClipId, Instrument, MidiClip, Project, SampleRate, Tempo, Track};
        use crate::{TrackId, TrackKind};
        let mut project = Project::new(
            "Fit",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Lead", 0, 7_680);
        let notes: Vec<_> = (0..16)
            .map(|n| Note::new(NoteId::new(10 + n), 60, 90, n * 480, 480))
            .collect();
        clip.notes = std::sync::Arc::new(notes.clone());
        let mut track = Track::new(TrackId::new(1), "Lead", TrackKind::Instrument);
        track.instrument = Some(Instrument::default());
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(track.into());
        project.next_id = 100;
        let all: BTreeSet<_> = notes.iter().map(|note| note.id).collect();
        let mut next = 100;
        let (copied, _) = duplicate_after(&notes, &all, 240, || {
            next += 1;
            next
        });
        // The copies land past the clip's end: kept there, and the project still saves.
        assert_eq!(copied.len(), notes.len() * 2);
        if let Some(Clip::Midi(clip)) = std::sync::Arc::make_mut(&mut project.tracks[0])
            .clips
            .first_mut()
        {
            clip.notes = std::sync::Arc::new(copied);
        }
        project.next_id = next + 1;
        assert_eq!(project.validate(), Ok(()));
    }

    #[test]
    fn splitting_cuts_only_chosen_notes_and_only_inside_them() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 90, 0, 480),
            Note::new(NoteId::new(2), 64, 70, 0, 480),
        ];
        let first = BTreeSet::from([NoteId::new(1)]);
        let cut = split(&notes, &first, 120, || 9);
        assert_eq!(
            cut,
            [
                Note::new(NoteId::new(1), 60, 90, 0, 120),
                Note::new(NoteId::new(2), 64, 70, 0, 480),
                Note::new(NoteId::new(9), 60, 90, 120, 360),
            ]
        );
        // On an edge, or away from the note: nothing.
        for at in [0, 480, 900] {
            assert_eq!(split(&notes, &first, at, || 9), notes);
        }
    }

    #[test]
    fn exact_copies_go_and_the_preferred_one_stays() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 90, 0, 480),
            Note::new(NoteId::new(2), 64, 90, 0, 480),
            Note::new(NoteId::new(3), 60, 70, 0, 480),
            // Partly over note 1: both stay.
            Note::new(NoteId::new(4), 60, 90, 240, 480),
        ];
        let ids = |notes: Vec<Note>| notes.iter().map(|n| n.id.get()).collect::<Vec<_>>();
        assert_eq!(ids(without_copies(notes.clone(), |_| false)), [1, 2, 4]);
        assert_eq!(
            ids(without_copies(notes.clone(), |id| id.get() == 3)),
            [2, 3, 4]
        );
        let alone = notes[..2].to_vec();
        assert_eq!(without_copies(alone.clone(), |_| false), alone);
    }

    #[test]
    fn stacked_counts_overlapping_notes_of_one_pitch() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 90, 0, 480),
            Note::new(NoteId::new(2), 60, 90, 0, 480),
            Note::new(NoteId::new(3), 60, 90, 240, 480),
            // Touching, not overlapping.
            Note::new(NoteId::new(4), 60, 90, 720, 240),
            // Same place, other pitch.
            Note::new(NoteId::new(5), 64, 90, 0, 480),
        ];
        assert_eq!(stacked(&notes), [3, 3, 3, 1, 1]);
    }

    #[test]
    fn a_roll_splits_only_the_selected_notes_evenly() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 90, 0, 960),
            Note::new(NoteId::new(2), 64, 70, 960, 480),
        ];
        let mut next = 10;
        let (rolled, repeats) = roll(&notes, &BTreeSet::from([NoteId::new(1)]), 4, || {
            next += 1;
            next
        });
        let pieces: Vec<_> = rolled.iter().filter(|note| note.pitch == 60).collect();
        assert_eq!(pieces.len(), 4);
        assert!(
            pieces
                .iter()
                .all(|note| note.duration_ticks == 240 && note.velocity == 90)
        );
        assert_eq!(
            pieces
                .iter()
                .map(|note| note.start_tick)
                .collect::<Vec<_>>(),
            [0, 240, 480, 720]
        );
        assert_eq!(pieces[0].id, NoteId::new(1));
        assert_eq!(repeats.len(), 4);
        // The other note is untouched; one piece is the note itself.
        assert!(rolled.contains(&notes[1]));
        let (same, _) = roll(&notes, &BTreeSet::from([NoteId::new(1)]), 1, || 99);
        assert_eq!(same, notes);
    }

    #[test]
    fn legato_reaches_the_next_start_chords_together_and_the_last_keeps_its_length() {
        let notes = vec![
            note(1, 60, 0, 100),
            note(2, 64, 0, 200),
            note(3, 67, 960, 100),
            note(4, 72, 1_920, 300),
        ];
        let after = legato(&notes, &BTreeSet::new());
        let lengths: Vec<u64> = after.iter().map(|n| n.duration_ticks).collect();
        assert_eq!(lengths, [960, 960, 960, 300]);

        // Only the selection counts: note 3 is skipped over.
        let after = legato(&notes, &ids(&[1, 4]));
        assert_eq!(after[0].duration_ticks, 1_920);
        assert_eq!(after[1].duration_ticks, 200);
    }

    #[test]
    fn lengths_round_to_steps_and_never_vanish() {
        let notes = vec![
            note(1, 60, 0, 100),
            note(2, 62, 0, 700),
            note(3, 64, 0, 130),
        ];
        let after = quantize_lengths(&notes, &ids(&[1, 2]), 240);
        let lengths: Vec<u64> = after.iter().map(|n| n.duration_ticks).collect();
        assert_eq!(lengths, [240, 720, 130]);
    }

    #[test]
    fn velocity_nudges_stay_in_range() {
        let mut notes = vec![note(1, 60, 0, 100), note(2, 62, 0, 100)];
        notes[0].velocity = 120;
        notes[1].velocity = 5;
        let up = nudge_velocity(&notes, &BTreeSet::new(), 10);
        assert_eq!((up[0].velocity, up[1].velocity), (127, 15));
        let down = nudge_velocity(&notes, &ids(&[2]), -10);
        assert_eq!((down[0].velocity, down[1].velocity), (120, 1));
    }

    #[test]
    fn duplicating_copies_the_block_right_after_itself_with_new_ids() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 100, 960, 480),
            Note::new(NoteId::new(2), 64, 100, 2_880, 480),
        ];
        let mut next = 10;
        let mut alloc = || {
            next += 1;
            next
        };
        let both = [NoteId::new(1), NoteId::new(2)].into();
        let (after, copies) = duplicate_after(&notes, &both, 240, &mut alloc);
        assert_eq!(copies.len(), 2);
        let starts: Vec<u64> = after.iter().map(|note| note.start_tick).collect();
        // The block runs 960..3360: 2400 long, so the copy starts where it ends.
        assert_eq!(starts, [960, 2_880, 3_360, 5_280]);
        // One note, 480 long, on a 1/16 grid (120): the copy follows it directly.
        let (after, _) = duplicate_after(&notes, &[NoteId::new(1)].into(), 120, &mut alloc);
        let starts: Vec<u64> = after.iter().map(|note| note.start_tick).collect();
        assert_eq!(starts, [960, 1_440, 2_880]);
        // A length off the grid rounds up to the next step.
        let short = vec![Note::new(NoteId::new(3), 60, 100, 0, 100)];
        let (after, _) = duplicate_after(&short, &[NoteId::new(3)].into(), 120, &mut alloc);
        assert_eq!(after[1].start_tick, 120);
    }

    #[test]
    fn quantizing_rounds_starts_to_the_step_and_leaves_lengths() {
        let notes = vec![
            Note::new(NoteId::new(1), 60, 100, 230, 100),
            Note::new(NoteId::new(2), 62, 100, 250, 100),
        ];
        let all = quantize(&notes, &BTreeSet::new(), 240);
        assert_eq!(
            all.iter().map(|note| note.start_tick).collect::<Vec<_>>(),
            [240, 240]
        );
        let one = quantize(&notes, &[NoteId::new(1)].into(), 240);
        assert_eq!(one[0].start_tick, 240);
        assert_eq!(
            one[1].start_tick, 250,
            "only the selection when there is one"
        );
        assert!(one.iter().all(|note| note.duration_ticks == 100));
    }

    const BAR: u64 = 3_840;

    fn note(id: u64, pitch: u8, start: u64, length: u64) -> Note {
        Note::new(NoteId::new(id), pitch, 90, start, length)
    }

    fn ids(list: &[u64]) -> BTreeSet<NoteId> {
        list.iter().copied().map(NoteId::new).collect()
    }

    #[test]
    fn the_note_under_a_point_is_found_and_the_top_one_wins() {
        let notes = [note(1, 60, 0, 960), note(2, 60, 480, 960)];
        assert_eq!(note_at(&notes, 100, 60).map(|n| n.id), Some(NoteId::new(1)));
        assert_eq!(note_at(&notes, 600, 60).map(|n| n.id), Some(NoteId::new(2)));
        assert_eq!(note_at(&notes, 600, 61), None);
        assert_eq!(note_at(&notes, 1_440, 60), None, "the end is exclusive");
    }

    #[test]
    fn added_notes_stay_inside_the_clip_and_in_order() {
        let notes = [note(1, 60, 960, 480)];
        let out = add(&notes, note(2, 64, 0, 480), BAR);
        assert_eq!(out.iter().map(|n| n.id.get()).collect::<Vec<_>>(), [2, 1]);
        let out = add(&notes, note(3, 64, 3_600, 960), BAR);
        assert_eq!(out[1].duration_ticks, 240, "cut at the clip's end");
    }

    #[test]
    fn a_selection_moves_as_a_block_and_stops_at_the_edges() {
        let notes = [
            note(1, 60, 0, 480),
            note(2, 72, 960, 480),
            note(3, 50, 1_920, 480),
        ];
        let out = shift(&notes, &ids(&[1, 2]), 480, 2, BAR);
        assert_eq!((out[0].start_tick, out[0].pitch), (480, 62));
        assert_eq!((out[1].start_tick, out[1].pitch), (1_440, 74));
        // Earlier than the clip start: stops with the first note at 0, chord shape kept.
        let out = shift(&notes, &ids(&[1, 2]), -10_000, 0, BAR);
        assert_eq!(
            out.iter().map(|n| n.start_tick).collect::<Vec<_>>(),
            [0, 960, 1_920]
        );
        // Past the top of the MIDI range: stops with the highest note at 127.
        let out = shift(&notes, &ids(&[1, 2]), 0, 100, BAR);
        let pitches: Vec<_> = out.iter().map(|n| n.pitch).collect();
        assert_eq!(pitches, [115, 127, 50]);
        // Past the clip's end.
        let out = shift(&notes, &ids(&[3]), 10_000, 0, BAR);
        assert_eq!(out[2].start_tick + out[2].duration_ticks, BAR);
    }

    #[test]
    fn moving_keeps_schedule_order() {
        let notes = [note(1, 60, 0, 480), note(2, 62, 960, 480)];
        let out = shift(&notes, &ids(&[1]), 1_440, 0, BAR);
        assert_eq!(out.iter().map(|n| n.id.get()).collect::<Vec<_>>(), [2, 1]);
    }

    #[test]
    fn resizing_respects_the_minimum_and_the_clip_end() {
        let notes = [note(1, 60, 0, 480), note(2, 62, 3_360, 240)];
        let out = resize(&notes, &ids(&[1, 2]), -1_000, 120, BAR);
        assert_eq!(out[0].duration_ticks, 120);
        assert_eq!(out[1].duration_ticks, 120);
        let out = resize(&notes, &ids(&[1, 2]), 1_000, 120, BAR);
        assert_eq!(out[0].duration_ticks, 1_480);
        assert_eq!(out[1].duration_ticks, 480, "stops at the clip's end");
    }

    #[test]
    fn removing_and_velocity_touch_only_the_selection() {
        let notes = [note(1, 60, 0, 480), note(2, 62, 480, 480)];
        assert_eq!(remove(&notes, &ids(&[1])).len(), 1);
        let out = set_velocity(&notes, &ids(&[2]), 0);
        assert_eq!((out[0].velocity, out[1].velocity), (90, 1));
        let out = set_velocity(&notes, &ids(&[2]), 200);
        assert_eq!(out[1].velocity, 127);
    }
}
