//! A deterministic demo project used by the CLI, tests and the first UI.
//!
//! The demo is intentionally simple: three subtractive synth tracks over four bars. It exercises
//! polyphony, envelopes, filters, panning and the offline renderer without requiring any assets.

use crate::ids::{ClipId, NoteId, TrackId};
use crate::model::{
    Clip, EnvelopeSettings, FilterKind, FilterSettings, Instrument, Master, MidiClip, Note,
    OscillatorSettings, Project, SubtractiveSettings, Track, Waveform,
};
use crate::time::{SampleRate, Tempo, TimeSignature};

const BAR: u64 = 3_840;
const EIGHTH: u64 = 480;

/// Builds the Justice demo project.
#[must_use]
pub fn demo_project(name: impl Into<String>, sample_rate: SampleRate, tempo: Tempo) -> Project {
    let mut project = Project::new(name, sample_rate, tempo);
    project.time_signature = TimeSignature::default();
    project.master = Master {
        volume_db: -4.0,
        limiter_enabled: true,
        effects: Vec::new(),
    };

    project.tracks.push(lead_track().into());
    project.tracks.push(bass_track().into());
    project.tracks.push(pad_track().into());

    project.next_id = 100;
    project
}

fn lead_track() -> Track {
    let mut track = Track::instrument(
        TrackId::new(1),
        "Lead",
        Instrument::Subtractive(SubtractiveSettings {
            oscillator: OscillatorSettings {
                waveform: Waveform::Saw,
                octave: 0,
                detune_cents: 4.0,
                pulse_width: 0.5,
            },
            filter: FilterSettings {
                kind: FilterKind::LowPass,
                cutoff_hz: 2_200.0,
                resonance: 0.35,
                env_amount: 0.45,
            },
            amp_envelope: EnvelopeSettings {
                attack_ms: 5.0,
                decay_ms: 150.0,
                sustain: 0.6,
                release_ms: 220.0,
            },
            filter_envelope: EnvelopeSettings {
                attack_ms: 5.0,
                decay_ms: 220.0,
                sustain: 0.15,
                release_ms: 260.0,
            },
            gain_db: -6.0,
            polyphony: 16,
        }),
    );
    track.volume_db = -8.0;
    track.pan = -0.2;

    let first = [
        69, 72, 76, 79, 76, 72, 69, 67, 69, 72, 76, 81, 79, 76, 72, 69,
    ];
    let second = [
        69, 72, 76, 79, 81, 79, 76, 72, 69, 72, 74, 76, 79, 76, 72, 69,
    ];

    track
        .clips
        .push(Clip::Midi(melody_clip(2, "Lead A", 0, &first, 3)));
    track
        .clips
        .push(Clip::Midi(melody_clip(40, "Lead B", 2 * BAR, &second, 19)));
    track
}

fn melody_clip(
    id: u64,
    name: &str,
    start_tick: u64,
    pitches: &[u8],
    first_note_id: u64,
) -> MidiClip {
    let mut clip = MidiClip::new(ClipId::new(id), name, start_tick, 2 * BAR);
    for (index, pitch) in pitches.iter().enumerate() {
        let note_id = first_note_id + index as u64;
        let velocity = if index % 4 == 0 { 108 } else { 92 };
        std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
            NoteId::new(note_id),
            *pitch,
            velocity,
            index as u64 * EIGHTH,
            420,
        ));
    }
    clip
}

fn bass_track() -> Track {
    let mut track = Track::instrument(
        TrackId::new(20),
        "Bass",
        Instrument::Subtractive(SubtractiveSettings {
            oscillator: OscillatorSettings {
                waveform: Waveform::Square,
                octave: -2,
                detune_cents: 0.0,
                pulse_width: 0.5,
            },
            filter: FilterSettings {
                kind: FilterKind::LowPass,
                cutoff_hz: 700.0,
                resonance: 0.25,
                env_amount: 0.3,
            },
            amp_envelope: EnvelopeSettings {
                attack_ms: 3.0,
                decay_ms: 120.0,
                sustain: 0.8,
                release_ms: 150.0,
            },
            filter_envelope: EnvelopeSettings {
                attack_ms: 3.0,
                decay_ms: 160.0,
                sustain: 0.2,
                release_ms: 180.0,
            },
            gain_db: -4.0,
            polyphony: 8,
        }),
    );
    track.volume_db = -6.0;

    let mut clip = MidiClip::new(ClipId::new(50), "Bass", 0, 4 * BAR);
    let notes = [(45, 0), (41, BAR), (48, 2 * BAR), (43, 3 * BAR)];
    for (index, (pitch, start)) in notes.iter().enumerate() {
        std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
            NoteId::new(51 + index as u64),
            *pitch,
            105,
            *start,
            BAR - 120,
        ));
    }
    track.clips.push(Clip::Midi(clip));
    track
}

fn pad_track() -> Track {
    let mut track = Track::instrument(
        TrackId::new(30),
        "Pad",
        Instrument::Subtractive(SubtractiveSettings {
            oscillator: OscillatorSettings {
                waveform: Waveform::Triangle,
                octave: 0,
                detune_cents: -3.0,
                pulse_width: 0.5,
            },
            filter: FilterSettings {
                kind: FilterKind::LowPass,
                cutoff_hz: 1_200.0,
                resonance: 0.15,
                env_amount: 0.2,
            },
            amp_envelope: EnvelopeSettings {
                attack_ms: 600.0,
                decay_ms: 800.0,
                sustain: 0.8,
                release_ms: 1_200.0,
            },
            filter_envelope: EnvelopeSettings {
                attack_ms: 800.0,
                decay_ms: 1_000.0,
                sustain: 0.4,
                release_ms: 1_500.0,
            },
            gain_db: -10.0,
            polyphony: 8,
        }),
    );
    track.volume_db = -18.0;
    track.pan = 0.25;

    let mut clip = MidiClip::new(ClipId::new(60), "Pad", 0, 4 * BAR);
    for (index, pitch) in [57, 60, 64].iter().enumerate() {
        std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
            NoteId::new(61 + index as u64),
            *pitch,
            55,
            0,
            4 * BAR - 1,
        ));
    }
    track.clips.push(Clip::Midi(clip));
    track
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_is_valid() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        project.validate().expect("demo must be valid");
        assert_eq!(project.tracks.len(), 3);
        assert_eq!(project.clip_count(), 4);
        assert_eq!(project.note_count(), 32 + 4 + 3);
        assert_eq!(project.duration_ticks(), 4 * BAR);
        assert!(project.duration_seconds() > 7.0);
    }

    #[test]
    fn demo_is_deterministic() {
        let sr = SampleRate::new(48_000).expect("sample rate");
        let tempo = Tempo::new(124.0).expect("tempo");
        let a = demo_project("Demo", sr, tempo);
        let b = demo_project("Demo", sr, tempo);
        assert_eq!(a, b);
    }
}
