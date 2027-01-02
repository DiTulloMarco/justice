//! How a note with a chance, a ratchet or an offset plays: the hits it sounds on one pass.
//!
//! Live playback and export both call [`hits`], and it is seeded, never random per run: the
//! same clip, note and pass always give the same hits, so a bounce sounds like playback.

use crate::Note;

/// One sounding hit of a note: where it starts in the clip, how long it lasts, how hard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub velocity: u8,
}

/// Whether a hit with `chance` percent sounds on `pass` (the how-manieth time its clip plays,
/// counting loops and repeats from 0), seeded by the clip (`seed`) and the note (`note_id`).
/// Pure and cheap, no allocation: safe on the audio thread. 100 always sounds.
#[must_use]
pub const fn sounds(seed: u64, note_id: u64, chance: u8, pass: u64) -> bool {
    if chance >= 100 {
        return true;
    }
    let mut z = seed
        ^ note_id.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ pass.wrapping_mul(0xD1B5_4A32_D192_ED03);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) % 100 < chance as u64
}

/// The hits `note` plays, the same on every pass: a ratchet of n gives n even hits in its
/// length (each at least a tick), the offset moves them all, never before the clip's start.
/// Its chance is left to [`sounds`], per pass. A muted note has none. A plain note gives one
/// hit exactly where it sits.
pub fn hits_of(note: &Note) -> impl Iterator<Item = Hit> + use<> {
    let start = note
        .start_tick
        .saturating_add_signed(i64::from(note.offset));
    let count = if note.muted {
        0
    } else {
        u64::from(note.ratchet.max(1)).min(note.duration_ticks.max(1))
    };
    let each = (note.duration_ticks / count.max(1)).max(1);
    let velocity = note.velocity;
    (0..count).map(move |n| Hit {
        start_tick: start + n * each,
        duration_ticks: each,
        velocity,
    })
}

/// The hits `note` sounds on `pass`, with `seed` the clip's: [`hits_of`] when [`sounds`] says
/// so, else none. For tests and offline use; playback expands [`hits_of`] once and asks
/// [`sounds`] per pass.
#[must_use]
pub fn hits(note: &Note, seed: u64, pass: u64) -> Vec<Hit> {
    if sounds(seed, note.id.get(), note.chance, pass) {
        hits_of(note).collect()
    } else {
        Vec::new()
    }
}

/// Whether a note plays exactly as its fields say, one hit where it sits: no chance, ratchet
/// or offset. Playback can skip [`hits`] for these.
#[must_use]
pub const fn is_plain(note: &Note) -> bool {
    note.chance >= 100 && note.ratchet <= 1 && note.offset == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoteId;

    fn note() -> Note {
        Note::new(NoteId::new(7), 36, 100, 480, 240)
    }

    #[test]
    fn a_plain_note_is_one_hit_where_it_sits() {
        let n = note();
        assert!(is_plain(&n));
        assert_eq!(
            hits(&n, 1, 0),
            vec![Hit {
                start_tick: 480,
                duration_ticks: 240,
                velocity: 100
            }]
        );
        let muted = Note { muted: true, ..n };
        assert!(hits(&muted, 1, 0).is_empty());
    }

    #[test]
    fn chance_is_repeatable_and_roughly_its_percent() {
        let half = Note {
            chance: 50,
            ..note()
        };
        let played = |seed| {
            (0..1000)
                .filter(|pass| !hits(&half, seed, *pass).is_empty())
                .count()
        };
        assert_eq!(played(3), played(3));
        assert!((400..600).contains(&played(3)), "{}", played(3));
        let never = Note {
            chance: 0,
            ..note()
        };
        assert!((0..100).all(|pass| hits(&never, 3, pass).is_empty()));
    }

    #[test]
    fn a_ratchet_splits_the_length_and_an_offset_moves_it() {
        let n = Note {
            ratchet: 4,
            offset: -30,
            ..note()
        };
        let starts: Vec<u64> = hits(&n, 1, 0).iter().map(|h| h.start_tick).collect();
        assert_eq!(starts, vec![450, 510, 570, 630]);
        assert!(hits(&n, 1, 0).iter().all(|h| h.duration_ticks == 60));
        let early = Note {
            start_tick: 10,
            offset: -240,
            ..note()
        };
        assert_eq!(hits(&early, 1, 0)[0].start_tick, 0);
    }

    #[test]
    fn plain_notes_are_saved_as_before_and_steps_survive_saving() {
        let plain = serde_json::to_string(&note()).unwrap();
        assert!(
            !plain.contains("chance") && !plain.contains("ratchet") && !plain.contains("offset")
        );
        let step = Note {
            chance: 60,
            ratchet: 3,
            offset: 12,
            ..note()
        };
        let back: Note = serde_json::from_str(&serde_json::to_string(&step).unwrap()).unwrap();
        assert_eq!(back, step);
        let old: Note = serde_json::from_str(&plain).unwrap();
        assert!(is_plain(&old));
    }
}
