//! One type for every built-in instrument, so the engine treats tracks alike.

use crate::drums::DrumKit;
use crate::piano::Piano;
use crate::plugin::{PluginInstrument, PluginSlot};
use crate::sample::{SampleBuffer, SampleCache};
use crate::sampler::Sampler;
use crate::synth::Synth;
use justice_core::{Instrument, NoteId, controls::Control};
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

/// The kinds of instrument.
#[derive(Clone, Debug)]
enum Kind {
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

/// How far the pitch wheel bends the built-in instruments, semitones.
const BEND_RANGE: f32 = 2.0;
/// The mod wheel's vibrato on the built-in instruments: cycles a second, and semitones at
/// its most.
const VIBRATO_HZ: f32 = 5.5;
const VIBRATO_DEPTH: f32 = 0.5;
/// Notes the sustain pedal holds at most.
const PEDALLED: usize = 128;

/// What the controllers do to a built-in instrument; a plugin gets them itself.
#[derive(Clone, Debug)]
struct Hands {
    sample_rate: f32,
    /// The pitch wheel and the mod wheel.
    bend: f32,
    wheel: f32,
    /// Where the vibrato is in its cycle, 0..1.
    turn: f32,
    /// Semitones the instrument is bent by now.
    bent: f32,
    /// The volume and expression controllers, and their product, gliding.
    volume: f32,
    expression: f32,
    level: justice_dsp::smooth::Smoothed,
    /// The sustain pedal, and the notes let go while it is down.
    pedal: bool,
    waiting: Vec<NoteId>,
}

/// A playing instrument, and what the controllers do to it.
#[derive(Clone, Debug)]
pub struct InstrumentPlayer {
    kind: Kind,
    hands: Hands,
}

impl InstrumentPlayer {
    /// Builds the instrument.
    #[must_use]
    pub fn new(sample_rate: f32, spec: &InstrumentSpec) -> Self {
        let mut level = justice_dsp::smooth::Smoothed::new(sample_rate);
        level.set(1.0);
        Self {
            kind: Kind::new(sample_rate, spec),
            hands: Hands {
                sample_rate,
                bend: 0.0,
                wheel: 0.0,
                turn: 0.0,
                bent: 0.0,
                volume: 1.0,
                expression: 1.0,
                level,
                pedal: false,
                waiting: Vec::with_capacity(PEDALLED),
            },
        }
    }

    /// Takes new settings in place, without allocating. Settings of another kind are
    /// ignored: those need a new player, which [`InstrumentSpec::shape`] tells.
    pub fn set_settings(&mut self, spec: &InstrumentSpec) {
        self.kind.set_settings(spec);
    }

    /// Moves a control: the pitch wheel, the mod wheel (vibrato), volume, expression and the
    /// sustain pedal on a built-in instrument; anything on a plugin.
    pub fn control(&mut self, control: Control, value: f32) {
        if let Kind::Plugin(plugin) = &mut self.kind {
            plugin.control(control, value);
            return;
        }
        let hands = &mut self.hands;
        match control {
            Control::PitchBend => hands.bend = value,
            Control::MOD_WHEEL => hands.wheel = value,
            Control::Cc(7) => hands.volume = value,
            Control::EXPRESSION => hands.expression = value,
            Control::SUSTAIN => {
                hands.pedal = value >= 0.5;
                if !hands.pedal {
                    self.lift();
                }
            }
            Control::Cc(_) => {}
        }
        // As loud as a fader at that height: squared, as MIDI instruments take it.
        let level = self.hands.volume * self.hands.expression;
        self.hands.level.set(level * level);
    }

    /// Lets go of the notes the pedal holds.
    fn lift(&mut self) {
        for note in self.hands.waiting.drain(..) {
            self.kind.note_off(note);
        }
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        self.hands.waiting.retain(|waiting| *waiting != note_id);
        self.kind.note_on(note_id, pitch, velocity);
    }

    /// Releases a note, or leaves it to the pedal. Drum hits are one-shots and ignore it.
    pub fn note_off(&mut self, note_id: NoteId) {
        let hands = &mut self.hands;
        if hands.pedal && hands.waiting.len() < PEDALLED && self.kind.is_held(note_id) {
            if !hands.waiting.contains(&note_id) {
                hands.waiting.push(note_id);
            }
        } else {
            self.kind.note_off(note_id);
        }
    }

    /// Whether a note is still held. Drum hits count as held, so playback that starts
    /// in the middle of one does not hit the pad late.
    #[must_use]
    pub fn is_held(&self, note_id: NoteId) -> bool {
        self.kind.is_held(note_id)
    }

    /// Releases every held note except those `keep` accepts, and those only the pedal holds.
    /// Drum hits ring out.
    pub fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        self.lift();
        self.kind.release_unless(keep);
    }

    /// Releases every note. Drum hits ring out.
    pub fn all_notes_off(&mut self) {
        self.hands.waiting.clear();
        self.kind.all_notes_off();
    }

    /// Where a sampler is in its sample ([`Sampler::playhead`]).
    #[must_use]
    pub fn playhead(&self) -> Option<f32> {
        self.kind.playhead()
    }

    /// Number of voices sounding.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.kind.active_voice_count()
    }

    /// Whether the instrument plays in stereo ([`InstrumentPlayer::render_stereo`]) rather
    /// than mono ([`InstrumentPlayer::render_add`]).
    #[must_use]
    pub const fn is_stereo(&self) -> bool {
        self.kind.is_stereo()
    }

    /// Bends the voices for the next `frames` frames.
    fn bend(&mut self, frames: usize) {
        let hands = &mut self.hands;
        let mut semitones = hands.bend * BEND_RANGE;
        if hands.wheel > 0.0 && matches!(self.kind, Kind::Synth(_) | Kind::Sampler(_)) {
            hands.turn = (hands.turn + VIBRATO_HZ * frames as f32 / hands.sample_rate).fract();
            let swing = (hands.turn * std::f32::consts::TAU).sin();
            semitones += hands.wheel * VIBRATO_DEPTH * swing;
        } else {
            hands.turn = 0.0;
        }
        if semitones != hands.bent {
            hands.bent = semitones;
            self.kind.set_bend(semitones);
        }
    }

    /// Whether the controllers change the level now.
    fn is_level_moved(&self) -> bool {
        !matches!(self.kind, Kind::Plugin(_))
            && (self.hands.level.value() != 1.0 || self.hands.level.target() != 1.0)
    }

    /// Adds the output to a mono buffer of the track's own, silent until then. A stereo
    /// instrument adds nothing.
    pub fn render_add(&mut self, output: &mut [f32]) {
        self.bend(output.len());
        self.kind.render_add(output);
        if self.is_level_moved() {
            for sample in output {
                *sample *= self.hands.level.tick();
            }
        }
    }

    /// Sets a plugin instrument's parameter (normalized); other instruments ignore it.
    pub fn plugin_param(&mut self, id: u32, value: f64) {
        self.kind.plugin_param(id, value);
    }

    /// At the start of each engine block: where the song is, for a plugin instrument.
    pub fn set_transport(&mut self, transport: crate::plugin::Transport) {
        self.kind.set_transport(transport);
    }

    /// At the start of each engine block, before its notes: a plugin starts working on
    /// its block (see [`PluginInstrument`]).
    pub fn prepare(&mut self) {
        self.kind.prepare();
    }

    /// Writes a stereo instrument's output (overwriting both buffers).
    pub fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.bend(left.len().min(right.len()));
        self.kind.render_stereo(left, right);
        if self.is_level_moved() {
            for (left, right) in left.iter_mut().zip(right) {
                let level = self.hands.level.tick();
                *left *= level;
                *right *= level;
            }
        }
    }

    /// Silences everything.
    pub fn reset(&mut self) {
        self.hands.waiting.clear();
        self.kind.reset();
    }
}

impl Kind {
    /// Bends every voice by `semitones`. Drums do not bend.
    fn set_bend(&mut self, semitones: f32) {
        match self {
            Self::Synth(synth) => synth.set_bend(semitones),
            Self::Sampler(sampler) => sampler.set_bend(semitones),
            Self::Piano(piano) => piano.set_bend(semitones),
            Self::Drums(_) | Self::Plugin(_) => {}
        }
    }

    /// Builds the instrument.
    fn new(sample_rate: f32, spec: &InstrumentSpec) -> Self {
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
    fn set_settings(&mut self, spec: &InstrumentSpec) {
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
    fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        match self {
            Self::Synth(synth) => synth.note_on(note_id, pitch, velocity),
            Self::Drums(kit) => kit.note_on(note_id, pitch, velocity),
            Self::Sampler(sampler) => sampler.note_on(note_id, pitch, velocity),
            Self::Piano(piano) => piano.note_on(note_id, pitch, velocity),
            Self::Plugin(plugin) => plugin.note_on(note_id, pitch, velocity),
        }
    }

    /// Releases a note. Drum hits are one-shots and ignore it.
    fn note_off(&mut self, note_id: NoteId) {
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
    fn is_held(&self, note_id: NoteId) -> bool {
        match self {
            Self::Synth(synth) => synth.is_held(note_id),
            Self::Sampler(sampler) => sampler.is_held(note_id),
            Self::Piano(piano) => piano.is_held(note_id),
            Self::Plugin(plugin) => plugin.is_held(note_id),
            Self::Drums(_) => true,
        }
    }

    /// Releases every held note except those `keep` accepts. Drum hits ring out.
    fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        match self {
            Self::Synth(synth) => synth.release_unless(keep),
            Self::Sampler(sampler) => sampler.release_unless(keep),
            Self::Piano(piano) => piano.release_unless(keep),
            Self::Plugin(plugin) => plugin.release_unless(keep),
            Self::Drums(_) => {}
        }
    }

    /// Releases every note. Drum hits ring out.
    fn all_notes_off(&mut self) {
        match self {
            Self::Synth(synth) => synth.all_notes_off(),
            Self::Sampler(sampler) => sampler.all_notes_off(),
            Self::Piano(piano) => piano.all_notes_off(),
            Self::Plugin(plugin) => plugin.all_notes_off(),
            Self::Drums(_) => {}
        }
    }

    /// Where a sampler is in its sample ([`Sampler::playhead`]).
    fn playhead(&self) -> Option<f32> {
        match self {
            Self::Sampler(sampler) => sampler.playhead(),
            _ => None,
        }
    }

    /// Number of voices sounding.
    fn active_voice_count(&self) -> usize {
        match self {
            Self::Synth(synth) => synth.active_voice_count(),
            Self::Drums(kit) => kit.active_voice_count(),
            Self::Sampler(sampler) => sampler.active_voice_count(),
            Self::Piano(piano) => piano.active_voice_count(),
            Self::Plugin(plugin) => plugin.held_count(),
        }
    }

    /// Whether the instrument plays in stereo ([`Kind::render_stereo`]) rather
    /// than mono ([`Kind::render_add`]).
    const fn is_stereo(&self) -> bool {
        match self {
            Self::Plugin(_) | Self::Sampler(_) => true,
            // Mono until a pad is panned, so an older kit renders as it did.
            Self::Drums(kit) => kit.is_stereo(),
            _ => false,
        }
    }

    /// Adds the output to a mono buffer of the track's own. A stereo instrument adds nothing.
    fn render_add(&mut self, output: &mut [f32]) {
        match self {
            Self::Synth(synth) => synth.render_add(output),
            Self::Drums(kit) if !kit.is_stereo() => kit.render_add(output),
            Self::Drums(_) => {}
            Self::Piano(piano) => piano.render_add(output),
            Self::Sampler(_) | Self::Plugin(_) => {}
        }
    }

    /// Sets a plugin instrument's parameter (normalized); other instruments ignore it.
    fn plugin_param(&mut self, id: u32, value: f64) {
        if let Self::Plugin(plugin) = self {
            plugin.param(id, value);
        }
    }

    /// At the start of each engine block: where the song is, for a plugin instrument.
    fn set_transport(&mut self, transport: crate::plugin::Transport) {
        if let Self::Plugin(plugin) = self {
            plugin.set_transport(transport);
        }
    }

    /// At the start of each engine block, before its notes: a plugin starts working on
    /// its block (see [`PluginInstrument`]).
    fn prepare(&mut self) {
        if let Self::Plugin(plugin) = self {
            plugin.prepare();
        }
    }

    /// Writes a stereo instrument's output (overwriting both buffers).
    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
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
    fn reset(&mut self) {
        match self {
            Self::Synth(synth) => synth.reset(),
            Self::Drums(kit) => kit.reset(),
            Self::Sampler(sampler) => sampler.reset(),
            Self::Piano(piano) => piano.reset(),
            Self::Plugin(plugin) => plugin.reset(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn player(instrument: Instrument) -> InstrumentPlayer {
        let spec = InstrumentSpec::new(&instrument, &mut SampleCache::new(48_000));
        InstrumentPlayer::new(RATE, &spec)
    }

    fn play(player: &mut InstrumentPlayer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        for block in out.chunks_mut(64) {
            player.render_add(block);
        }
        out
    }

    /// The strength of `hz` in `sound`.
    fn strength(sound: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0.0_f64, 0.0_f64);
        for (at, sample) in sound.iter().enumerate() {
            let turn = f64::from(hz / RATE) * at as f64 * std::f64::consts::TAU;
            re += f64::from(*sample) * turn.cos();
            im += f64::from(*sample) * turn.sin();
        }
        (re.hypot(im) / sound.len() as f64) as f32
    }

    #[test]
    fn the_pitch_wheel_bends_sounding_and_new_notes_two_semitones() {
        for instrument in [
            Instrument::Subtractive(justice_core::SubtractiveSettings::default()),
            Instrument::Piano(justice_core::PianoSettings::default()),
        ] {
            let (a, b) = (440.0, 440.0 * 2.0_f32.powf(2.0 / 12.0));
            let mut player = player(instrument);
            player.note_on(NoteId::new(1), 69, 100);
            let straight = play(&mut player, 9_600);
            assert!(strength(&straight, a) > 4.0 * strength(&straight, b));
            player.control(Control::PitchBend, 1.0);
            let bent = play(&mut player, 9_600);
            assert!(strength(&bent, b) > 4.0 * strength(&bent, a));
            player.reset();
            player.note_on(NoteId::new(2), 69, 100);
            let new = play(&mut player, 9_600);
            assert!(strength(&new, b) > 4.0 * strength(&new, a));
            player.control(Control::PitchBend, 0.0);
            let back = play(&mut player, 9_600);
            assert!(strength(&back, a) > 4.0 * strength(&back, b));
        }
    }

    #[test]
    fn the_pedal_holds_notes_until_it_lifts() {
        let mut player = player(Instrument::Subtractive(
            justice_core::SubtractiveSettings::default(),
        ));
        let (one, two) = (NoteId::new(1), NoteId::new(2));
        player.control(Control::SUSTAIN, 1.0);
        player.note_on(one, 60, 100);
        player.note_off(one);
        player.note_on(two, 64, 100);
        play(&mut player, 64);
        assert!(player.is_held(one));
        player.control(Control::SUSTAIN, 0.0);
        assert!(!player.is_held(one));
        assert!(player.is_held(two), "its key is still down");
        // Struck again while the pedal held it, a note belongs to its key again.
        player.control(Control::SUSTAIN, 1.0);
        player.note_off(two);
        player.note_on(two, 64, 100);
        player.control(Control::SUSTAIN, 0.0);
        assert!(player.is_held(two));
    }

    #[test]
    fn expression_down_is_silent_and_controls_at_rest_change_nothing() {
        let synth = || {
            player(Instrument::Subtractive(
                justice_core::SubtractiveSettings::default(),
            ))
        };
        let (mut plain, mut moved) = (synth(), synth());
        for control in [
            Control::PitchBend,
            Control::MOD_WHEEL,
            Control::EXPRESSION,
            Control::SUSTAIN,
        ] {
            moved.control(control, control.rest());
        }
        plain.note_on(NoteId::new(1), 60, 100);
        moved.note_on(NoteId::new(1), 60, 100);
        assert_eq!(play(&mut plain, 4_800), play(&mut moved, 4_800));
        moved.control(Control::EXPRESSION, 0.0);
        play(&mut moved, 9_600);
        assert!(play(&mut moved, 480).iter().all(|s| s.abs() < 1e-4));
    }
}
