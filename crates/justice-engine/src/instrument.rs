//! One type for every built-in instrument, so the engine treats tracks alike.

use crate::drums::DrumKit;
use crate::piano::Piano;
use crate::plugin::{PluginInstrument, PluginSlot};
use crate::sample::{SampleBuffer, SampleCache};
use crate::sampler::Sampler;
use crate::synth::Synth;
use justice_core::{Instrument, NoteId};
use std::sync::Arc;

/// An instrument's settings and the samples it plays, ready for the audio thread.
#[derive(Clone, Debug)]
pub struct InstrumentSpec {
    /// The settings.
    pub instrument: Instrument,
    /// Each drum pad's loaded sample, by pad; empty for the synth.
    pub samples: Vec<Option<Arc<SampleBuffer>>>,
    /// The running plugin, for a plugin instrument (silent if there is none).
    pub plugin: Option<PluginSlot>,
}

impl InstrumentSpec {
    /// Gathers an instrument's samples (loading them on first use: call off the audio thread).
    pub fn new(instrument: &Instrument, samples: &mut SampleCache) -> Self {
        Self {
            samples: samples.for_instrument(instrument),
            instrument: instrument.clone(),
            plugin: None,
        }
    }

    /// The same, playing a plugin instrument through `slot`.
    #[must_use]
    pub fn with_plugin(mut self, slot: Option<PluginSlot>) -> Self {
        self.plugin = slot;
        self
    }

    /// What must match for a running player to take these settings in place: the kind,
    /// and the synth's voice count (its voice pool is allocated up front).
    #[must_use]
    pub fn shape(&self) -> (u8, u8) {
        match &self.instrument {
            Instrument::Subtractive(settings) => (0, settings.polyphony),
            Instrument::Drums(_) => (1, 0),
            Instrument::Sampler(_) => (2, 0),
            Instrument::Piano(_) => (3, 0),
            Instrument::Plugin(_) => (4, 0),
        }
    }
}

/// A playing instrument.
#[derive(Clone, Debug)]
pub enum InstrumentPlayer {
    /// The subtractive synth.
    Synth(Synth),
    /// The drum machine.
    Drums(DrumKit),
    /// The sampler.
    Sampler(Sampler),
    /// The piano.
    Piano(Piano),
    /// A plugin.
    Plugin(PluginInstrument),
}

impl InstrumentPlayer {
    /// Builds the instrument.
    #[must_use]
    pub fn new(sample_rate: f32, spec: &InstrumentSpec) -> Self {
        match &spec.instrument {
            Instrument::Subtractive(settings) => Self::Synth(Synth::new(sample_rate, settings)),
            Instrument::Drums(settings) => {
                Self::Drums(DrumKit::new(sample_rate, settings, &spec.samples))
            }
            Instrument::Sampler(settings) => Self::Sampler(Sampler::new(
                sample_rate,
                settings,
                spec.samples.first().cloned().flatten(),
            )),
            Instrument::Piano(settings) => Self::Piano(Piano::new(sample_rate, settings)),
            Instrument::Plugin(_) => Self::Plugin(PluginInstrument::new(
                spec.plugin.clone().unwrap_or_else(PluginSlot::silent),
            )),
        }
    }

    /// Takes new settings in place, without allocating. Settings of another kind are
    /// ignored: those need a new player, which [`InstrumentSpec::shape`] tells.
    pub fn set_settings(&mut self, spec: &InstrumentSpec) {
        match (self, &spec.instrument) {
            (Self::Synth(synth), Instrument::Subtractive(settings)) => synth.set_settings(settings),
            (Self::Drums(kit), Instrument::Drums(settings)) => {
                kit.set_settings(settings, &spec.samples);
            }
            (Self::Sampler(sampler), Instrument::Sampler(settings)) => {
                sampler.set_settings(settings, spec.samples.first().cloned().flatten());
            }
            (Self::Piano(piano), Instrument::Piano(settings)) => piano.set_settings(settings),
            _ => {}
        }
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        match self {
            Self::Synth(synth) => synth.note_on(note_id, pitch, velocity),
            Self::Drums(kit) => kit.note_on(note_id, pitch, velocity),
            Self::Sampler(sampler) => sampler.note_on(note_id, pitch, velocity),
            Self::Piano(piano) => piano.note_on(note_id, pitch, velocity),
            Self::Plugin(plugin) => plugin.note_on(note_id, pitch, velocity),
        }
    }

    /// Releases a note. Drum hits are one-shots and ignore it.
    pub fn note_off(&mut self, note_id: NoteId) {
        match self {
            Self::Synth(synth) => synth.note_off(note_id),
            Self::Sampler(sampler) => sampler.note_off(note_id),
            Self::Piano(piano) => piano.note_off(note_id),
            Self::Plugin(plugin) => plugin.note_off(note_id),
            Self::Drums(_) => {}
        }
    }

    /// Whether a note is still held. Drum hits count as held, so playback that starts
    /// in the middle of one does not hit the pad late.
    #[must_use]
    pub fn is_held(&self, note_id: NoteId) -> bool {
        match self {
            Self::Synth(synth) => synth.is_held(note_id),
            Self::Sampler(sampler) => sampler.is_held(note_id),
            Self::Piano(piano) => piano.is_held(note_id),
            Self::Plugin(plugin) => plugin.is_held(note_id),
            Self::Drums(_) => true,
        }
    }

    /// Releases every held note except those `keep` accepts. Drum hits ring out.
    pub fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        match self {
            Self::Synth(synth) => synth.release_unless(keep),
            Self::Sampler(sampler) => sampler.release_unless(keep),
            Self::Piano(piano) => piano.release_unless(keep),
            Self::Plugin(plugin) => plugin.release_unless(keep),
            Self::Drums(_) => {}
        }
    }

    /// Releases every note. Drum hits ring out.
    pub fn all_notes_off(&mut self) {
        match self {
            Self::Synth(synth) => synth.all_notes_off(),
            Self::Sampler(sampler) => sampler.all_notes_off(),
            Self::Piano(piano) => piano.all_notes_off(),
            Self::Plugin(plugin) => plugin.all_notes_off(),
            Self::Drums(_) => {}
        }
    }

    /// Where a sampler is in its sample ([`Sampler::playhead`]).
    #[must_use]
    pub fn playhead(&self) -> Option<f32> {
        match self {
            Self::Sampler(sampler) => sampler.playhead(),
            _ => None,
        }
    }

    /// Number of voices sounding.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        match self {
            Self::Synth(synth) => synth.active_voice_count(),
            Self::Drums(kit) => kit.active_voice_count(),
            Self::Sampler(sampler) => sampler.active_voice_count(),
            Self::Piano(piano) => piano.active_voice_count(),
            Self::Plugin(plugin) => plugin.held_count(),
        }
    }

    /// Whether the instrument plays in stereo ([`InstrumentPlayer::render_stereo`]) rather
    /// than mono ([`InstrumentPlayer::render_add`]).
    #[must_use]
    pub const fn is_stereo(&self) -> bool {
        match self {
            Self::Plugin(_) | Self::Sampler(_) => true,
            // Mono until a pad is panned, so an older kit renders as it did.
            Self::Drums(kit) => kit.is_stereo(),
            _ => false,
        }
    }

    /// Adds the output to a mono buffer of the track's own. A stereo instrument adds nothing.
    pub fn render_add(&mut self, output: &mut [f32]) {
        match self {
            Self::Synth(synth) => synth.render_add(output),
            Self::Drums(kit) if !kit.is_stereo() => kit.render_add(output),
            Self::Drums(_) => {}
            Self::Piano(piano) => piano.render_add(output),
            Self::Sampler(_) | Self::Plugin(_) => {}
        }
    }

    /// Sets a plugin instrument's parameter (normalized); other instruments ignore it.
    pub fn plugin_param(&mut self, id: u32, value: f64) {
        if let Self::Plugin(plugin) = self {
            plugin.param(id, value);
        }
    }

    /// At the start of each engine block: where the song is, for a plugin instrument.
    pub fn set_transport(&mut self, transport: crate::plugin::Transport) {
        if let Self::Plugin(plugin) = self {
            plugin.set_transport(transport);
        }
    }

    /// At the start of each engine block, before its notes: a plugin starts working on
    /// its block (see [`PluginInstrument`]).
    pub fn prepare(&mut self) {
        if let Self::Plugin(plugin) = self {
            plugin.prepare();
        }
    }

    /// Writes a stereo instrument's output (overwriting both buffers).
    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self {
            Self::Plugin(plugin) => plugin.render(left, right),
            Self::Sampler(sampler) => {
                left.fill(0.0);
                right.fill(0.0);
                sampler.render_stereo_add(left, right);
            }
            Self::Drums(kit) => {
                left.fill(0.0);
                right.fill(0.0);
                kit.render_stereo_add(left, right);
            }
            _ => {}
        }
    }

    /// Silences everything.
    pub fn reset(&mut self) {
        match self {
            Self::Synth(synth) => synth.reset(),
            Self::Drums(kit) => kit.reset(),
            Self::Sampler(sampler) => sampler.reset(),
            Self::Piano(piano) => piano.reset(),
            Self::Plugin(plugin) => plugin.reset(),
        }
    }
}
