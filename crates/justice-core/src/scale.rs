//! A project's musical scale: a root and a mode. The piano roll highlights its notes.

use justice_i18n::msg;
use serde::{Deserialize, Serialize};

/// The pattern of a scale, from its root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Major,
    Minor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    Locrian,
    HarmonicMinor,
    MelodicMinor,
    MajorPentatonic,
    MinorPentatonic,
    Blues,
}

impl Mode {
    /// Every mode, in menu order.
    pub const ALL: [Self; 12] = [
        Self::Major,
        Self::Minor,
        Self::Dorian,
        Self::Phrygian,
        Self::Lydian,
        Self::Mixolydian,
        Self::Locrian,
        Self::HarmonicMinor,
        Self::MelodicMinor,
        Self::MajorPentatonic,
        Self::MinorPentatonic,
        Self::Blues,
    ];

    /// Its full name ("Harmonic minor").
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Major => msg("Major"),
            Self::Minor => msg("Minor"),
            Self::Dorian => msg("Dorian"),
            Self::Phrygian => msg("Phrygian"),
            Self::Lydian => msg("Lydian"),
            Self::Mixolydian => msg("Mixolydian"),
            Self::Locrian => msg("Locrian"),
            Self::HarmonicMinor => msg("Harmonic minor"),
            Self::MelodicMinor => msg("Melodic minor"),
            Self::MajorPentatonic => msg("Major pentatonic"),
            Self::MinorPentatonic => msg("Minor pentatonic"),
            Self::Blues => msg("Blues"),
        }
    }

    /// A short name for tight spaces ("hmin").
    #[must_use]
    pub fn short(self) -> &'static str {
        match self {
            Self::Major => "maj",
            Self::Minor => "min",
            Self::Dorian => "dor",
            Self::Phrygian => "phr",
            Self::Lydian => "lyd",
            Self::Mixolydian => "mix",
            Self::Locrian => "loc",
            Self::HarmonicMinor => "hmin",
            Self::MelodicMinor => "mmin",
            Self::MajorPentatonic => "pent",
            Self::MinorPentatonic => "mpent",
            Self::Blues => "blues",
        }
    }

    /// Semitones above the root that belong to the scale.
    #[must_use]
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::Minor => &[0, 2, 3, 5, 7, 8, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            Self::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            Self::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Self::Locrian => &[0, 1, 3, 5, 6, 8, 10],
            Self::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Self::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            Self::MajorPentatonic => &[0, 2, 4, 7, 9],
            Self::MinorPentatonic => &[0, 3, 5, 7, 10],
            Self::Blues => &[0, 3, 5, 6, 7, 10],
        }
    }
}

/// A root note (0 = C … 11 = B) and a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scale {
    pub root: u8,
    pub mode: Mode,
}

/// Names of the twelve roots, sharps for the black keys.
pub const ROOT_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// The same with flats.
const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

impl Scale {
    /// The name of a pitch class (or a MIDI pitch) as this key writes it: E flat, not
    /// D sharp, in C minor.
    #[must_use]
    pub fn note_name(self, pitch: u8) -> &'static str {
        // The major key with the same notes decides; minor-like scales go by their minor.
        let up = match self.mode {
            Mode::Major | Mode::MajorPentatonic => 0,
            Mode::Dorian => 10,
            Mode::Phrygian => 8,
            Mode::Lydian => 7,
            Mode::Mixolydian => 5,
            Mode::Locrian => 1,
            Mode::Minor
            | Mode::HarmonicMinor
            | Mode::MelodicMinor
            | Mode::MinorPentatonic
            | Mode::Blues => 3,
        };
        // F, Bb, Eb, Ab and Db major have flats.
        let flats = matches!((self.root % 12 + up) % 12, 5 | 10 | 3 | 8 | 1);
        let names = if flats { FLAT_NAMES } else { ROOT_NAMES };
        names[usize::from(pitch % 12)]
    }

    /// Whether a MIDI pitch belongs to the scale.
    #[must_use]
    pub fn contains(self, pitch: u8) -> bool {
        let degree = (pitch + 12 - self.root % 12) % 12;
        self.mode.intervals().contains(&degree)
    }

    /// Whether a MIDI pitch is the scale's root.
    #[must_use]
    pub fn is_root(self, pitch: u8) -> bool {
        pitch % 12 == self.root % 12
    }

    /// "A min", for the top bar.
    #[must_use]
    pub fn short_name(self) -> String {
        format!("{} {}", self.note_name(self.root), self.mode.short())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_named_after_the_key() {
        let name = |root, mode, pitch| Scale { root, mode }.note_name(pitch);
        assert_eq!(name(0, Mode::Minor, 63), "Eb");
        assert_eq!(name(0, Mode::Blues, 66), "Gb");
        assert_eq!(name(9, Mode::Minor, 61), "C#");
        assert_eq!(name(2, Mode::Major, 66), "F#");
        assert_eq!(name(5, Mode::Major, 70), "Bb");
        assert_eq!(name(2, Mode::Dorian, 70), "A#");
        assert_eq!(name(7, Mode::Dorian, 70), "Bb");
        assert_eq!(name(4, Mode::Phrygian, 66), "F#");
        assert_eq!(name(1, Mode::Minor, 61), "C#");
    }

    #[test]
    fn a_minor_has_the_white_keys() {
        let scale = Scale {
            root: 9,
            mode: Mode::Minor,
        };
        let notes: Vec<u8> = (60..72).filter(|&pitch| scale.contains(pitch)).collect();
        assert_eq!(notes, [60, 62, 64, 65, 67, 69, 71]);
        assert!(scale.is_root(57) && scale.is_root(69) && !scale.is_root(60));
    }

    #[test]
    fn every_mode_starts_on_its_root_and_climbs() {
        for mode in Mode::ALL {
            let steps = mode.intervals();
            assert_eq!(steps[0], 0, "{}", mode.name());
            assert!(
                steps
                    .windows(2)
                    .all(|pair| pair[0] < pair[1] && pair[1] < 12)
            );
        }
    }

    #[test]
    fn a_scale_survives_saving() {
        let scale = Scale {
            root: 2,
            mode: Mode::HarmonicMinor,
        };
        let json = serde_json::to_string(&scale).unwrap();
        assert_eq!(json, r#"{"root":2,"mode":"harmonic_minor"}"#);
        assert_eq!(serde_json::from_str::<Scale>(&json).unwrap(), scale);
    }
}
