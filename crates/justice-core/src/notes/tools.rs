//! The piano roll's deeper note tools, as plain functions like the rest of [`super`]:
//! quantize with strength and swing, humanize, snap to scale, chords, strum, arpeggio,
//! velocity ramps and fine nudges.
//!
//! Each works on the selected notes, or on every note when none is selected, and returns
//! the new list in schedule order. Nothing here is random per run: humanize is seeded, so
//! the same seed gives the same notes in live playback, export and after undo and redo.

use super::{MAX_PITCH, shift, sorted};
use crate::{Note, NoteId, scale::Scale};
use std::collections::BTreeSet;

/// Whether `note` is worked on: it is selected, or nothing is.
fn chosen(selected: &BTreeSet<NoteId>, note: &Note) -> bool {
    selected.is_empty() || selected.contains(&note.id)
}

/// `value` moved `percent` of the way to `target` (0 = stays, 100 = lands on it).
fn toward(value: u64, target: u64, percent: u8) -> u64 {
    let percent = i128::from(percent.min(100));
    let moved = i128::from(value) + (i128::from(target) - i128::from(value)) * percent / 100;
    u64::try_from(moved.max(0)).unwrap_or(0)
}

/// The grid point nearest `tick`: steps of `step`, every second one late by `swing` percent
/// of half a step (50 puts it on the triplet feel's "and", 100 on the next step's half).
fn grid_point(tick: u64, step: u64, swing: u8) -> u64 {
    let step = step.max(1);
    let late = step / 2 * u64::from(swing.min(100)) / 100;
    let at = |n: u64| n * step + if n % 2 == 1 { late } else { 0 };
    let n = tick / step;
    [n.saturating_sub(1), n, n + 1]
        .into_iter()
        .map(at)
        .min_by_key(|point| point.abs_diff(tick))
        .unwrap_or(0)
}

/// How a quantize moves notes: starts and ends each part of the way to the grid, with
/// swing. The Quantize panel's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantize {
    /// The grid, in ticks.
    pub step: u64,
    /// How far starts move to the grid, in percent.
    pub start: u8,
    /// How far ends move to the grid, in percent (0 keeps each note's length).
    pub end: u8,
    /// How late every second grid point is, in percent of half a step.
    pub swing: u8,
}

impl Quantize {
    /// Starts fully to a straight grid, lengths kept: what Ctrl+U does.
    #[must_use]
    pub const fn starts(step: u64) -> Self {
        Self {
            step,
            start: 100,
            end: 0,
            swing: 0,
        }
    }
}

/// Moves note starts, and ends, toward the grid as `how` says. A note keeps its length when
/// `how.end` is 0; else its end moves toward the grid point nearest it, and it stays at
/// least one tick long.
#[must_use]
pub fn quantize(notes: &[Note], selected: &BTreeSet<NoteId>, how: Quantize) -> Vec<Note> {
    sorted(
        notes
            .iter()
            .map(|note| {
                let mut note = note.clone();
                if chosen(selected, &note) {
                    let end = note.start_tick + note.duration_ticks;
                    let start = toward(
                        note.start_tick,
                        grid_point(note.start_tick, how.step, how.swing),
                        how.start,
                    );
                    let end = if how.end == 0 {
                        start + note.duration_ticks
                    } else {
                        toward(end, grid_point(end, how.step, how.swing), how.end)
                    };
                    note.start_tick = start;
                    note.duration_ticks = end.saturating_sub(start).max(1);
                }
                note
            })
            .collect(),
    )
}

/// A repeatable number from a seed and a note's id (splitmix64).
fn hash(seed: u64, id: NoteId, salt: u64) -> u64 {
    let mut z = seed ^ id.get().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A repeatable offset in `-range..=range`.
fn spread(seed: u64, id: NoteId, salt: u64, range: u64) -> i64 {
    if range == 0 {
        return 0;
    }
    let width = range.saturating_mul(2).saturating_add(1);
    i64::try_from(hash(seed, id, salt) % width).unwrap_or(0) - i64::try_from(range).unwrap_or(0)
}

/// Loosens the notes: each start moves by up to `timing` ticks either way and each velocity
/// by up to `velocity`, the same every time for the same `seed`. Starts stay inside the clip;
/// velocities stay in 1..=127.
#[must_use]
pub fn humanize(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    timing: u64,
    velocity: u8,
    seed: u64,
    clip_length: u64,
) -> Vec<Note> {
    sorted(
        notes
            .iter()
            .map(|note| {
                let mut note = note.clone();
                if chosen(selected, &note) {
                    let last = clip_length.saturating_sub(note.duration_ticks.max(1));
                    note.start_tick = note
                        .start_tick
                        .saturating_add_signed(spread(seed, note.id, 1, timing))
                        .min(last);
                    let change = spread(seed, note.id, 2, u64::from(velocity));
                    note.velocity = (i64::from(note.velocity) + change).clamp(1, 127) as u8;
                }
                note
            })
            .collect(),
    )
}

/// The pitch of `scale` nearest `pitch`; of two as near, the lower one.
#[must_use]
pub fn nearest_in_scale(scale: Scale, pitch: u8) -> u8 {
    (0..=6u8)
        .flat_map(|d| [pitch.checked_sub(d), pitch.checked_add(d)])
        .flatten()
        .find(|p| *p <= MAX_PITCH && scale.contains(*p))
        .unwrap_or(pitch)
}

/// Moves every note off the scale to the nearest pitch on it.
#[must_use]
pub fn snap_to_scale(notes: &[Note], selected: &BTreeSet<NoteId>, scale: Scale) -> Vec<Note> {
    sorted(
        notes
            .iter()
            .map(|note| {
                let mut note = note.clone();
                if chosen(selected, &note) {
                    note.pitch = nearest_in_scale(scale, note.pitch);
                }
                note
            })
            .collect(),
    )
}

/// Semitones over `pitch` of the chord the scale builds on it: `voices` notes stacked in
/// thirds of the scale (3 gives a triad, 4 a seventh chord), starting with 0. A pitch off the
/// scale is taken as its nearest pitch on it.
#[must_use]
pub fn scale_chord(scale: Scale, pitch: u8, voices: usize) -> Vec<u8> {
    let base = nearest_in_scale(scale, pitch);
    let in_scale: Vec<u8> = (base..=MAX_PITCH).filter(|p| scale.contains(*p)).collect();
    let mut out: Vec<u8> = in_scale
        .iter()
        .step_by(2)
        .take(voices)
        .map(|p| p - base)
        .collect();
    if out.is_empty() {
        out.push(0);
    }
    out
}

/// A major triad, a minor triad and the rest, as semitones over the root.
pub mod shapes {
    pub const MAJOR: &[u8] = &[0, 4, 7];
    pub const MINOR: &[u8] = &[0, 3, 7];
    pub const SEVENTH: &[u8] = &[0, 4, 7, 10];
    pub const MAJOR_SEVENTH: &[u8] = &[0, 4, 7, 11];
    pub const MINOR_SEVENTH: &[u8] = &[0, 3, 7, 10];
    pub const SUS4: &[u8] = &[0, 5, 7];
    pub const OCTAVE: &[u8] = &[0, 12];
}

/// Turns each chosen note into a chord: a copy at every interval over it but 0, with new ids
/// from `alloc`, the same start, length and velocity. Pitches past 127 are left out, and so
/// is a copy that would land on a note already there. Returns the notes and the new ids.
#[must_use]
pub fn chord(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    intervals: impl Fn(&Note) -> Vec<u8>,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Note>, BTreeSet<NoteId>) {
    let mut all = notes.to_vec();
    let mut added = BTreeSet::new();
    for note in notes.iter().filter(|note| chosen(selected, note)) {
        for up in intervals(note).into_iter().filter(|up| *up > 0) {
            let Some(pitch) = note.pitch.checked_add(up).filter(|p| *p <= MAX_PITCH) else {
                continue;
            };
            let taken = all
                .iter()
                .any(|other| other.pitch == pitch && other.start_tick == note.start_tick);
            if taken {
                continue;
            }
            let id = NoteId::new(alloc());
            added.insert(id);
            all.push(Note {
                id,
                pitch,
                ..note.clone()
            });
        }
    }
    (sorted(all), added)
}

/// The chosen notes in groups that start together (chords), each low to high.
fn chords_of(notes: &[Note], selected: &BTreeSet<NoteId>) -> Vec<Vec<Note>> {
    let mut groups: Vec<Vec<Note>> = Vec::new();
    let mut chosen_notes: Vec<Note> = notes
        .iter()
        .filter(|note| chosen(selected, note))
        .cloned()
        .collect();
    chosen_notes.sort_by_key(|note| (note.start_tick, note.pitch, note.id));
    for note in chosen_notes {
        match groups.last_mut() {
            Some(group) if group[0].start_tick == note.start_tick => group.push(note),
            _ => groups.push(vec![note]),
        }
    }
    groups
}

/// How a strum spreads a chord. The Strum panel's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strum {
    /// Ticks between one note of a chord and the next; negative strums down (high first).
    pub spread: i64,
    /// How the velocity changes from the first note of a chord to its last, in percent of
    /// the first's (−50 halves it by the last note, 20 makes the last a fifth louder).
    pub velocity: i32,
    /// Keep each note's end where it was (the later notes get shorter) instead of its length.
    pub preserve_end: bool,
}

/// Strums each chord: its notes start one after another, `how.spread` ticks apart, low to
/// high (or high to low when the spread is negative), their velocities sloping by
/// `how.velocity`. A note alone is left as it is. Notes stay inside the clip and at least one
/// tick long.
#[must_use]
pub fn strum(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    how: Strum,
    clip_length: u64,
) -> Vec<Note> {
    let mut changed: std::collections::HashMap<NoteId, Note> = std::collections::HashMap::new();
    for mut group in chords_of(notes, selected) {
        if group.len() < 2 {
            continue;
        }
        if how.spread < 0 {
            group.reverse();
        }
        let last = (group.len() - 1) as i64;
        for (k, note) in group.into_iter().enumerate() {
            let k = k as i64;
            let end = note.start_tick + note.duration_ticks;
            let offset = u64::try_from(k * how.spread.abs()).unwrap_or(0);
            let start = (note.start_tick + offset).min(clip_length.saturating_sub(1));
            let duration = if how.preserve_end {
                end.saturating_sub(start).max(1)
            } else {
                note.duration_ticks
                    .min(clip_length.saturating_sub(start))
                    .max(1)
            };
            let scale = 100 + i64::from(how.velocity) * k / last.max(1);
            let velocity = (i64::from(note.velocity) * scale / 100).clamp(1, 127) as u8;
            changed.insert(
                note.id,
                Note {
                    start_tick: start,
                    duration_ticks: duration,
                    velocity,
                    ..note
                },
            );
        }
    }
    sorted(
        notes
            .iter()
            .map(|note| changed.remove(&note.id).unwrap_or_else(|| note.clone()))
            .collect(),
    )
}

/// The order an arpeggio plays a chord's notes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arpeggio {
    Up,
    Down,
    /// Up then down, the top and bottom not repeated.
    UpDown,
}

/// Plays each chord as an arpeggio: over the chord's length, one of its notes every `step`
/// ticks, in `order`, each `gate` percent of a step long (at least a tick). A chord's notes
/// keep their ids for their first turn; the later turns get new ids from `alloc`. A note
/// alone is left as it is. Returns the notes and the new ids.
#[must_use]
pub fn arpeggiate(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    step: u64,
    order: Arpeggio,
    gate: u8,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Note>, BTreeSet<NoteId>) {
    let step = step.max(1);
    let length = (step * u64::from(gate.min(100)) / 100).max(1);
    let mut gone = BTreeSet::new();
    let mut out: Vec<Note> = Vec::new();
    let mut added = BTreeSet::new();
    for group in chords_of(notes, selected) {
        if group.len() < 2 {
            continue;
        }
        let start = group[0].start_tick;
        let end = group
            .iter()
            .map(|note| note.start_tick + note.duration_ticks)
            .max()
            .unwrap_or(start + step);
        let mut turn: Vec<&Note> = group.iter().collect();
        match order {
            Arpeggio::Up => {}
            Arpeggio::Down => turn.reverse(),
            Arpeggio::UpDown => {
                let back: Vec<&Note> = group.iter().rev().skip(1).take(group.len() - 2).collect();
                turn.extend(back);
            }
        }
        let mut used = BTreeSet::new();
        let mut at = start;
        let mut k = 0;
        while at < end {
            let source = turn[k % turn.len()];
            let id = if used.insert(source.id) {
                source.id
            } else {
                let id = NoteId::new(alloc());
                added.insert(id);
                id
            };
            out.push(Note {
                id,
                start_tick: at,
                duration_ticks: length.min(end - at),
                ..source.clone()
            });
            at += step;
            k += 1;
        }
        // The chord's notes are replaced by the turns (one that never got a turn goes).
        gone.extend(group.iter().map(|note| note.id));
    }
    out.extend(
        notes
            .iter()
            .filter(|note| !gone.contains(&note.id))
            .cloned(),
    );
    (sorted(out), added)
}

/// Sets velocities along a straight line over time: `from` at the first chosen note's start,
/// `to` at the last's, the notes between in proportion. Kept in 1..=127.
#[must_use]
pub fn velocity_ramp(notes: &[Note], selected: &BTreeSet<NoteId>, from: u8, to: u8) -> Vec<Note> {
    let starts = || {
        notes
            .iter()
            .filter(|note| chosen(selected, note))
            .map(|note| note.start_tick)
    };
    let (Some(first), Some(last)) = (starts().min(), starts().max()) else {
        return notes.to_vec();
    };
    let span = i64::try_from(last - first).unwrap_or(i64::MAX).max(1);
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if chosen(selected, &note) {
                let along = i64::try_from(note.start_tick - first).unwrap_or(0);
                let v = i64::from(from) + (i64::from(to) - i64::from(from)) * along / span;
                note.velocity = v.clamp(1, 127) as u8;
            }
            note
        })
        .collect()
}

/// The ticks of a fine nudge: a 1/128 note, finer than any grid the roll offers.
pub const FINE_NUDGE: u64 = crate::time::TICKS_PER_QUARTER / 32;

/// Moves the selected notes by `steps` fine nudges, as a block, like [`shift`] does.
#[must_use]
pub fn nudge_fine(
    notes: &[Note],
    selected: &BTreeSet<NoteId>,
    steps: i64,
    clip_length: u64,
) -> Vec<Note> {
    shift(
        notes,
        selected,
        steps.saturating_mul(FINE_NUDGE as i64),
        0,
        clip_length,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::Mode;

    const Q: u64 = 240;

    fn note(id: u64, pitch: u8, start: u64, length: u64) -> Note {
        Note::new(NoteId::new(id), pitch, 100, start, length)
    }

    fn none() -> BTreeSet<NoteId> {
        BTreeSet::new()
    }

    fn counter(from: u64) -> impl FnMut() -> u64 {
        let mut next = from;
        move || {
            next += 1;
            next
        }
    }

    #[test]
    fn quantize_strength_moves_part_of_the_way_and_keeps_lengths() {
        let notes = vec![note(1, 60, 150, 200)];
        let half = Quantize {
            start: 50,
            ..Quantize::starts(Q)
        };
        let out = quantize(&notes, &none(), half);
        assert_eq!((out[0].start_tick, out[0].duration_ticks), (195, 200));
        let full = quantize(&notes, &none(), Quantize::starts(Q));
        assert_eq!(full[0].start_tick, Q);
        let off = Quantize {
            start: 0,
            ..Quantize::starts(Q)
        };
        assert_eq!(quantize(&notes, &none(), off), notes);
    }

    #[test]
    fn quantize_ends_moves_the_end_and_never_empties_a_note() {
        let notes = vec![note(1, 60, 0, 250)];
        let ends = Quantize {
            end: 100,
            ..Quantize::starts(Q)
        };
        assert_eq!(quantize(&notes, &none(), ends)[0].duration_ticks, Q);
        let tiny = vec![note(1, 60, 10, 20)];
        assert_eq!(quantize(&tiny, &none(), ends)[0].duration_ticks, 1);
    }

    #[test]
    fn swing_makes_every_second_step_late() {
        let notes = vec![note(1, 60, Q, 10), note(2, 62, 2 * Q, 10)];
        let swung = Quantize {
            swing: 50,
            ..Quantize::starts(Q)
        };
        let out = quantize(&notes, &none(), swung);
        assert_eq!(out[0].start_tick, Q + Q / 4);
        assert_eq!(out[1].start_tick, 2 * Q);
    }

    #[test]
    fn humanize_is_repeatable_and_stays_in_range() {
        let notes: Vec<Note> = (0..32).map(|i| note(i + 1, 60, i * Q, Q)).collect();
        let a = humanize(&notes, &none(), 20, 10, 7, 32 * Q);
        assert_eq!(a, humanize(&notes, &none(), 20, 10, 7, 32 * Q));
        assert_ne!(a, humanize(&notes, &none(), 20, 10, 8, 32 * Q));
        for (before, after) in notes.iter().zip(&a) {
            assert_eq!(before.id, after.id);
            assert!(after.start_tick.abs_diff(before.start_tick) <= 20);
            assert!((90..=110).contains(&after.velocity));
        }
        assert_eq!(humanize(&notes, &none(), 0, 0, 7, 32 * Q), notes);
    }

    #[test]
    fn snapping_to_the_scale_takes_the_nearest_lower_first() {
        let c_major = Scale {
            root: 0,
            mode: Mode::Major,
        };
        assert_eq!(nearest_in_scale(c_major, 61), 60);
        assert_eq!(nearest_in_scale(c_major, 64), 64);
        let notes = vec![note(1, 61, 0, Q), note(2, 66, Q, Q)];
        let out = snap_to_scale(&notes, &none(), c_major);
        assert_eq!((out[0].pitch, out[1].pitch), (60, 65));
    }

    #[test]
    fn scale_chords_stack_thirds_of_the_scale() {
        let c_major = Scale {
            root: 0,
            mode: Mode::Major,
        };
        assert_eq!(scale_chord(c_major, 60, 3), vec![0, 4, 7]);
        assert_eq!(scale_chord(c_major, 62, 3), vec![0, 3, 7]);
        assert_eq!(scale_chord(c_major, 67, 4), vec![0, 4, 7, 10]);
    }

    #[test]
    fn a_chord_adds_new_notes_and_skips_taken_and_out_of_range_pitches() {
        let notes = vec![note(1, 60, 0, Q), note(2, 64, 0, Q), note(3, 125, Q, Q)];
        let (out, added) = chord(
            &notes,
            &[NoteId::new(1), NoteId::new(3)].into(),
            |_| shapes::MAJOR.to_vec(),
            counter(10),
        );
        // 60 gets 67 (64 is there already); 125 gets nothing.
        assert_eq!(added.len(), 1);
        assert_eq!(out.len(), 4);
        assert!(out.iter().any(|n| n.pitch == 67 && n.start_tick == 0));
    }

    #[test]
    fn a_strum_spreads_chords_up_or_down_and_slopes_velocity() {
        let notes = vec![
            note(1, 60, 0, 480),
            note(2, 64, 0, 480),
            note(3, 67, 0, 480),
        ];
        let up = Strum {
            spread: 30,
            velocity: -50,
            preserve_end: true,
        };
        let out = strum(&notes, &none(), up, 3_840);
        let by_pitch = |p: u8| out.iter().find(|n| n.pitch == p).unwrap().clone();
        assert_eq!(by_pitch(60).start_tick, 0);
        assert_eq!(by_pitch(67).start_tick, 60);
        assert_eq!(by_pitch(67).start_tick + by_pitch(67).duration_ticks, 480);
        assert_eq!(by_pitch(60).velocity, 100);
        assert_eq!(by_pitch(67).velocity, 50);
        let down = Strum {
            spread: -30,
            velocity: 0,
            preserve_end: false,
        };
        let out = strum(&notes, &none(), down, 3_840);
        let high = out.iter().find(|n| n.pitch == 67).unwrap();
        assert_eq!((high.start_tick, high.duration_ticks), (0, 480));
        assert_eq!(out.iter().find(|n| n.pitch == 60).unwrap().start_tick, 60);
        let alone = vec![note(1, 60, 0, 480)];
        assert_eq!(strum(&alone, &none(), up, 3_840), alone);
    }

    #[test]
    fn an_arpeggio_cycles_the_chord_over_its_length() {
        let notes = vec![
            note(1, 60, 0, 4 * Q),
            note(2, 64, 0, 4 * Q),
            note(3, 67, 0, 4 * Q),
        ];
        let (out, added) = arpeggiate(&notes, &none(), Q, Arpeggio::UpDown, 100, counter(10));
        let pitches: Vec<u8> = out.iter().map(|n| n.pitch).collect();
        assert_eq!(pitches, vec![60, 64, 67, 64]);
        assert_eq!(added.len(), 1);
        assert!(out.iter().all(|n| n.duration_ticks == Q));
        let (down, _) = arpeggiate(&notes, &none(), Q, Arpeggio::Down, 50, counter(10));
        assert_eq!(down[0].pitch, 67);
        assert_eq!(down[0].duration_ticks, Q / 2);
    }

    #[test]
    fn a_velocity_ramp_runs_from_the_first_note_to_the_last() {
        let notes: Vec<Note> = (0..5).map(|i| note(i + 1, 60, i * Q, Q)).collect();
        let out = velocity_ramp(&notes, &none(), 20, 100);
        let v: Vec<u8> = out.iter().map(|n| n.velocity).collect();
        assert_eq!(v, vec![20, 40, 60, 80, 100]);
    }

    #[test]
    fn a_fine_nudge_moves_by_a_128th() {
        let notes = vec![note(1, 60, 240, Q)];
        let out = nudge_fine(&notes, &[NoteId::new(1)].into(), 1, 3_840);
        assert_eq!(out[0].start_tick, 240 + FINE_NUDGE);
        let back = nudge_fine(&notes, &[NoteId::new(1)].into(), -100, 3_840);
        assert_eq!(back[0].start_tick, 0);
    }
}
