//! Polyphonic subtractive synthesizer.
//!
//! Voice allocation is deterministic: reuse the voice already playing the same note, then an idle
//! voice, then steal the oldest active voice. No allocation happens on note-on.

use justice_core::{
    EnvelopeSettings, FilterKind, NoteId, SubtractiveSettings, Waveform as CoreWaveform,
};
use justice_dsp::{
    envelope::{Adsr, AdsrConfig, Stage},
    filter::{FilterMode, StateVariableFilter},
    math::{db_to_linear, midi_to_hz},
    oscillator::{Oscillator, Waveform},
};

/// A single synthesizer voice.
#[derive(Clone, Debug)]
struct Voice {
    oscillator: Oscillator,
    filter: StateVariableFilter,
    amp_envelope: Adsr,
    filter_envelope: Adsr,
    base_cutoff: f32,
    env_amount: f32,
    octave: i8,
    detune_cents: f32,
    waveform: Waveform,
    pulse_width: f32,
    mode: FilterMode,
    resonance: f32,
    note_id: Option<NoteId>,
    pitch: u8,
    velocity_gain: f32,
    active: bool,
    age: u64,
}

impl Voice {
    fn new(sample_rate: f32, settings: &SubtractiveSettings) -> Self {
        let mut filter = StateVariableFilter::new(sample_rate);
        filter.set_mode(map_filter_kind(settings.filter.kind));
        filter.set_resonance(settings.filter.resonance);

        Self {
            oscillator: Oscillator::new(sample_rate),
            filter,
            amp_envelope: Adsr::new(sample_rate, map_envelope(&settings.amp_envelope)),
            filter_envelope: Adsr::new(sample_rate, map_envelope(&settings.filter_envelope)),
            base_cutoff: settings.filter.cutoff_hz,
            env_amount: settings.filter.env_amount,
            octave: settings.oscillator.octave,
            detune_cents: settings.oscillator.detune_cents,
            waveform: map_waveform(settings.oscillator.waveform),
            pulse_width: settings.oscillator.pulse_width,
            mode: map_filter_kind(settings.filter.kind),
            resonance: settings.filter.resonance,
            note_id: None,
            pitch: 0,
            velocity_gain: 0.0,
            active: false,
            age: 0,
        }
    }

    fn frequency(&self) -> f32 {
        let midi = f32::from(self.pitch) + f32::from(self.octave) * 12.0;
        midi_to_hz(midi) * 2.0_f32.powf(self.detune_cents / 1_200.0)
    }

    /// Takes new settings, including while sounding: knobs move live.
    fn apply(&mut self, settings: &SubtractiveSettings) {
        let osc = &settings.oscillator;
        let filter = &settings.filter;
        self.octave = osc.octave;
        self.detune_cents = osc.detune_cents;
        self.waveform = map_waveform(osc.waveform);
        self.pulse_width = osc.pulse_width;
        self.base_cutoff = filter.cutoff_hz;
        self.env_amount = filter.env_amount;
        self.mode = map_filter_kind(filter.kind);
        self.resonance = filter.resonance;
        self.amp_envelope
            .set_config(map_envelope(&settings.amp_envelope));
        self.filter_envelope
            .set_config(map_envelope(&settings.filter_envelope));
        self.filter.set_mode(self.mode);
        self.filter.set_resonance(self.resonance);
        if self.active {
            self.oscillator.set_waveform(self.waveform);
            self.oscillator.set_pulse_width(self.pulse_width);
            self.oscillator.set_frequency(self.frequency());
        }
    }

    fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8, age: u64) {
        self.pitch = pitch;
        let frequency = self.frequency();

        self.oscillator.reset();
        self.oscillator.set_waveform(self.waveform);
        self.oscillator.set_pulse_width(self.pulse_width);
        self.oscillator.set_frequency(frequency);

        self.filter.reset();
        self.filter.set_mode(self.mode);
        self.filter.set_resonance(self.resonance);

        self.amp_envelope.reset();
        self.amp_envelope.note_on();
        self.filter_envelope.reset();
        self.filter_envelope.note_on();

        self.note_id = Some(note_id);
        self.velocity_gain = (f32::from(velocity) / 127.0).powf(1.2);
        self.active = true;
        self.age = age;
    }

    fn note_off(&mut self) {
        self.amp_envelope.note_off();
        self.filter_envelope.note_off();
    }

    fn render_add(&mut self, output: &mut [f32]) {
        if !self.active {
            return;
        }

        let cutoff =
            self.base_cutoff * 2.0_f32.powf(self.env_amount * self.filter_envelope.level() * 4.0);
        self.filter.set_cutoff(cutoff);

        // Each stage runs over the whole segment: the oscillator, then the filter and the
        // amplitude envelope. Same values as interleaving them sample by sample.
        for chunk in output.chunks_mut(BLOCK) {
            let frames = chunk.len();
            let mut wave = [0.0_f32; BLOCK];
            let mut amp = [0.0_f32; BLOCK];
            self.oscillator.render(&mut wave[..frames]);
            self.amp_envelope.render(&mut amp[..frames]);
            self.filter_envelope.advance(frames);
            let gain = self.velocity_gain;
            for ((sample, wave), amp) in chunk.iter_mut().zip(&wave).zip(&amp) {
                *sample += self.filter.process(*wave) * amp * gain;
            }
            if !self.amp_envelope.is_active() {
                // Past the release: the rest of the segment is silent.
                self.active = false;
                break;
            }
        }
    }

    fn reset(&mut self) {
        self.oscillator.reset();
        self.filter.reset();
        self.amp_envelope.reset();
        self.filter_envelope.reset();
        self.active = false;
        self.note_id = None;
        self.age = 0;
    }
}

/// Frames a voice renders at a time; the engine's segments are at most this long.
const BLOCK: usize = 64;

/// A polyphonic subtractive synthesizer with a fixed voice pool.
#[derive(Clone, Debug)]
pub struct Synth {
    voices: Vec<Voice>,
    gain: f32,
    next_age: u64,
}

impl Synth {
    /// Builds a synth with the requested polyphony.
    #[must_use]
    pub fn new(sample_rate: f32, settings: &SubtractiveSettings) -> Self {
        let polyphony = usize::from(settings.polyphony.clamp(1, 64));
        let voices = (0..polyphony)
            .map(|_| Voice::new(sample_rate, settings))
            .collect();

        Self {
            voices,
            gain: db_to_linear(settings.gain_db),
            next_age: 1,
        }
    }

    /// Takes new settings without allocating; sounding notes follow them. A change of
    /// polyphony is ignored: it needs a new synth (built off the audio thread).
    pub fn set_settings(&mut self, settings: &SubtractiveSettings) {
        self.gain = db_to_linear(settings.gain_db);
        for voice in &mut self.voices {
            voice.apply(settings);
        }
    }

    /// Returns the number of voices in the pool.
    #[must_use]
    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// Returns the number of active voices.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|voice| voice.active).count()
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        if self.voices.is_empty() {
            return;
        }

        let index = self
            .voices
            .iter()
            .position(|voice| voice.note_id == Some(note_id))
            .or_else(|| self.voices.iter().position(|voice| !voice.active))
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, voice)| voice.age)
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            });

        let age = self.next_age;
        self.next_age = self.next_age.wrapping_add(1);
        self.voices[index].note_on(note_id, pitch, velocity, age);
    }

    /// Releases the voice playing the given note.
    pub fn note_off(&mut self, note_id: NoteId) {
        for voice in &mut self.voices {
            if voice.note_id == Some(note_id) && voice.active {
                voice.note_off();
            }
        }
    }

    /// Releases every active voice.
    /// Whether a note is held: its voice is sounding and not yet released.
    #[must_use]
    pub fn is_held(&self, note_id: NoteId) -> bool {
        self.voices.iter().any(|voice| {
            voice.active
                && voice.note_id == Some(note_id)
                && !matches!(voice.amp_envelope.stage(), Stage::Release | Stage::Idle)
        })
    }

    /// Releases every held note except those `keep` accepts, given the note's id and pitch.
    pub fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        for voice in &mut self.voices {
            if voice.active && !voice.note_id.is_some_and(|id| keep(id, voice.pitch)) {
                voice.note_off();
            }
        }
    }

    pub fn all_notes_off(&mut self) {
        for voice in &mut self.voices {
            if voice.active {
                voice.note_off();
            }
        }
    }

    /// Adds the synth output to a mono buffer. The buffer is not cleared.
    pub fn render_add(&mut self, output: &mut [f32]) {
        if output.is_empty() {
            return;
        }
        for voice in &mut self.voices {
            voice.render_add(output);
        }
        for sample in output {
            *sample *= self.gain;
        }
    }

    /// Resets all voices to silence.
    pub fn reset(&mut self) {
        for voice in &mut self.voices {
            voice.reset();
        }
    }
}

fn map_waveform(waveform: CoreWaveform) -> Waveform {
    match waveform {
        CoreWaveform::Sine => Waveform::Sine,
        CoreWaveform::Saw => Waveform::Saw,
        CoreWaveform::Square => Waveform::Square,
        CoreWaveform::Triangle => Waveform::Triangle,
    }
}

fn map_filter_kind(kind: FilterKind) -> FilterMode {
    match kind {
        FilterKind::LowPass => FilterMode::LowPass,
        FilterKind::BandPass => FilterMode::BandPass,
        FilterKind::HighPass => FilterMode::HighPass,
    }
}

fn map_envelope(settings: &EnvelopeSettings) -> AdsrConfig {
    AdsrConfig {
        attack: settings.attack_ms.max(0.0) / 1_000.0,
        decay: settings.decay_ms.max(0.0) / 1_000.0,
        sustain: settings.sustain.clamp(0.0, 1.0),
        release: settings.release_ms.max(0.0) / 1_000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_testkit::is_silent;

    fn settings(polyphony: u8) -> SubtractiveSettings {
        SubtractiveSettings {
            polyphony,
            ..SubtractiveSettings::default()
        }
    }

    #[test]
    fn voice_pool_matches_polyphony() {
        let synth = Synth::new(48_000.0, &settings(8));
        assert_eq!(synth.voice_count(), 8);
        assert_eq!(synth.active_voice_count(), 0);
    }

    #[test]
    fn note_on_allocates_voices_and_note_off_releases_them() {
        let mut synth = Synth::new(48_000.0, &settings(4));
        synth.note_on(NoteId::new(1), 60, 100);
        synth.note_on(NoteId::new(2), 64, 100);
        assert_eq!(synth.active_voice_count(), 2);

        synth.note_off(NoteId::new(1));
        let mut buffer = vec![0.0; 48_000];
        synth.render_add(&mut buffer);
        assert!(!is_silent(&buffer, 1.0e-5));
    }

    #[test]
    fn polyphony_limit_is_respected() {
        let mut synth = Synth::new(48_000.0, &settings(2));
        synth.note_on(NoteId::new(1), 60, 100);
        synth.note_on(NoteId::new(2), 62, 100);
        synth.note_on(NoteId::new(3), 64, 100);
        assert_eq!(synth.active_voice_count(), 2);
    }

    #[test]
    fn output_is_finite_and_bounded() {
        let mut synth = Synth::new(48_000.0, &settings(4));
        for (index, pitch) in [60, 64, 67, 72].into_iter().enumerate() {
            synth.note_on(NoteId::new(index as u64 + 1), pitch, 110);
        }
        let mut buffer = vec![0.0; 4_800];
        synth.render_add(&mut buffer);
        for sample in &buffer {
            assert!(sample.is_finite());
            assert!(sample.abs() < 10.0);
        }
    }

    #[test]
    fn reset_silences_the_synth() {
        let mut synth = Synth::new(48_000.0, &settings(4));
        synth.note_on(NoteId::new(1), 60, 100);
        synth.reset();
        let mut buffer = vec![0.0; 1_000];
        synth.render_add(&mut buffer);
        assert!(is_silent(&buffer, 1.0e-6));
    }
}
