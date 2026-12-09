//! Factory presets for the subtractive synth: starting points that make a new track sound like
//! a part of a song (a bass, a pad, a lead) instead of the same raw saw on every track.

use crate::{
    EnvelopeSettings, FilterKind, FilterSettings, OscillatorSettings, SubtractiveSettings, Waveform,
};

/// A named set of synth settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    /// What it is for, shown next to the name ("bass", "pad").
    pub kind: &'static str,
    pub settings: SubtractiveSettings,
}

#[allow(clippy::too_many_arguments)]
const fn synth(
    waveform: Waveform,
    octave: i8,
    detune_cents: f32,
    filter: (FilterKind, f32, f32, f32),
    amp: (f32, f32, f32, f32),
    filter_env: (f32, f32, f32, f32),
    gain_db: f32,
    polyphony: u8,
) -> SubtractiveSettings {
    SubtractiveSettings {
        oscillator: OscillatorSettings {
            waveform,
            octave,
            detune_cents,
            pulse_width: 0.5,
        },
        filter: FilterSettings {
            kind: filter.0,
            cutoff_hz: filter.1,
            resonance: filter.2,
            env_amount: filter.3,
        },
        amp_envelope: EnvelopeSettings {
            attack_ms: amp.0,
            decay_ms: amp.1,
            sustain: amp.2,
            release_ms: amp.3,
        },
        filter_envelope: EnvelopeSettings {
            attack_ms: filter_env.0,
            decay_ms: filter_env.1,
            sustain: filter_env.2,
            release_ms: filter_env.3,
        },
        gain_db,
        polyphony,
    }
}

/// The factory presets, in browser order.
#[must_use]
pub fn presets() -> Vec<Preset> {
    use FilterKind::{BandPass, HighPass, LowPass};
    use Waveform::{Saw, Sine, Square, Triangle};
    vec![
        Preset {
            name: "Init",
            kind: "raw saw",
            settings: SubtractiveSettings::default(),
        },
        Preset {
            name: "Deep Bass",
            kind: "bass",
            settings: synth(
                Square,
                -2,
                0.0,
                (LowPass, 520.0, 0.2, 0.35),
                (3.0, 140.0, 0.85, 120.0),
                (2.0, 140.0, 0.1, 120.0),
                -5.0,
                4,
            ),
        },
        Preset {
            name: "Sub",
            kind: "bass",
            settings: synth(
                Sine,
                -2,
                0.0,
                (LowPass, 300.0, 0.0, 0.0),
                (4.0, 100.0, 1.0, 90.0),
                (5.0, 200.0, 0.5, 200.0),
                -3.0,
                2,
            ),
        },
        Preset {
            name: "Acid",
            kind: "bass",
            settings: synth(
                Saw,
                -1,
                0.0,
                (LowPass, 380.0, 0.78, 0.7),
                (2.0, 180.0, 0.5, 90.0),
                (1.0, 170.0, 0.0, 120.0),
                -7.0,
                1,
            ),
        },
        Preset {
            name: "Soft Pad",
            kind: "pad",
            settings: synth(
                Saw,
                0,
                9.0,
                (LowPass, 1_400.0, 0.15, 0.25),
                (420.0, 900.0, 0.75, 1_200.0),
                (600.0, 1_500.0, 0.4, 1_200.0),
                -12.0,
                16,
            ),
        },
        Preset {
            name: "Glass Keys",
            kind: "keys",
            settings: synth(
                Triangle,
                0,
                3.0,
                (LowPass, 3_200.0, 0.3, 0.3),
                (2.0, 650.0, 0.25, 420.0),
                (1.0, 400.0, 0.1, 400.0),
                -8.0,
                12,
            ),
        },
        Preset {
            name: "Pluck",
            kind: "pluck",
            settings: synth(
                Saw,
                0,
                5.0,
                (LowPass, 900.0, 0.4, 0.8),
                (1.0, 260.0, 0.0, 220.0),
                (1.0, 180.0, 0.0, 180.0),
                -8.0,
                12,
            ),
        },
        Preset {
            name: "Bright Lead",
            kind: "lead",
            settings: synth(
                Square,
                0,
                6.0,
                (LowPass, 2_600.0, 0.4, 0.35),
                (6.0, 200.0, 0.7, 240.0),
                (5.0, 260.0, 0.3, 240.0),
                -9.0,
                4,
            ),
        },
        Preset {
            name: "Thin Lead",
            kind: "lead",
            settings: synth(
                Saw,
                1,
                0.0,
                (BandPass, 1_800.0, 0.45, 0.2),
                (8.0, 150.0, 0.8, 200.0),
                (5.0, 200.0, 0.5, 200.0),
                -10.0,
                2,
            ),
        },
        Preset {
            name: "Air",
            kind: "texture",
            settings: synth(
                Saw,
                1,
                12.0,
                (HighPass, 1_500.0, 0.2, 0.0),
                (900.0, 1_000.0, 0.8, 1_800.0),
                (5.0, 250.0, 0.2, 300.0),
                -16.0,
                16,
            ),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_unique_names_and_valid_settings() {
        let all = presets();
        let mut names: Vec<_> = all.iter().map(|preset| preset.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len());
        for preset in &all {
            let s = &preset.settings;
            assert!(
                (20.0..=20_000.0).contains(&s.filter.cutoff_hz),
                "{}",
                preset.name
            );
            assert!(
                (0.0..=1.0).contains(&s.amp_envelope.sustain),
                "{}",
                preset.name
            );
            assert!(s.polyphony >= 1, "{}", preset.name);
        }
    }
}
