//! The serializable project model.
//!
//! The model is intentionally plain data: no audio state, no UI state, no file handles.
//! It is validated by [`crate::validation`] before it reaches the engine or is written to disk.

use crate::ids::{ClipId, DeviceId, EffectId, NoteId, TrackId};
use crate::swing::Swing;
use crate::time::{SampleRate, TICKS_PER_QUARTER, Tempo, TimeSignature};
use justice_i18n::msg;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The kind of content a track carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// A track with a built-in or hosted instrument.
    #[default]
    Instrument,
    /// A track that plays audio clips.
    Audio,
    /// A track that receives audio from other tracks.
    Bus,
    /// A track its members play through on their way to the master ([`crate::groups`]).
    Group,
}

/// The waveform produced by an oscillator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Waveform {
    /// Sine wave.
    Sine,
    /// Sawtooth wave with polyBLEP anti-aliasing.
    #[default]
    Saw,
    /// Square wave with polyBLEP anti-aliasing.
    Square,
    /// Triangle wave.
    Triangle,
}

/// The response of a filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    /// Low-pass.
    #[default]
    LowPass,
    /// Band-pass.
    BandPass,
    /// High-pass.
    HighPass,
}

/// ADSR envelope settings in milliseconds and normalized sustain.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvelopeSettings {
    /// Attack time in milliseconds.
    pub attack_ms: f32,
    /// Decay time in milliseconds.
    pub decay_ms: f32,
    /// Sustain level, 0.0..=1.0.
    pub sustain: f32,
    /// Release time in milliseconds.
    pub release_ms: f32,
}

impl Default for EnvelopeSettings {
    fn default() -> Self {
        Self {
            attack_ms: 5.0,
            decay_ms: 180.0,
            sustain: 0.7,
            release_ms: 250.0,
        }
    }
}

/// Oscillator settings for the built-in subtractive synth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OscillatorSettings {
    /// Waveform.
    pub waveform: Waveform,
    /// Octave transpose, -4..=4.
    pub octave: i8,
    /// Detune in cents, -100..=100.
    pub detune_cents: f32,
    /// Pulse width for the square wave, 0.05..=0.95.
    pub pulse_width: f32,
}

impl Default for OscillatorSettings {
    fn default() -> Self {
        Self {
            waveform: Waveform::Saw,
            octave: 0,
            detune_cents: 0.0,
            pulse_width: 0.5,
        }
    }
}

/// Filter settings for the built-in subtractive synth.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterSettings {
    /// Filter response.
    pub kind: FilterKind,
    /// Cutoff frequency in hertz.
    pub cutoff_hz: f32,
    /// Resonance, 0.1..=10.0.
    pub resonance: f32,
    /// Filter-envelope amount, -1.0..=1.0.
    pub env_amount: f32,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            kind: FilterKind::LowPass,
            cutoff_hz: 1_800.0,
            resonance: 0.2,
            env_amount: 0.35,
        }
    }
}

/// Parameters of the built-in subtractive synthesizer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtractiveSettings {
    /// Oscillator.
    pub oscillator: OscillatorSettings,
    /// Filter.
    pub filter: FilterSettings,
    /// Amplitude envelope.
    pub amp_envelope: EnvelopeSettings,
    /// Filter envelope.
    pub filter_envelope: EnvelopeSettings,
    /// Output gain in decibels.
    pub gain_db: f32,
    /// Maximum number of simultaneous voices, 1..=64.
    pub polyphony: u8,
}

impl Default for SubtractiveSettings {
    fn default() -> Self {
        Self {
            oscillator: OscillatorSettings::default(),
            filter: FilterSettings::default(),
            amp_envelope: EnvelopeSettings::default(),
            filter_envelope: EnvelopeSettings {
                attack_ms: 5.0,
                decay_ms: 250.0,
                sustain: 0.2,
                release_ms: 300.0,
            },
            gain_db: -6.0,
            polyphony: 16,
        }
    }
}

/// A built-in drum sound, synthesized: no sample needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrumSound {
    /// Bass drum: a falling sine with a click.
    Kick,
    /// Snare: a short tone under noise.
    Snare,
    /// Hand clap: a few bursts of band-passed noise.
    Clap,
    /// Closed hi-hat: short and metallic. Chokes an open hat.
    ClosedHat,
    /// Open hi-hat: metallic, ringing.
    OpenHat,
    /// Low tom.
    LowTom,
    /// High tom.
    HighTom,
    /// Rim shot: a short, high knock.
    Rim,
}

impl DrumSound {
    /// Every sound, in the order of the default kit.
    pub const ALL: [Self; 8] = [
        Self::Kick,
        Self::Snare,
        Self::Clap,
        Self::ClosedHat,
        Self::OpenHat,
        Self::LowTom,
        Self::HighTom,
        Self::Rim,
    ];

    /// Display name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Kick => msg("Kick"),
            Self::Snare => msg("Snare"),
            Self::Clap => msg("Clap"),
            Self::ClosedHat => msg("Closed Hat"),
            Self::OpenHat => msg("Open Hat"),
            Self::LowTom => msg("Low Tom"),
            Self::HighTom => msg("High Tom"),
            Self::Rim => msg("Rim"),
        }
    }

    /// The General MIDI drum note that plays it, so patterns from other software map.
    #[must_use]
    pub const fn pitch(self) -> u8 {
        match self {
            Self::Kick => 36,
            Self::Rim => 37,
            Self::Snare => 38,
            Self::Clap => 39,
            Self::ClosedHat => 42,
            Self::LowTom => 45,
            Self::OpenHat => 46,
            Self::HighTom => 50,
        }
    }
}

/// One pad of a drum machine: a note that triggers a sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrumPad {
    /// Display name.
    pub name: String,
    /// The MIDI note that triggers it; unique within the kit.
    pub pitch: u8,
    /// The built-in sound, played when there is no sample.
    pub sound: DrumSound,
    /// An audio file played instead of the built-in sound: absolute, or relative to the
    /// project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<String>,
    /// Level in decibels, -60..=12.
    pub level_db: f32,
    /// Tuning in semitones, -24..=24.
    pub tune: f32,
    /// Length, as a factor of the sound's natural decay, 0.1..=4.
    pub decay: f32,
    /// Position in the stereo field, -1 (left)..=1 (right); 0 is the centre.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pan: f32,
    /// Silent: its hits are not played.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute: bool,
    /// Soloed within the kit: while any pad is, only those pads play.
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    /// Choke group, 1..=[`CHOKE_GROUPS`]: a hit silences the other pads of its group (a
    /// closed hat over an open one). See [`DrumSettings::chokes_by_group`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choke: Option<u8>,
}

/// The number of choke groups a kit has.
pub const CHOKE_GROUPS: u8 = 8;

impl DrumPad {
    /// A pad playing a built-in sound on its General MIDI note.
    #[must_use]
    pub fn new(sound: DrumSound) -> Self {
        Self {
            name: sound.name().to_owned(),
            pitch: sound.pitch(),
            sound,
            sample: None,
            level_db: 0.0,
            tune: 0.0,
            decay: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            choke: None,
        }
    }

    /// Puts the values a damaged document may hold back in range: what repair keeps.
    pub fn mend(&mut self) {
        self.pan = if self.pan.is_finite() {
            self.pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.choke = self
            .choke
            .filter(|group| (1..=CHOKE_GROUPS).contains(group));
    }
}

/// The most pads a drum machine has.
pub const MAX_DRUM_PADS: usize = 16;

/// Parameters of the built-in drum machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrumSettings {
    /// Pads, top to bottom in the step grid; 1..=16, each on its own note.
    pub pads: Vec<DrumPad>,
    /// Pads choke by their groups alone, even with none in a group. False in a kit made
    /// before there were groups; see [`DrumSettings::chokes_by_group`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub choke_groups: bool,
}

impl Default for DrumSettings {
    /// The factory kit: its two hats share choke group 1. Only new kits: an older kit has
    /// no groups, and keeps the closed hat choking the open one.
    fn default() -> Self {
        Self {
            pads: DrumSound::ALL
                .into_iter()
                .map(|sound| DrumPad {
                    choke: matches!(sound, DrumSound::ClosedHat | DrumSound::OpenHat).then_some(1),
                    ..DrumPad::new(sound)
                })
                .collect(),
            choke_groups: true,
        }
    }
}

impl DrumSettings {
    /// The pad a note triggers.
    #[must_use]
    pub fn pad_for(&self, pitch: u8) -> Option<usize> {
        self.pads.iter().position(|pad| pad.pitch == pitch)
    }

    /// Whether the kit chokes by its groups. A kit made before there were groups chokes as it
    /// always did, a closed hat over open hats, until a group is chosen in it.
    #[must_use]
    pub fn chokes_by_group(&self) -> bool {
        self.choke_groups || self.pads.iter().any(|pad| pad.choke.is_some())
    }

    /// Puts a pad in a choke group, or in none. An older kit's hats, which choke without a
    /// group, are put in group 1 first: choosing one pad's group leaves the others as heard.
    pub fn set_choke(&mut self, pad: usize, group: Option<u8>) {
        if !self.chokes_by_group() {
            for hat in &mut self.pads {
                if matches!(hat.sound, DrumSound::ClosedHat | DrumSound::OpenHat) {
                    hat.choke = Some(1);
                }
            }
        }
        self.choke_groups = true;
        if let Some(pad) = self.pads.get_mut(pad) {
            pad.choke = group;
            pad.mend();
        }
    }

    /// Whether a pad's hits are heard: not muted, and soloed if any pad is.
    #[must_use]
    pub fn audible(&self, index: usize) -> bool {
        let soloing = self.pads.iter().any(|pad| pad.solo);
        self.pads
            .get(index)
            .is_some_and(|pad| !pad.mute && (!soloing || pad.solo))
    }

    /// Puts every pad's values back in range (see [`DrumPad::mend`]).
    pub fn mend(&mut self) {
        for pad in &mut self.pads {
            pad.mend();
        }
    }
}

/// Parameters of the built-in sampler: one sample, played at the pitch of each note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplerSettings {
    /// The audio file: absolute, or relative to the project folder (`samples/…`).
    pub sample: String,
    /// The note that plays the sample at its own pitch.
    pub root: u8,
    /// Fine tuning in semitones, -24..=24.
    pub tune: f32,
    /// Output gain in decibels, -60..=12.
    pub gain_db: f32,
    /// Fade-in at each note, in milliseconds, 0..=20000.
    pub attack_ms: f32,
    /// Fade-out after each note ends, in milliseconds, 0..=20000.
    pub release_ms: f32,
    /// Where each note starts in the sample, as a fraction of its length, 0..=1.
    #[serde(default)]
    pub start: f32,
    /// Where each note stops in the sample, as a fraction of its length; after `start`.
    #[serde(default = "full_length")]
    pub end: f32,
    /// The lowest note that plays the sample (not in slice mode).
    #[serde(default, skip_serializing_if = "is_lowest_key")]
    pub low_key: u8,
    /// The highest note that plays the sample (not in slice mode); at least `low_key`.
    #[serde(default = "highest_key", skip_serializing_if = "is_highest_key")]
    pub high_key: u8,
    /// Slice mode: the sample is cut at `slices`, and [`Self::first_slice_key`] and the keys
    /// up from it each play one slice, at its own pitch, to the next marker.
    #[serde(default, skip_serializing_if = "is_false")]
    pub slice: bool,
    /// The key the first slice plays on, at most [`MAX_FIRST_SLICE_KEY`]: set when the sample
    /// is first sliced. Without it the sample was sliced when that was always C3, and its
    /// notes go on playing the slices they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice_key: Option<u8>,
    /// Where the slices start, as fractions of the sample's length: rising, at most
    /// [`MAX_SLICES`]. The last slice ends at `end`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slices: Vec<f32>,
    /// How the slices were made: at transients or in equal parts.
    #[serde(default, skip_serializing_if = "SliceBy::is_transients")]
    pub slice_by: SliceBy,
    /// How readily a rise in level counts as a transient, 0..=1.
    #[serde(default = "half", skip_serializing_if = "is_half")]
    pub slice_sensitivity: f32,
    /// How many equal slices, 2..=[`MAX_SLICES`].
    #[serde(default = "eight", skip_serializing_if = "is_eight")]
    pub slice_count: u8,
}

/// The most slices a sampler holds (C4 up to D#9).
pub const MAX_SLICES: usize = 64;

/// The key slice 0 plays on when a sample is sliced: C4, where the computer keyboard starts.
pub const FIRST_SLICE_KEY: u8 = 60;

/// The highest key slice 0 may play on, so that every slice has a key.
pub const MAX_FIRST_SLICE_KEY: u8 = 128 - MAX_SLICES as u8;

/// The key slice 0 played on before [`SamplerSettings::slice_key`]: C3.
const OLD_SLICE_KEY: u8 = 48;

/// How a sampler's slices are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SliceBy {
    /// Where the level jumps (hits, notes).
    #[default]
    Transients,
    /// In equal parts.
    Equal,
}

impl SliceBy {
    fn is_transients(&self) -> bool {
        *self == Self::Transients
    }
}

fn full_length() -> f32 {
    1.0
}

fn is_lowest_key(value: &u8) -> bool {
    *value == 0
}

fn highest_key() -> u8 {
    127
}

fn is_highest_key(value: &u8) -> bool {
    *value == 127
}

fn half() -> f32 {
    0.5
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_half(value: &f32) -> bool {
    (*value - 0.5).abs() < f32::EPSILON
}

fn eight() -> u8 {
    8
}

fn is_eight(value: &u8) -> bool {
    *value == 8
}

impl SamplerSettings {
    /// A sampler playing `sample` at its own pitch on middle C.
    #[must_use]
    pub fn new(sample: impl Into<String>) -> Self {
        Self {
            sample: sample.into(),
            root: 60,
            tune: 0.0,
            gain_db: 0.0,
            attack_ms: 0.0,
            release_ms: 80.0,
            start: 0.0,
            end: 1.0,
            low_key: 0,
            high_key: 127,
            slice: false,
            slice_key: None,
            slices: Vec::new(),
            slice_by: SliceBy::Transients,
            slice_sensitivity: 0.5,
            slice_count: 8,
        }
    }

    /// The key slice 0 plays on.
    #[must_use]
    pub fn first_slice_key(&self) -> u8 {
        self.slice_key.unwrap_or(OLD_SLICE_KEY)
    }

    /// Slice `index`'s span, as fractions of the sample: from its marker to the next (the
    /// last to `end`). `None` past the last slice.
    #[must_use]
    pub fn slice_span(&self, index: usize) -> Option<(f32, f32)> {
        let start = *self.slices.get(index)?;
        let end = self.slices.get(index + 1).copied().unwrap_or(self.end);
        Some((start, end.max(start)))
    }
}

/// Parameters of the built-in piano.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PianoSettings {
    /// Brightness, -1 (mellow)..=1 (bright).
    pub tone: f32,
    /// How long notes ring, as a factor of a real piano's, 0.2..=3.
    pub decay: f32,
    /// How fast the dampers stop a released note, in milliseconds, 20..=2000.
    pub release_ms: f32,
    /// Output gain in decibels, -60..=12.
    pub gain_db: f32,
}

impl Default for PianoSettings {
    fn default() -> Self {
        Self {
            tone: 0.0,
            decay: 1.0,
            release_ms: 180.0,
            gain_db: 0.0,
        }
    }
}

/// A built-in or hosted instrument.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Instrument {
    /// The built-in subtractive synthesizer.
    Subtractive(SubtractiveSettings),
    /// The built-in drum machine.
    Drums(DrumSettings),
    /// The built-in sampler.
    Sampler(SamplerSettings),
    /// The built-in piano.
    Piano(PianoSettings),
    /// A third-party plugin.
    Plugin(PluginDevice),
}

/// The plugin formats Justice hosts.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginFormat {
    /// CLAP (`.clap` bundles).
    #[default]
    Clap,
    /// VST3 (`.vst3` bundles).
    Vst3,
    /// VST2 (`.so` libraries).
    Vst2,
}

impl PluginFormat {
    /// How the format is written ("CLAP", "VST3", "VST2").
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clap => msg("CLAP"),
            Self::Vst3 => msg("VST3"),
            Self::Vst2 => msg("VST2"),
        }
    }
}

/// A third-party plugin in a device chain: which plugin, and its saved state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginDevice {
    /// The plugin format.
    #[serde(default)]
    pub format: PluginFormat,
    /// The plugin's own identifier ("org.surge-synth-team.surge-xt").
    pub plugin_id: String,
    /// Its name, to show when the plugin is not installed.
    pub name: String,
    /// Its vendor, for display.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor: String,
    /// The plugin's own state (its parameters and anything else it saves), base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The track it hears at its sidechain input, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidechain: Option<TrackId>,
}

impl PluginDevice {
    /// A plugin with its default state.
    #[must_use]
    pub fn new(plugin_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            format: PluginFormat::Clap,
            plugin_id: plugin_id.into(),
            name: name.into(),
            vendor: String::new(),
            state: None,
            sidechain: None,
        }
    }
}

/// An audio effect in a track's device chain, after the instrument.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    /// Effect identifier, unique in the project.
    pub id: EffectId,
    /// Off: the signal passes through unchanged.
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// The effect and its settings.
    pub kind: EffectKind,
}

const fn enabled() -> bool {
    true
}

impl Effect {
    /// A new, enabled effect with default settings.
    #[must_use]
    pub fn new(id: EffectId, kind: EffectKind) -> Self {
        Self {
            id,
            enabled: true,
            kind,
        }
    }
}

/// A built-in effect and its settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EffectKind {
    /// Eight-band equaliser.
    Eq(EqSettings),
    /// Compressor.
    Compressor(CompressorSettings),
    /// Echo.
    Delay(DelaySettings),
    /// Reverb.
    Reverb(ReverbSettings),
    /// Resonant filter.
    Filter(FilterEffectSettings),
    /// Saturation.
    Saturation(SaturationSettings),
    /// Chorus.
    Chorus(ChorusSettings),
    /// A third-party plugin.
    Plugin(PluginDevice),
}

impl EffectKind {
    /// The effect's name ("Reverb", or the plugin's).
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Plugin(plugin) => &plugin.name,
            _ => self.built_in_name().unwrap_or_default(),
        }
    }

    /// A built-in effect's name, which can be translated; a plugin's cannot.
    #[must_use]
    pub const fn built_in_name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Eq(_) => msg("EQ"),
            Self::Compressor(_) => msg("Compressor"),
            Self::Delay(_) => msg("Delay"),
            Self::Reverb(_) => msg("Reverb"),
            Self::Filter(_) => msg("Filter"),
            Self::Saturation(_) => msg("Saturation"),
            Self::Chorus(_) => msg("Chorus"),
            Self::Plugin(_) => return None,
        })
    }
}

/// A bell of the equaliser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EqBell {
    /// Gain, dB, -18..=18.
    pub gain_db: f32,
    /// Frequency, Hz, 20..=20000.
    pub hz: f32,
    /// Width (Q), 0.3..=8.
    pub q: f32,
}

impl EqBell {
    const fn flat(hz: f32) -> Self {
        Self {
            gain_db: 0.0,
            hz,
            q: 1.0,
        }
    }
}

/// The equaliser's bands, by rising frequency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqBand {
    LowCut,
    Low,
    Bell1,
    Bell2,
    #[default]
    Mid,
    Bell3,
    High,
    HighCut,
}

/// Eight-band equaliser: a low cut, a low shelf, four bells (the mid and `bells`), a high
/// shelf and a high cut.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EqSettings {
    /// Low shelf gain, dB, -18..=18.
    pub low_gain_db: f32,
    /// Low shelf frequency, Hz, 30..=1000.
    pub low_hz: f32,
    /// Peak gain, dB, -18..=18.
    pub mid_gain_db: f32,
    /// Peak frequency, Hz, 100..=10000.
    pub mid_hz: f32,
    /// Peak width (Q), 0.3..=8.
    pub mid_q: f32,
    /// High shelf gain, dB, -18..=18.
    pub high_gain_db: f32,
    /// High shelf frequency, Hz, 1000..=18000.
    pub high_hz: f32,
    /// Low cut (24 dB per octave), Hz, 20..=2000; at 20 it is off.
    pub low_cut_hz: f32,
    /// High cut (24 dB per octave), Hz, 1000..=20000; at 20000 it is off.
    pub high_cut_hz: f32,
    /// The bells beside the mid one.
    pub bells: [EqBell; 3],
    /// The bands switched off, in order: they keep their settings and are not heard.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<EqBand>,
}

impl EqSettings {
    /// The low cut's frequency when it is off, and the high cut's.
    pub const LOW_CUT_OFF: f32 = 20.0;
    pub const HIGH_CUT_OFF: f32 = 20_000.0;

    /// Whether a band is switched on.
    #[must_use]
    pub fn is_on(&self, band: EqBand) -> bool {
        !self.off.contains(&band)
    }

    /// Switches a band on or off; its settings stay.
    pub fn switch(&mut self, band: EqBand, on: bool) {
        self.off.retain(|other| *other != band);
        if !on {
            self.off.push(band);
            self.off.sort_unstable();
        }
    }
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            low_gain_db: 0.0,
            low_hz: 120.0,
            mid_gain_db: 0.0,
            mid_hz: 1_000.0,
            mid_q: 1.0,
            high_gain_db: 0.0,
            high_hz: 6_000.0,
            low_cut_hz: Self::LOW_CUT_OFF,
            high_cut_hz: Self::HIGH_CUT_OFF,
            bells: [
                EqBell::flat(250.0),
                EqBell::flat(500.0),
                EqBell::flat(2_500.0),
            ],
            off: Vec::new(),
        }
    }
}

/// Compressor, both channels linked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CompressorSettings {
    /// Level above which it compresses, dB, -60..=0.
    pub threshold_db: f32,
    /// Ratio, 1..=20.
    pub ratio: f32,
    /// Attack, ms, 0.1..=200.
    pub attack_ms: f32,
    /// Release, ms, 5..=2000.
    pub release_ms: f32,
    /// Gain after compressing, dB, 0..=24.
    pub makeup_db: f32,
    /// The track whose sound turns this one down (a kick under a bass), taken after its
    /// effects and before its volume; `None`: the track's own sound. A track that is gone
    /// counts as `None`. Left out of files when `None`, so they read as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidechain: Option<TrackId>,
}

impl Default for CompressorSettings {
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            makeup_db: 0.0,
            sidechain: None,
        }
    }
}

/// Echo with feedback.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DelaySettings {
    /// Time between echoes, ms, 1..=2000.
    pub time_ms: f32,
    /// How much of each echo returns, 0..=0.95.
    pub feedback: f32,
    /// Echoes in the output, 0..=1.
    pub mix: f32,
    /// Echoes alternate between left and right.
    pub ping_pong: bool,
}

impl Default for DelaySettings {
    fn default() -> Self {
        Self {
            time_ms: 375.0,
            feedback: 0.35,
            mix: 0.25,
            ping_pong: false,
        }
    }
}

/// A resonant filter on the track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FilterEffectSettings {
    /// Low-, band- or high-pass.
    pub kind: FilterKind,
    /// Cutoff, Hz, 20..=20000.
    pub cutoff_hz: f32,
    /// Resonance (Q), 0.5..=12.
    pub resonance: f32,
    /// Filtered signal in the output, 0..=1.
    pub mix: f32,
}

impl Default for FilterEffectSettings {
    fn default() -> Self {
        Self {
            kind: FilterKind::LowPass,
            cutoff_hz: 2_000.0,
            resonance: 0.707,
            mix: 1.0,
        }
    }
}

/// Saturation: a warm tanh curve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SaturationSettings {
    /// Gain into the curve, dB, 0..=36.
    pub drive_db: f32,
    /// Level after it, dB, -24..=12.
    pub output_db: f32,
    /// Saturated signal in the output, 0..=1.
    pub mix: f32,
}

impl Default for SaturationSettings {
    fn default() -> Self {
        Self {
            drive_db: 6.0,
            output_db: 0.0,
            mix: 1.0,
        }
    }
}

/// Chorus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ChorusSettings {
    /// Sweep rate, Hz, 0.05..=5.
    pub rate_hz: f32,
    /// Sweep depth, 0..=1.
    pub depth: f32,
    /// Chorus in the output, 0..=1.
    pub mix: f32,
}

impl Default for ChorusSettings {
    fn default() -> Self {
        Self {
            rate_hz: 0.8,
            depth: 0.5,
            mix: 0.5,
        }
    }
}

/// Reverb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReverbSettings {
    /// Room size, 0..=1.
    pub size: f32,
    /// High-frequency damping, 0..=1.
    pub damping: f32,
    /// Silence before the reverb, ms, 0..=200.
    pub predelay_ms: f32,
    /// Reverb in the output, 0..=1.
    pub mix: f32,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self {
            size: 0.6,
            damping: 0.4,
            predelay_ms: 10.0,
            mix: 0.25,
        }
    }
}

impl Instrument {
    /// The drum machine's settings, if this is one.
    #[must_use]
    pub const fn drums(&self) -> Option<&DrumSettings> {
        match self {
            Self::Drums(drums) => Some(drums),
            Self::Subtractive(_) | Self::Sampler(_) | Self::Piano(_) | Self::Plugin(_) => None,
        }
    }

    /// The plugin, if this is one.
    #[must_use]
    pub const fn plugin(&self) -> Option<&PluginDevice> {
        match self {
            Self::Plugin(plugin) => Some(plugin),
            _ => None,
        }
    }
}

impl Default for Instrument {
    fn default() -> Self {
        Self::Subtractive(SubtractiveSettings::default())
    }
}

/// A MIDI note inside a clip. Times are relative to the clip start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// Unique note identifier.
    pub id: NoteId,
    /// MIDI pitch, 0..=127.
    pub pitch: u8,
    /// MIDI velocity, 1..=127.
    pub velocity: u8,
    /// Start in ticks, relative to the clip.
    pub start_tick: u64,
    /// Duration in ticks.
    pub duration_ticks: u64,
    /// Kept, but not played.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    /// How likely it plays on a pass, in percent: 100 always (a drum step's probability).
    #[serde(default = "always", skip_serializing_if = "is_always")]
    pub chance: u8,
    /// How many even hits it plays in its length: 1 is a plain note (a drum step's ratchet).
    #[serde(default = "once", skip_serializing_if = "is_once")]
    pub ratchet: u8,
    /// Ticks it plays early (negative) or late, off its place on the grid (a drum step's
    /// nudge). The grid still shows it on its step.
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub offset: i32,
}

/// The most hits a ratchet can play.
pub const MAX_RATCHET: u8 = 16;
/// The furthest a note can be nudged off its place, in ticks: a 16th.
pub const MAX_NOTE_OFFSET: i32 = 240;

const fn always() -> u8 {
    100
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_always(chance: &u8) -> bool {
    *chance == 100
}

const fn once() -> u8 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_once(ratchet: &u8) -> bool {
    *ratchet == 1
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

impl Note {
    /// Creates a note.
    #[must_use]
    pub const fn new(
        id: NoteId,
        pitch: u8,
        velocity: u8,
        start_tick: u64,
        duration_ticks: u64,
    ) -> Self {
        Self {
            id,
            pitch,
            velocity,
            start_tick,
            duration_ticks,
            muted: false,
            chance: 100,
            ratchet: 1,
            offset: 0,
        }
    }
}

/// A MIDI clip in the arrangement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiClip {
    /// Unique clip identifier.
    pub id: ClipId,
    /// Display name.
    pub name: String,
    /// Start in the arrangement, in ticks.
    pub start_tick: u64,
    /// Length in ticks.
    pub length_ticks: u64,
    /// Notes, relative to the clip start.
    ///
    /// Shared: cloning a project (for undo, the UI or the engine) copies a pointer, not the
    /// notes. Edit through [`Arc::make_mut`], which copies only this clip's notes, and only if
    /// a snapshot still holds them.
    pub notes: Arc<Vec<Note>>,
    /// Silent: kept in the arrangement, greyed, but not played.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    /// Swing at playback ([`crate::swing`]); the notes stay on the grid.
    #[serde(default, skip_serializing_if = "Swing::is_default")]
    pub swing: Swing,
    /// Pitch bend and controllers, a lane each ([`crate::controls`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<crate::controls::ControlLane>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

impl MidiClip {
    /// Creates an empty MIDI clip.
    #[must_use]
    pub fn new(id: ClipId, name: impl Into<String>, start_tick: u64, length_ticks: u64) -> Self {
        Self {
            id,
            name: name.into(),
            start_tick,
            length_ticks,
            notes: Arc::default(),
            muted: false,
            swing: Swing::default(),
            controls: Vec::new(),
        }
    }
}

/// An audio clip in the arrangement.
///
/// Audio clips are reserved in the schema but not rendered in the first vertical slice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioClip {
    /// Unique clip identifier.
    pub id: ClipId,
    /// Display name.
    pub name: String,
    /// Start in the arrangement, in ticks.
    pub start_tick: u64,
    /// Length in ticks.
    pub length_ticks: u64,
    /// The audio file: relative to the project folder (inside `samples/` or `renders/`), or
    /// absolute for a file linked where it is (a project not saved to a folder yet).
    pub source: String,
    /// Offset into the source file, in frames.
    pub offset_frames: u64,
    /// Clip gain in decibels.
    pub gain_db: f32,
    /// Fade-in time in milliseconds.
    pub fade_in_ms: f32,
    /// Fade-out time in milliseconds.
    pub fade_out_ms: f32,
    /// The volume line drawn over the clip: points in time order, each from the clip's
    /// start. Between two points the level moves in a straight line (in amplitude); before
    /// the first and after the last it holds. None: the line is flat at `gain_db`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gain_points: Vec<GainPoint>,
    /// Pitch shift in semitones; the clip's timing stays.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pitch_semitones: f32,
    /// How many times longer than the file the clip plays it (2: half speed); the pitch
    /// stays. 1 plays it as recorded.
    #[serde(default = "unit_stretch", skip_serializing_if = "is_unit_stretch")]
    pub stretch: f64,
    /// A tempo change stretches it, so it keeps its place among the beats; otherwise it keeps
    /// its speed, and its length in seconds. Recordings follow, files dropped in do not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub follow_tempo: bool,
    /// Silent: kept in the arrangement, greyed, but not played.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted: bool,
    /// Recordings of the same passage, for comping; empty for a plain clip. With takes,
    /// `source` and `offset_frames` mirror the take the comp starts with
    /// ([`AudioClip::sync_from_comp`] keeps them so).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub takes: Vec<AudioTake>,
    /// Which take plays when: segments in time order, the first from the clip's start.
    /// Empty without takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comp: Vec<CompSegment>,
    /// How it crosses from the clip that ends where it starts: that clip's file plays on under
    /// this one's start, fading out as this one fades in. None by default.
    #[serde(default, skip_serializing_if = "Crossfade::is_none")]
    pub crossfade: Crossfade,
    /// Plays its file backwards: `offset_frames` (and each take's) is then the frame it plays
    /// at its start, and it reads one earlier each frame after, so trimming, cutting and
    /// resizing work as on any clip. Its fades, volume line and crossfade stay in clip time.
    /// [`AudioClip::set_reversed`] turns it around in place. The file is not changed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reversed: bool,
}

/// The crossfade from the clip before into an audio clip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crossfade {
    /// Its length in milliseconds; 0 is none (the clip before stops where this one starts).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ms: f32,
    /// Its shape.
    #[serde(default, skip_serializing_if = "FadeCurve::is_default")]
    pub curve: FadeCurve,
}

impl Crossfade {
    /// Whether there is none: what a song saved without crossfades reads as.
    #[must_use]
    pub fn is_none(&self) -> bool {
        self.ms == 0.0 && self.curve == FadeCurve::EqualPower
    }
}

/// The shape of a crossfade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeCurve {
    /// Sine in, cosine out: the loudness stays even between different material (the
    /// default); the same material on both sides gets up to 3 dB louder in the middle.
    #[default]
    EqualPower,
    /// Straight lines: the level stays even when both sides are the same material; between
    /// different material it dips in the middle.
    Linear,
}

impl FadeCurve {
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn is_default(&self) -> bool {
        *self == Self::EqualPower
    }
}

/// One take of a clip: where its recording lines up with the clip's start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioTake {
    /// Display name ("Take 2").
    pub name: String,
    /// Its audio file, as [`AudioClip::source`].
    pub source: String,
    /// Frames into the file at the clip's start.
    pub offset_frames: u64,
    /// Silence before its audio begins, in frames from the clip's start: a take whose
    /// recording began after the clip's start (a first loop pass begun mid-loop).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub delay_frames: u64,
    /// Its own stretch, times the clip's ([`AudioClip::take_stretch`]): a take recorded over
    /// a clip already stretched ×2 has 0.5, and plays as recorded until the tempo changes.
    #[serde(default = "unit_stretch", skip_serializing_if = "is_unit_stretch")]
    pub stretch: f64,
}

impl AudioTake {
    /// A take of `source` whose file frame at the clip's start is `at` (negative: its
    /// recording begins that many frames after the clip's start).
    #[must_use]
    pub fn at(name: impl Into<String>, source: impl Into<String>, at: i64) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            offset_frames: at.max(0) as u64,
            delay_frames: (-at).max(0) as u64,
            stretch: 1.0,
        }
    }

    /// Its file frame at the clip's start, negative when it begins later.
    #[must_use]
    pub fn frame_at_start(&self) -> i64 {
        self.offset_frames as i64 - self.delay_frames as i64
    }
}

/// A stretch of a comped clip played from one take: from `from_tick` (from the clip's
/// start) to the next segment, or the clip's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompSegment {
    /// Where it starts, ticks from the clip's start.
    pub from_tick: u64,
    /// The take, by index in [`AudioClip::takes`].
    pub take: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// The shortest and longest an audio clip can stretch its file.
pub const STRETCH_RANGE: (f64, f64) = (0.25, 4.0);
/// The furthest an audio clip can shift its pitch, in semitones either way.
pub const PITCH_RANGE_SEMITONES: f32 = 24.0;

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

const fn unit_stretch() -> f64 {
    1.0
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_unit_stretch(value: &f64) -> bool {
    *value == 1.0
}

impl Project {
    /// Every sample path the project stores (audio clips, samplers, drum pads), once each.
    #[must_use]
    pub fn sample_sources(&self) -> Vec<String> {
        let mut sources: Vec<String> = Vec::new();
        let mut add = |source: &str| {
            // An empty sampler has no file yet.
            if !source.is_empty() && !sources.iter().any(|kept| kept == source) {
                sources.push(source.to_owned());
            }
        };
        for track in &self.tracks {
            for clip in &track.clips {
                if let Clip::Audio(audio) = clip {
                    add(&audio.source);
                    for take in &audio.takes {
                        add(&take.source);
                    }
                }
            }
            match &track.instrument {
                Some(Instrument::Sampler(sampler)) => add(&sampler.sample),
                Some(Instrument::Drums(drums)) => {
                    for sample in drums.pads.iter().filter_map(|pad| pad.sample.as_deref()) {
                        add(sample);
                    }
                }
                _ => {}
            }
        }
        sources
    }

    /// Changes sample paths: `rename` gives the new path for an old one, or `None` to keep
    /// it. Tracks that change nothing stay shared.
    pub fn rename_samples(&mut self, rename: impl Fn(&str) -> Option<String>) {
        for track in &mut self.tracks {
            let touches = track.clips.iter().any(|clip| match clip {
                Clip::Audio(audio) => {
                    rename(&audio.source).is_some()
                        || audio
                            .takes
                            .iter()
                            .any(|take| rename(&take.source).is_some())
                }
                Clip::Midi(_) => false,
            }) || match &track.instrument {
                Some(Instrument::Sampler(sampler)) => rename(&sampler.sample).is_some(),
                Some(Instrument::Drums(drums)) => drums
                    .pads
                    .iter()
                    .filter_map(|pad| pad.sample.as_deref())
                    .any(|sample| rename(sample).is_some()),
                _ => false,
            };
            if !touches {
                continue;
            }
            let track = std::sync::Arc::make_mut(track);
            for clip in &mut track.clips {
                if let Clip::Audio(audio) = clip {
                    // Every take of a moved file goes with it.
                    for take in &mut audio.takes {
                        if let Some(new) = rename(&take.source) {
                            take.source = new;
                        }
                    }
                }
                if let Clip::Audio(audio) = clip
                    && let Some(new) = rename(&audio.source)
                {
                    audio.source = new;
                }
            }
            match &mut track.instrument {
                Some(Instrument::Sampler(sampler)) => {
                    if let Some(new) = rename(&sampler.sample) {
                        sampler.sample = new;
                    }
                }
                Some(Instrument::Drums(drums)) => {
                    for pad in &mut drums.pads {
                        if let Some(new) = pad.sample.as_deref().and_then(&rename) {
                            pad.sample = Some(new);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// A point of an audio clip's volume line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GainPoint {
    /// Ticks from the clip's start.
    pub tick: u64,
    /// Level in decibels (added to the clip's `gain_db`).
    pub db: f32,
}

/// Lowest level of a volume point, in dB: silence on the line.
pub const GAIN_POINT_FLOOR_DB: f32 = -60.0;
/// Highest level of a volume point, in dB.
pub const GAIN_POINT_CEILING_DB: f32 = 6.0;

fn db_to_amplitude(db: f32) -> f32 {
    if db <= GAIN_POINT_FLOOR_DB {
        0.0
    } else {
        10_f32.powf(db / 20.0)
    }
}

impl AudioClip {
    /// Puts the comp in order and makes `source` and `offset_frames` mirror the take it
    /// starts with. Every change to takes or the comp ends here, so they never drift:
    /// segments are sorted, on takes that exist, never two alike in a row,
    /// and the first starts at the clip's start (the newest take when there is none).
    /// Without takes the comp is cleared.
    pub fn sync_from_comp(&mut self) {
        if self.takes.is_empty() {
            self.comp.clear();
            return;
        }
        let takes = self.takes.len() as u32;
        // Segments past the clip's end are kept: lengthening it again brings them back,
        // and a clip shortened anywhere stays in step.
        let mut comp: Vec<CompSegment> = self
            .comp
            .iter()
            .copied()
            .filter(|segment| segment.take < takes)
            .collect();
        comp.sort_by_key(|segment| segment.from_tick);
        // Of segments starting together, the last set wins.
        comp.reverse();
        comp.dedup_by_key(|segment| segment.from_tick);
        comp.reverse();
        match comp.first_mut() {
            Some(first) => first.from_tick = 0,
            None => comp.push(CompSegment {
                from_tick: 0,
                take: takes - 1,
            }),
        }
        comp.dedup_by_key(|segment| segment.take);
        self.comp = comp;
        let first = &self.takes[self.comp[0].take as usize];
        self.source.clone_from(&first.source);
        self.offset_frames = first.offset_frames;
    }

    /// Whether the takes, the comp and the mirrored source agree, as
    /// [`AudioClip::sync_from_comp`] leaves them.
    #[must_use]
    pub fn takes_in_step(&self) -> bool {
        let mut synced = self.clone();
        synced.sync_from_comp();
        synced == *self
    }

    /// The take playing at `tick` (from the clip's start), if the clip has takes.
    #[must_use]
    pub fn take_at(&self, tick: u64) -> Option<usize> {
        self.comp
            .iter()
            .rev()
            .find(|segment| segment.from_tick <= tick)
            .map(|segment| segment.take as usize)
    }

    /// Plays take `take` from `from` to `to` ticks (from the clip's start), keeping the
    /// rest of the comp.
    pub fn comp_range(&mut self, from: u64, to: u64, take: usize) {
        if take >= self.takes.len() || to <= from {
            return;
        }
        // Whatever played before goes on playing around the range.
        self.sync_from_comp();
        let after = self.take_at(to).unwrap_or(take);
        self.comp
            .retain(|segment| segment.from_tick < from || segment.from_tick > to);
        self.comp.push(CompSegment {
            from_tick: from,
            take: take as u32,
        });
        if to < self.length_ticks {
            self.comp.push(CompSegment {
                from_tick: to,
                take: after as u32,
            });
        }
        self.sync_from_comp();
    }

    /// Adds a take, played over `from` to `to` ticks of the clip (all of it when `None`).
    pub fn add_take(&mut self, take: AudioTake, range: Option<(u64, u64)>) {
        if self.takes.is_empty() {
            // The clip's own audio becomes its first take, playing throughout until the
            // new one is comped in.
            self.takes.push(AudioTake {
                name: "Take 1".to_owned(),
                source: self.source.clone(),
                offset_frames: self.offset_frames,
                delay_frames: 0,
                stretch: 1.0,
            });
            self.comp = vec![CompSegment {
                from_tick: 0,
                take: 0,
            }];
        }
        self.takes.push(take);
        let index = self.takes.len() - 1;
        let (from, to) = range.unwrap_or((0, self.length_ticks));
        self.comp_range(from, to.min(self.length_ticks), index);
    }

    /// Removes take `index`: its stretches of the comp go to the take before them (else
    /// the one after), so the comp never has a hole. The last take is not removed: returns
    /// false.
    pub fn remove_take(&mut self, index: usize) -> bool {
        if index >= self.takes.len() || self.takes.len() < 2 {
            return false;
        }
        let index32 = index as u32;
        let segments = self.comp.clone();
        for (at, segment) in segments.iter().enumerate() {
            if segment.take != index32 {
                continue;
            }
            let neighbour = segments[..at]
                .iter()
                .rev()
                .chain(segments[at + 1..].iter())
                .find(|other| other.take != index32)
                .map_or(if index == 0 { 1 } else { 0 }, |other| other.take);
            self.comp[at].take = neighbour;
        }
        self.takes.remove(index);
        for segment in &mut self.comp {
            if segment.take > index32 {
                segment.take -= 1;
            }
        }
        self.sync_from_comp();
        true
    }

    /// Whether the comp plays take `index` anywhere in the clip.
    #[must_use]
    pub fn plays_take(&self, index: usize) -> bool {
        self.comp
            .iter()
            .any(|segment| segment.take as usize == index && segment.from_tick < self.length_ticks)
    }

    /// Plays take `take` for the section of the comp around `tick` (from the clip's start).
    pub fn play_take_at(&mut self, tick: u64, take: usize) {
        let from = self
            .comp
            .iter()
            .rev()
            .find(|segment| segment.from_tick <= tick)
            .map_or(0, |segment| segment.from_tick);
        let to = self
            .comp
            .iter()
            .find(|segment| segment.from_tick > tick)
            .map_or(self.length_ticks, |segment| segment.from_tick)
            .min(self.length_ticks);
        self.comp_range(from, to, take);
    }

    /// Removes the takes the clip does not play; returns how many.
    pub fn keep_playing_takes(&mut self) -> usize {
        let before = self.takes.len();
        let length = self.length_ticks;
        self.comp.retain(|segment| segment.from_tick < length);
        for index in (0..before).rev() {
            if !self.plays_take(index) {
                self.remove_take(index);
            }
        }
        before - self.takes.len()
    }

    /// A clip left with one take becomes a plain clip of its audio (unless that begins later
    /// than the clip, which only a take can).
    pub fn settle_single_take(&mut self) {
        if let [take] = self.takes.as_slice()
            && take.delay_frames == 0
        {
            let stretch = self.take_stretch(take);
            self.sync_from_comp();
            self.stretch = stretch;
            self.takes.clear();
            self.comp.clear();
        }
    }

    /// Moves where the clip starts in its audio by `ticks` (positive: later), as trimming
    /// its start or cutting it does: every take keeps its audio on the same moments and the
    /// comp keeps its times. `from` is where the clip started. A clip that follows the
    /// tempo plays its file at the tempo where it starts, so the file moves by that tempo's
    /// frames; one that keeps its speed moves by the frames between the two ticks.
    pub fn shift_start(&mut self, ticks: i64, from: u64, time: &crate::Timing) {
        let to = from as i64 + ticks;
        // Before the song's start there are no ticks to measure: the start's tempo.
        let file = if self.follow_tempo || to < 0 {
            ticks as f64 * time.frames_per_tick_at(from)
        } else {
            time.frames_between(from, to as u64)
        };
        let frames = (file / self.stretch).round() as i64;
        self.shift_start_by(ticks, frames);
    }

    /// Turns the clip around in place, as long as it is: what it played last it plays first,
    /// backwards, and the comp's order turns with it. Twice gives it back as it was.
    pub fn set_reversed(&mut self, reversed: bool, time: &crate::Timing) {
        if self.reversed == reversed {
            return;
        }
        let end = self.start_tick + self.length_ticks;
        let file = if self.follow_tempo {
            self.length_ticks as f64 * time.frames_per_tick_at(self.start_tick)
        } else {
            time.frames_between(self.start_tick, end)
        };
        // Its other end in the file: the frame it plays last now, one past it backwards.
        let span = |stretch: f64| ((file / stretch).round() as i64 - 1).max(0);
        let turn = |at: i64, stretch: f64| {
            if reversed {
                at + span(stretch)
            } else {
                at - span(stretch)
            }
        };
        self.offset_frames = turn(self.offset_frames as i64, self.stretch).max(0) as u64;
        let stretches: Vec<f64> = self
            .takes
            .iter()
            .map(|take| self.take_stretch(take))
            .collect();
        for (take, stretch) in self.takes.iter_mut().zip(stretches) {
            let at = turn(take.frame_at_start(), stretch);
            take.offset_frames = at.max(0) as u64;
            take.delay_frames = (-at).max(0) as u64;
        }
        if !self.comp.is_empty() {
            let length = self.length_ticks;
            let mut bounds: Vec<(u64, u32)> = self
                .comp
                .iter()
                .filter(|segment| segment.from_tick < length)
                .map(|segment| (segment.from_tick, segment.take))
                .collect();
            let mut turned = Vec::with_capacity(bounds.len());
            bounds.push((length, 0));
            for pair in bounds.windows(2).rev() {
                turned.push(CompSegment {
                    from_tick: length - pair[1].0,
                    take: pair[0].1,
                });
            }
            self.comp = turned;
        }
        self.reversed = reversed;
        self.sync_from_comp();
    }

    /// [`AudioClip::shift_start`] by `ticks` in the arrangement and `frames` in a file at the
    /// clip's own stretch.
    pub fn shift_start_by(&mut self, ticks: i64, frames: i64) {
        // Backwards, a later start plays an earlier frame of the file.
        let frames = if self.reversed { -frames } else { frames };
        self.offset_frames = (self.offset_frames as i64 + frames).max(0) as u64;
        for take in &mut self.takes {
            let at = take.frame_at_start() + (frames as f64 / take.stretch).round() as i64;
            take.offset_frames = at.max(0) as u64;
            take.delay_frames = (-at).max(0) as u64;
        }
        if !self.comp.is_empty() {
            let playing = self.take_at(ticks.max(0) as u64);
            for segment in &mut self.comp {
                segment.from_tick = (segment.from_tick as i64 - ticks).max(0) as u64;
            }
            // The take playing at the new start starts the comp.
            if let Some(take) = playing.filter(|_| ticks > 0) {
                self.comp.retain(|segment| segment.from_tick > 0);
                self.comp.insert(
                    0,
                    CompSegment {
                        from_tick: 0,
                        take: take as u32,
                    },
                );
            }
        }
        self.sync_from_comp();
    }

    /// A clip playing `source` from its start as recorded, at `start_tick`, `length_ticks`
    /// long.
    #[must_use]
    pub fn new(
        id: ClipId,
        name: impl Into<String>,
        start_tick: u64,
        length_ticks: u64,
        source: impl Into<String>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            start_tick,
            length_ticks,
            source: source.into(),
            offset_frames: 0,
            gain_db: 0.0,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            gain_points: Vec::new(),
            pitch_semitones: 0.0,
            stretch: 1.0,
            follow_tempo: false,
            muted: false,
            takes: Vec::new(),
            comp: Vec::new(),
            crossfade: Default::default(),
            reversed: false,
        }
    }

    /// The files it can play, each with how much it is stretched.
    pub fn stretched_sources(&self) -> impl Iterator<Item = (&str, f64)> {
        let own = self
            .takes
            .is_empty()
            .then_some((self.source.as_str(), self.stretch));
        let takes = self.takes.iter();
        own.into_iter()
            .chain(takes.map(|take| (take.source.as_str(), self.take_stretch(take))))
    }

    /// How many times longer than its file the clip plays `take`.
    #[must_use]
    pub fn take_stretch(&self, take: &AudioTake) -> f64 {
        let stretch = self.stretch * take.stretch;
        // One that comes back to its own speed plays the file as it is.
        if (stretch - 1.0).abs() < 1e-9 {
            1.0
        } else {
            stretch.clamp(STRETCH_RANGE.0, STRETCH_RANGE.1)
        }
    }

    /// The stretch of the file `source` mirrors: the take the comp starts with, or the
    /// clip's own.
    #[must_use]
    pub fn source_stretch(&self) -> f64 {
        self.comp
            .first()
            .and_then(|segment| self.takes.get(segment.take as usize))
            .map_or(self.stretch, |take| self.take_stretch(take))
    }

    /// The shortest and longest the clip can be stretched with every take inside
    /// [`STRETCH_RANGE`].
    #[must_use]
    pub fn stretch_range(&self) -> (f64, f64) {
        let (shortest, longest) = STRETCH_RANGE;
        self.takes
            .iter()
            .fold((shortest, longest), |(low, high), take| {
                (
                    low.max(shortest / take.stretch),
                    high.min(longest / take.stretch),
                )
            })
    }

    /// Stretches the clip to `stretch` within [`AudioClip::stretch_range`], keeping its part
    /// of its files: its length, volume points and comp scale with it. Returns by how much.
    pub fn stretch_to(&mut self, stretch: f64) -> f64 {
        let (shortest, longest) = self.stretch_range();
        let mut stretch = stretch.max(shortest).min(longest);
        // Back where it was made, the file plays as it is.
        if (stretch - 1.0).abs() < 1e-9 {
            stretch = 1.0;
        }
        let factor = stretch / self.stretch;
        self.stretch = stretch;
        self.scale_ticks(factor);
        factor
    }

    /// The clip moved from `from` under the song's time `old` to its start now under `new`
    /// (a move, a paste, a section edit): one that follows the tempo is stretched for the
    /// tempo where it now starts; one that keeps its speed is given the ticks its seconds take
    /// there. Nothing changes where both tempos are the same: with one tempo, nothing at all.
    pub fn retime(&mut self, from: u64, old: &crate::Timing, new: &crate::Timing) {
        if let (Some(old), Some(new)) = (old.map(), new.map()) {
            self.retime_in(from, old, new);
        }
    }

    /// [`AudioClip::retime`] between two tempo maps.
    pub fn retime_in(&mut self, from: u64, old: &crate::TempoMap, new: &crate::TempoMap) {
        if old.is_steady() && new.is_steady() && old.tempo_at(0.0) == new.tempo_at(0.0) {
            return;
        }
        if self.follow_tempo {
            self.restretch_between(
                old.tempo_at(from as f64),
                new.tempo_at(self.start_tick as f64),
            );
        } else {
            let start = self.start_tick as f64;
            let seconds = old.tick_to_seconds(from as f64 + self.length_ticks as f64)
                - old.tick_to_seconds(from as f64);
            let end = new.seconds_to_tick(new.tick_to_seconds(start) + seconds);
            self.scale_ticks((end - start) / self.length_ticks.max(1) as f64);
        }
    }

    /// A piece of a clip cut out where it was (split, trimmed, cleared under another), now
    /// starting at its start tick, `from` where the clip started: one that follows the tempo
    /// is stretched for the tempo there. Keep-speed pieces stay as they are.
    pub fn restretch(&mut self, from: u64, time: &crate::Timing) {
        if !self.follow_tempo {
            return;
        }
        let Some(map) = time.map().filter(|map| !map.is_steady()) else {
            return;
        };
        self.restretch_between(
            map.tempo_at(from as f64),
            map.tempo_at(self.start_tick as f64),
        );
    }

    /// Stretch for going from tempo `was` to `now`, within the range, as a tempo edit does.
    fn restretch_between(&mut self, was: Tempo, now: Tempo) {
        if was == now {
            return;
        }
        let faster = now.bpm() / was.bpm();
        let (shortest, longest) = self.stretch_range();
        let wanted = self.stretch / faster;
        let mut stretch = wanted.max(shortest).min(longest);
        if (stretch - 1.0).abs() < 1e-9 {
            stretch = 1.0;
        }
        self.stretch = stretch;
        self.scale_ticks(stretch / wanted);
    }

    /// Where its file runs under the song's time (`ClipTime`), before its stretch.
    #[must_use]
    pub fn clip_time(&self, time: &crate::Timing) -> crate::ClipTime {
        crate::ClipTime::of(
            self.start_tick,
            self.start_tick + self.length_ticks,
            self.follow_tempo,
            time,
        )
    }

    /// Scales the clip's length and the places of its volume points and comp.
    pub fn scale_ticks(&mut self, factor: f64) {
        if (factor - 1.0).abs() < 1e-9 {
            return;
        }
        let scaled = |tick: u64| (tick as f64 * factor).round() as u64;
        self.length_ticks = scaled(self.length_ticks).max(1);
        for point in &mut self.gain_points {
            point.tick = scaled(point.tick);
        }
        self.gain_points.dedup_by_key(|point| point.tick);
        for segment in &mut self.comp {
            segment.from_tick = scaled(segment.from_tick);
        }
        // Very short ones may have met: the later one plays.
        self.sync_from_comp();
    }

    /// The volume line's amplitude (1.0 = 0 dB) at `tick` from the clip's start, the clip's
    /// own `gain_db` included.
    #[must_use]
    pub fn level_at(&self, tick: f64) -> f32 {
        db_to_amplitude(self.gain_db) * points_level(&self.gain_points, tick)
    }

    /// [`AudioClip::level_at`] in dB, for drawing the line (the floor for silence).
    #[must_use]
    pub fn level_db_at(&self, tick: f64) -> f32 {
        let level = self.level_at(tick);
        if level <= 0.0 {
            GAIN_POINT_FLOOR_DB
        } else {
            (20.0 * level.log10()).max(GAIN_POINT_FLOOR_DB)
        }
    }

    /// The volume line from `from` ticks into the clip, `length` long, as a clip of its own
    /// would have it: the points inside, shifted, and points at both ends so the shape
    /// stays.
    #[must_use]
    pub fn points_between(&self, from: u64, length: u64) -> Vec<GainPoint> {
        if self.gain_points.is_empty() {
            return Vec::new();
        }
        let db_at = |tick: u64| {
            let level = points_level(&self.gain_points, tick as f64);
            if level <= 0.0 {
                GAIN_POINT_FLOOR_DB
            } else {
                20.0 * level.log10()
            }
        };
        let mut points = vec![GainPoint {
            tick: 0,
            db: db_at(from),
        }];
        points.extend(
            self.gain_points
                .iter()
                .filter(|point| point.tick > from && point.tick < from + length)
                .map(|point| GainPoint {
                    tick: point.tick - from,
                    db: point.db,
                }),
        );
        points.push(GainPoint {
            tick: length,
            db: db_at(from + length),
        });
        points
    }
}

/// The amplitude points make at `tick`: 1.0 without points.
#[must_use]
pub fn points_level(points: &[GainPoint], tick: f64) -> f32 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return 1.0;
    };
    if tick <= first.tick as f64 {
        return db_to_amplitude(first.db);
    }
    if tick >= last.tick as f64 {
        return db_to_amplitude(last.db);
    }
    let after = points.partition_point(|point| (point.tick as f64) <= tick);
    let (a, b) = (points[after - 1], points[after]);
    let span = (b.tick - a.tick).max(1) as f64;
    let t = ((tick - a.tick as f64) / span) as f32;
    let (la, lb) = (db_to_amplitude(a.db), db_to_amplitude(b.db));
    la + (lb - la) * t
}

/// A clip in the arrangement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Clip {
    /// A MIDI clip.
    Midi(MidiClip),
    /// An audio clip.
    Audio(AudioClip),
}

impl Clip {
    /// Whether the clip is muted: kept, but not played.
    #[must_use]
    pub const fn muted(&self) -> bool {
        match self {
            Self::Midi(clip) => clip.muted,
            Self::Audio(clip) => clip.muted,
        }
    }

    /// Mutes or unmutes the clip.
    pub fn set_muted(&mut self, muted: bool) {
        match self {
            Self::Midi(clip) => clip.muted = muted,
            Self::Audio(clip) => clip.muted = muted,
        }
    }

    /// Returns the clip identifier.
    #[must_use]
    pub const fn id(&self) -> ClipId {
        match self {
            Self::Midi(clip) => clip.id,
            Self::Audio(clip) => clip.id,
        }
    }

    /// Returns the display name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Midi(clip) => &clip.name,
            Self::Audio(clip) => &clip.name,
        }
    }

    /// Returns the start position in ticks.
    #[must_use]
    pub const fn start_tick(&self) -> u64 {
        match self {
            Self::Midi(clip) => clip.start_tick,
            Self::Audio(clip) => clip.start_tick,
        }
    }

    /// Returns the length in ticks.
    #[must_use]
    pub const fn length_ticks(&self) -> u64 {
        match self {
            Self::Midi(clip) => clip.length_ticks,
            Self::Audio(clip) => clip.length_ticks,
        }
    }

    /// Returns the end position in ticks.
    #[must_use]
    pub fn end_tick(&self) -> u64 {
        self.start_tick().saturating_add(self.length_ticks())
    }

    /// Returns the notes if this is a MIDI clip.
    #[must_use]
    pub fn notes(&self) -> Option<&[Note]> {
        match self {
            Self::Midi(clip) => Some(&clip.notes),
            Self::Audio(_) => None,
        }
    }
}

/// A track in the arrangement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// Unique track identifier.
    pub id: TrackId,
    /// Display name.
    pub name: String,
    /// Track kind.
    pub kind: TrackKind,
    /// Muted flag.
    pub mute: bool,
    /// Solo flag.
    pub solo: bool,
    /// Volume in decibels, -96..=24.
    pub volume_db: f32,
    /// Pan, -1.0 (left)..=1.0 (right).
    pub pan: f32,
    /// Instrument, present for instrument tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<Instrument>,
    /// Clips in the arrangement.
    #[serde(default)]
    pub clips: Vec<Clip>,
    /// Effects after the instrument, in signal order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Parameters of this track that change over the song: one lane per parameter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<crate::automation::AutomationLane>,
    /// Sends to return tracks (bus tracks), at most one per return. A return without one
    /// gets nothing from this track. Return tracks have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<TrackSend>,
    /// The group it plays into ([`crate::groups`]); none for the master. Return tracks have
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<TrackId>,
    /// The recording of itself it plays while frozen ([`crate::freeze`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<Box<crate::freeze::Frozen>>,
    /// Whether the audio input is heard through this track (an audio track's).
    #[serde(default, skip_serializing_if = "Monitor::is_off")]
    pub monitor: Monitor,
    /// What an audio track hears and records; none for the input chosen in the settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<TrackInput>,
    /// The keyboard and the channel an instrument track is played from.
    #[serde(default, skip_serializing_if = "MidiFrom::is_any")]
    pub midi_from: MidiFrom,
    /// Armed for recording. Saved with the project, but not an edit: undo never disarms a
    /// track mid-take.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub armed: bool,
    /// Its colour: a place among the interface's track colours (counted round). Without one
    /// it follows from the id, as in projects from before colours could be chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
}

/// The MIDI keyboard and the channel that play an instrument track.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiFrom {
    /// The keyboard, by name; any when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<String>,
    /// The MIDI channel, from 0 to 15; any when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
}

impl MidiFrom {
    /// Whether any keyboard plays it, on any channel.
    #[must_use]
    pub const fn is_any(&self) -> bool {
        self.keyboard.is_none() && self.channel.is_none()
    }

    /// Whether what `keyboard` sends on `channel` plays it.
    #[must_use]
    pub fn hears(&self, keyboard: &str, channel: u8) -> bool {
        self.keyboard.as_deref().is_none_or(|own| own == keyboard)
            && self.channel.is_none_or(|own| own == channel)
    }
}

/// What an audio track hears and records of the input device. Channels count from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackInput {
    /// Nothing.
    Off,
    /// One channel.
    Mono(u16),
    /// Two neighbouring channels, by the first one.
    Stereo(u16),
}

impl TrackInput {
    /// The most channels of a device a track can choose from.
    pub const MOST: u16 = 64;

    /// How many of the device's channels must be open for it.
    #[must_use]
    pub const fn needs(self) -> u16 {
        match self {
            Self::Off => 0,
            Self::Mono(first) => first.saturating_add(1),
            Self::Stereo(first) => first.saturating_add(2),
        }
    }

    /// Samples to a frame of what it records: 1 or 2; 0 when off.
    #[must_use]
    pub const fn width(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Mono(_) => 1,
            Self::Stereo(_) => 2,
        }
    }
}

/// How many track colours the interface has.
pub const TRACK_COLORS: u8 = 6;

/// When an audio track plays the audio input through itself, on top of its clips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Monitor {
    /// Never: projects from before monitoring load with it.
    #[default]
    Off,
    /// While the track is armed: what new audio tracks get.
    Auto,
    /// Always.
    On,
}

impl Monitor {
    /// Whether it is [`Monitor::Off`].
    #[must_use]
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }

    /// Whether a track set to it, armed or not, hears the input.
    #[must_use]
    pub fn hears(self, armed: bool) -> bool {
        match self {
            Self::Off => false,
            Self::Auto => armed,
            Self::On => true,
        }
    }

    /// The next setting, as a button cycles them: off, auto, on.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Auto,
            Self::Auto => Self::On,
            Self::On => Self::Off,
        }
    }

    /// Its name for menus and tooltips.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => msg("Off"),
            Self::Auto => msg("Auto"),
            Self::On => msg("On"),
        }
    }
}

/// The lowest send level, dB: at or below it a send is off.
pub const SEND_OFF_DB: f32 = -60.0;
/// The highest send level, dB.
pub const SEND_MAX_DB: f32 = 6.0;

/// Part of a track's signal sent to a return track.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackSend {
    /// The return track (a bus track).
    pub to: TrackId,
    /// Level, dB, [`SEND_OFF_DB`]..=[`SEND_MAX_DB`]; at [`SEND_OFF_DB`] the send is off.
    pub level_db: f32,
    /// Taken before the track's volume and pan (true), or after them (false, the default).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pre_fader: bool,
}

impl TrackSend {
    /// The send's linear gain: 0 when off.
    #[must_use]
    pub fn gain(level_db: f32) -> f32 {
        if level_db <= SEND_OFF_DB {
            0.0
        } else {
            10_f32.powf(level_db / 20.0)
        }
    }
}

impl Track {
    /// Creates an empty track.
    #[must_use]
    pub fn new(id: TrackId, name: impl Into<String>, kind: TrackKind) -> Self {
        // An audio track hears its input while armed; others have none to hear.
        let monitor = if kind == TrackKind::Audio {
            Monitor::Auto
        } else {
            Monitor::Off
        };
        Self {
            id,
            name: name.into(),
            kind,
            mute: false,
            solo: false,
            volume_db: 0.0,
            pan: 0.0,
            instrument: None,
            clips: Vec::new(),
            effects: Vec::new(),
            automation: Vec::new(),
            sends: Vec::new(),
            output: None,
            frozen: None,
            monitor,
            input: None,
            midi_from: MidiFrom::default(),
            armed: false,
            color: None,
        }
    }

    /// The place of its colour among the interface's track colours.
    #[must_use]
    pub fn color_slot(&self) -> usize {
        self.color
            .map_or_else(|| self.id.get().saturating_sub(1) as usize, usize::from)
            % usize::from(TRACK_COLORS)
    }

    /// Whether the audio input is heard through this track now.
    #[must_use]
    pub fn monitors(&self) -> bool {
        self.kind == TrackKind::Audio && self.monitor.hears(self.armed)
    }

    /// The send to return `to`, if this track has one.
    #[must_use]
    pub fn send_to(&self, to: TrackId) -> Option<&TrackSend> {
        self.sends.iter().find(|send| send.to == to)
    }

    /// The level of the send to return `to`, dB; [`SEND_OFF_DB`] without one.
    #[must_use]
    pub fn send_level(&self, to: TrackId) -> f32 {
        self.send_to(to).map_or(SEND_OFF_DB, |send| send.level_db)
    }

    /// Sets the level of the send to `to`, adding the send if there is none.
    pub fn set_send_level(&mut self, to: TrackId, level_db: f32) {
        match self.sends.iter_mut().find(|send| send.to == to) {
            Some(send) => send.level_db = level_db,
            None => self.sends.push(TrackSend {
                to,
                level_db,
                pre_fader: false,
            }),
        }
    }

    /// Creates an instrument track with the given instrument.
    #[must_use]
    pub fn instrument(id: TrackId, name: impl Into<String>, instrument: Instrument) -> Self {
        let mut track = Self::new(id, name, TrackKind::Instrument);
        track.instrument = Some(instrument);
        track
    }

    /// Returns the track's MIDI clips.
    pub fn midi_clips(&self) -> impl Iterator<Item = &MidiClip> + '_ {
        self.clips.iter().filter_map(|clip| match clip {
            Clip::Midi(clip) => Some(clip),
            Clip::Audio(_) => None,
        })
    }
}

/// Master bus settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Master {
    /// Master volume in decibels, -96..=24.
    pub volume_db: f32,
    /// Whether the master limiter is enabled.
    pub limiter_enabled: bool,
    /// Effects on the whole mix, in signal order, before the master's volume and limiter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// The true peak the limiter keeps the mix under, in decibels, -12..=0.
    #[serde(default = "limiter_ceiling", skip_serializing_if = "is_usual_ceiling")]
    pub limiter_ceiling_db: f32,
}

/// The limiter's usual ceiling, dB true peak: the target for streaming and lossy files.
pub const LIMITER_CEILING_DB: f32 = -1.0;

fn limiter_ceiling() -> f32 {
    LIMITER_CEILING_DB
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_usual_ceiling(db: &f32) -> bool {
    *db == LIMITER_CEILING_DB
}

impl Default for Master {
    fn default() -> Self {
        Self {
            volume_db: -3.0,
            limiter_enabled: true,
            effects: Vec::new(),
            limiter_ceiling_db: LIMITER_CEILING_DB,
        }
    }
}

/// A Justice project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Project name. Used for display and for the initial document file name.
    pub name: String,
    /// Project sample rate.
    pub sample_rate: SampleRate,
    /// The tempo from the song's start: the first segment of its tempo map.
    pub tempo: Tempo,
    /// The time signature from the song's start: the first of its signatures.
    #[serde(default)]
    pub time_signature: TimeSignature,
    /// Later tempo changes, by tick (after 0, in order); left out when there are none, so
    /// a song with one tempo is written as it always was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tempo_changes: Vec<crate::TempoChange>,
    /// Later time-signature changes, by bar (after bar 0, in order); left out when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signature_changes: Vec<crate::SignatureChange>,
    /// Master bus.
    #[serde(default)]
    pub master: Master,
    /// Next ID to allocate. IDs are unique within the project.
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    /// Tracks, in display order.
    ///
    /// Shared like clip notes: a snapshot of the project costs one pointer per track, and an
    /// edit copies only the track it changes ([`Project::track_mut`]).
    #[serde(default)]
    pub tracks: Vec<Arc<Track>>,
    /// Controllers of MIDI keyboards and control surfaces bound to parameters (MIDI Learn).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub midi_map: Vec<MidiMapping>,
    /// The scale the piano roll highlights; none by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<crate::scale::Scale>,
    /// The master's automation: lanes for its volume and limiter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub master_automation: Vec<crate::AutomationLane>,
    /// Where recording punches in and out, ticks: a take keeps only this range (what was
    /// recorded around it stays in the file, for the clip's edges to reveal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub punch: Option<(u64, u64)>,
    /// Song markers ("Intro", "Verse", "Drop"), sorted by tick, at most one per tick
    /// ([`crate::markers`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<crate::Marker>,
}

/// A MIDI controller bound to a parameter: moving it sets the parameter across its range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiMapping {
    /// MIDI channel, 0..=15.
    pub channel: u8,
    /// Controller number, 0..=127.
    pub controller: u8,
    /// What it sets.
    pub param: crate::param::Param,
}

const fn default_next_id() -> u64 {
    1
}

impl Project {
    /// Creates an empty project.
    #[must_use]
    pub fn new(name: impl Into<String>, sample_rate: SampleRate, tempo: Tempo) -> Self {
        Self {
            name: name.into(),
            sample_rate,
            tempo,
            time_signature: TimeSignature::default(),
            tempo_changes: Vec::new(),
            signature_changes: Vec::new(),
            master: Master::default(),
            next_id: 1,
            tracks: Vec::new(),
            midi_map: Vec::new(),
            scale: None,
            master_automation: Vec::new(),
            punch: None,
            markers: Vec::new(),
        }
    }

    /// Allocates a new unique identifier.
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Gives notes whose id another note already has a new one, and returns how many. Nothing
    /// refers to a note by its id across edits, so the song is the same.
    pub fn renumber_repeated_notes(&mut self) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut repeated = Vec::new();
        for (t, track) in self.tracks.iter().enumerate() {
            for (c, clip) in track.clips.iter().enumerate() {
                if let Clip::Midi(midi) = clip {
                    for (n, note) in midi.notes.iter().enumerate() {
                        if !seen.insert(note.id) {
                            repeated.push((t, c, n));
                        }
                    }
                }
            }
        }
        for &(t, c, n) in &repeated {
            let id = NoteId::new(self.alloc_id());
            if let Clip::Midi(midi) = &mut Arc::make_mut(&mut self.tracks[t]).clips[c] {
                Arc::make_mut(&mut midi.notes)[n].id = id;
            }
        }
        repeated.len()
    }

    /// Returns the total length of the arrangement in ticks.
    #[must_use]
    pub fn duration_ticks(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .map(Clip::end_tick)
            .max()
            .unwrap_or(0)
    }

    /// Returns the total length of the arrangement in seconds.
    #[must_use]
    pub fn duration_seconds(&self) -> f64 {
        let frames = self
            .tempo_map()
            .tick_to_frame(self.duration_ticks(), self.sample_rate);
        frames as f64 / self.sample_rate.as_f64()
    }

    /// The song's tempo map ([`crate::TempoMap`]): where each tick falls, its tempo and bars.
    #[must_use]
    pub fn tempo_map(&self) -> crate::TempoMap {
        crate::TempoMap::of(self)
    }

    /// Returns the number of clips in the project.
    #[must_use]
    pub fn clip_count(&self) -> usize {
        self.tracks.iter().map(|track| track.clips.len()).sum()
    }

    /// Returns the number of MIDI notes in the project.
    #[must_use]
    pub fn note_count(&self) -> usize {
        self.tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .filter_map(Clip::notes)
            .map(<[Note]>::len)
            .sum()
    }

    /// Returns a track by ID.
    #[must_use]
    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks
            .iter()
            .map(|track| &**track)
            .find(|track| track.id == id)
    }

    /// Returns a mutable track by ID, copying it first if a snapshot shares it.
    #[must_use]
    pub fn track_mut(&mut self, id: TrackId) -> Option<&mut Track> {
        self.tracks
            .iter_mut()
            .find(|track| track.id == id)
            .map(Arc::make_mut)
    }

    /// The effects of a track, or the master's for [`TrackId::MASTER`].
    #[must_use]
    pub fn effects(&self, owner: TrackId) -> Option<&[Effect]> {
        if owner == TrackId::MASTER {
            return Some(&self.master.effects);
        }
        self.track(owner).map(|track| track.effects.as_slice())
    }

    /// The effects of a track, or the master's for [`TrackId::MASTER`], to change.
    #[must_use]
    pub fn effects_mut(&mut self, owner: TrackId) -> Option<&mut Vec<Effect>> {
        if owner == TrackId::MASTER {
            return Some(&mut self.master.effects);
        }
        self.track_mut(owner).map(|track| &mut track.effects)
    }

    /// Returns a MIDI clip on a track.
    #[must_use]
    pub fn midi_clip(&self, track: TrackId, clip: ClipId) -> Option<&MidiClip> {
        self.track(track)?
            .clips
            .iter()
            .find_map(|candidate| match candidate {
                Clip::Midi(midi) if midi.id == clip => Some(midi),
                _ => None,
            })
    }

    /// Returns a mutable MIDI clip on a track, copying the track first if a snapshot shares
    /// it (the notes stay shared until they are changed).
    #[must_use]
    pub fn midi_clip_mut(&mut self, track: TrackId, clip: ClipId) -> Option<&mut MidiClip> {
        self.track_mut(track)?
            .clips
            .iter_mut()
            .find_map(|candidate| match candidate {
                Clip::Midi(midi) if midi.id == clip => Some(midi),
                _ => None,
            })
    }

    /// Returns the number of ticks in one bar at the project time signature.
    #[must_use]
    pub fn ticks_per_bar(&self) -> u64 {
        self.time_signature.ticks_per_bar()
    }

    /// Returns the number of ticks in one beat at the project time signature.
    #[must_use]
    pub fn ticks_per_beat(&self) -> u64 {
        TICKS_PER_QUARTER * 4 / u64::from(self.time_signature.denominator())
    }
}

/// A device slot in a track or bus. Reserved for the effect-chain milestone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceSlot {
    /// Device identifier.
    pub id: DeviceId,
    /// Display name.
    pub name: String,
    /// Effect identifier, if this slot hosts an effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<EffectId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_chooses_its_keyboard_and_channel() {
        let mut track = Track::new(TrackId::new(1), "Bass", TrackKind::Instrument);
        let plain = serde_json::to_string(&track).expect("saved");
        assert!(!plain.contains("midi"), "{plain}");
        assert!(track.midi_from.hears("Keys", 3));
        track.midi_from.channel = Some(3);
        assert!(track.midi_from.hears("Keys", 3) && !track.midi_from.hears("Keys", 4));
        track.midi_from.keyboard = Some("Keys".to_owned());
        assert!(track.midi_from.hears("Keys", 3) && !track.midi_from.hears("Pads", 3));
        let saved = serde_json::to_string(&track).expect("saved");
        let read: Track = serde_json::from_str(&saved).expect("read");
        assert_eq!(read.midi_from, track.midi_from, "{saved}");
    }

    #[test]
    fn a_track_without_an_input_of_its_own_is_saved_as_before() {
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        let plain = serde_json::to_string(&track).expect("saved");
        assert!(!plain.contains("input"), "{plain}");
        for input in [TrackInput::Off, TrackInput::Mono(3), TrackInput::Stereo(2)] {
            track.input = Some(input);
            let saved = serde_json::to_string(&track).expect("saved");
            let read: Track = serde_json::from_str(&saved).expect("read");
            assert_eq!(read.input, Some(input), "{saved}");
        }
    }

    #[test]
    fn a_crossfade_is_saved_only_when_there_is_one() {
        let mut clip = AudioClip::new(ClipId::new(2), "A", 0, 480, "a.wav");
        let plain = serde_json::to_string(&clip).expect("save");
        assert!(!plain.contains("crossfade"));
        clip.crossfade = Crossfade {
            ms: 12.5,
            curve: FadeCurve::Linear,
        };
        let saved = serde_json::to_string(&clip).expect("save");
        let back: AudioClip = serde_json::from_str(&saved).expect("load");
        assert_eq!(back.crossfade, clip.crossfade);
        let old: AudioClip = serde_json::from_str(&plain).expect("load");
        assert!(old.crossfade.is_none());
    }

    fn take_clip() -> AudioClip {
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 4_000, "samples/a.wav");
        clip.offset_frames = 100;
        clip.add_take(AudioTake::at("Take 2", "samples/b.wav", 50), None);
        clip
    }

    fn segments(clip: &AudioClip) -> Vec<(u64, u32)> {
        clip.comp.iter().map(|s| (s.from_tick, s.take)).collect()
    }

    #[test]
    fn a_new_take_plays_and_the_clip_mirrors_it() {
        let clip = take_clip();
        assert_eq!(clip.takes.len(), 2, "the clip's own audio became take 1");
        assert_eq!(clip.takes[0].offset_frames, 100);
        assert_eq!(segments(&clip), [(0, 1)]);
        assert_eq!(
            (clip.source.as_str(), clip.offset_frames),
            ("samples/b.wav", 50)
        );
        assert!(clip.takes_in_step());
    }

    #[test]
    fn a_take_recorded_over_part_of_a_plain_clip_plays_only_there() {
        // Punched in from tick 1000 to 2000 of a plain clip.
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 4_000, "samples/a.wav");
        clip.add_take(
            AudioTake::at("Take 2", "samples/b.wav", 50),
            Some((1_000, 2_000)),
        );
        assert_eq!(segments(&clip), [(0, 0), (1_000, 1), (2_000, 0)]);
        assert_eq!(
            clip.source, "samples/a.wav",
            "the clip still starts with its own audio"
        );
        // To the clip's end: no third segment.
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 4_000, "samples/a.wav");
        clip.add_take(
            AudioTake::at("Take 2", "samples/b.wav", 50),
            Some((1_000, 4_000)),
        );
        assert_eq!(segments(&clip), [(0, 0), (1_000, 1)]);
        assert!(clip.takes_in_step());
    }

    #[test]
    fn comping_a_range_keeps_the_rest_and_never_repeats_a_take() {
        let mut clip = take_clip();
        clip.comp_range(1_000, 2_000, 0);
        assert_eq!(segments(&clip), [(0, 1), (1_000, 0), (2_000, 1)]);
        clip.comp_range(0, 1_500, 0);
        assert_eq!(segments(&clip), [(0, 0), (2_000, 1)]);
        assert_eq!(clip.source, "samples/a.wav");
        clip.comp_range(1_500, 4_000, 0);
        assert_eq!(segments(&clip), [(0, 0)]);
        assert!(clip.takes_in_step());
    }

    #[test]
    fn the_takes_not_playing_can_go_all_at_once() {
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 960, "a.wav");
        for name in ["b.wav", "c.wav", "d.wav"] {
            clip.add_take(AudioTake::at(name, name, 0), None);
        }
        // d plays; b for the second half.
        clip.comp_range(480, 960, 1);
        clip.play_take_at(600, 2);
        clip.play_take_at(600, 1);
        assert_eq!((clip.take_at(0), clip.take_at(600)), (Some(3), Some(1)));
        assert_eq!(clip.keep_playing_takes(), 2);
        let left: Vec<_> = clip.takes.iter().map(|take| take.source.as_str()).collect();
        assert_eq!(left, ["b.wav", "d.wav"]);
        assert_eq!((clip.take_at(0), clip.take_at(600)), (Some(1), Some(0)));
        // Cut to its first half, only d is left: a plain clip again.
        clip.length_ticks = 480;
        assert_eq!(clip.keep_playing_takes(), 1);
        clip.settle_single_take();
        assert!(clip.takes.is_empty() && clip.comp.is_empty());
        assert_eq!(clip.source, "d.wav");
    }

    #[test]
    fn removing_a_comped_take_gives_its_stretch_to_a_neighbour() {
        let mut clip = take_clip();
        clip.add_take(
            AudioTake::at("Take 3", "samples/c.wav", 0),
            Some((1_000, 2_000)),
        );
        assert_eq!(segments(&clip), [(0, 1), (1_000, 2), (2_000, 1)]);
        assert!(clip.remove_take(2));
        assert_eq!(segments(&clip), [(0, 1)], "no hole where take 3 was");
        assert!(clip.remove_take(0));
        assert_eq!(segments(&clip), [(0, 0)], "indices follow the removal");
        assert_eq!(clip.source, "samples/b.wav");
        assert!(!clip.remove_take(0), "the last take stays");
    }

    #[test]
    fn trimming_the_start_moves_every_take_and_the_comp_together() {
        let mut clip = take_clip();
        clip.takes
            .push(AudioTake::at("Take 3", "samples/c.wav", -30));
        clip.comp_range(1_000, 2_000, 2);
        // One frame a tick: trim 40 ticks off the start.
        clip.shift_start(40, clip.start_tick, &crate::Timing::steady(1.0));
        assert_eq!(clip.takes[0].offset_frames, 140);
        assert_eq!(clip.takes[1].offset_frames, 90);
        assert_eq!(
            (clip.takes[2].offset_frames, clip.takes[2].delay_frames),
            (10, 0),
            "a later start eats the delay first"
        );
        assert_eq!(segments(&clip), [(0, 1), (960, 2), (1_960, 1)]);
        // Into take 3's stretch: it starts the comp.
        clip.shift_start(1_000, clip.start_tick, &crate::Timing::steady(1.0));
        assert_eq!(segments(&clip), [(0, 2), (960, 1)]);
        // Back out past the start: the takes regain their frames, delay included.
        clip.shift_start(-1_100, clip.start_tick, &crate::Timing::steady(1.0));
        assert_eq!(clip.takes[2].frame_at_start(), -90);
        assert!(clip.takes_in_step());
    }

    #[test]
    fn segments_past_a_shortened_end_stay_in_step() {
        let mut clip = take_clip();
        clip.comp_range(3_000, 4_000, 0);
        clip.length_ticks = 2_000;
        assert!(clip.takes_in_step(), "shortening does not break the comp");
    }

    #[test]
    fn every_take_of_a_file_is_listed_and_renamed_together() {
        let mut project = Project::new(
            "Takes",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(2), "Voice", TrackKind::Audio);
        let mut clip = take_clip();
        clip.add_take(AudioTake::at("Take 3", "samples/b.wav", 9_000), None);
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        assert_eq!(project.sample_sources(), ["samples/b.wav", "samples/a.wav"]);
        project.rename_samples(|source| {
            (source == "samples/b.wav").then(|| "samples/moved.wav".to_owned())
        });
        let Clip::Audio(clip) = &project.tracks[0].clips[0] else {
            panic!("audio")
        };
        assert_eq!(clip.takes[1].source, "samples/moved.wav");
        assert_eq!(clip.takes[2].source, "samples/moved.wav");
        assert_eq!(clip.source, "samples/moved.wav");
        assert!(clip.takes_in_step());
    }

    #[test]
    fn an_old_sampler_loads_whole_and_an_untouched_one_saves_as_before() {
        let old = r#"{"sample":"kick.wav","root":60,"tune":0.0,"gain_db":0.0,
            "attack_ms":0.0,"release_ms":80.0,"start":0.0,"end":1.0}"#;
        let loaded: SamplerSettings = serde_json::from_str(old).expect("loads");
        assert_eq!(loaded, SamplerSettings::new("kick.wav"));
        assert_eq!(
            (loaded.low_key, loaded.high_key, loaded.slice),
            (0, 127, false)
        );
        let saved = serde_json::to_value(&loaded).expect("saves");
        let keys: Vec<_> = saved.as_object().expect("object").keys().cloned().collect();
        assert_eq!(keys.len(), 8, "no new fields: {keys:?}");
        let sliced = SamplerSettings {
            slice: true,
            slices: vec![0.0, 0.5],
            ..loaded
        };
        let back: SamplerSettings =
            serde_json::from_value(serde_json::to_value(&sliced).expect("saves")).expect("loads");
        assert_eq!(back, sliced);
        assert_eq!(back.slice_span(1), Some((0.5, 1.0)));
        assert_eq!(back.slice_span(2), None);
        // Sliced before slices started on C4: its notes still find their slices.
        assert_eq!(back.first_slice_key(), 48);
        let new = SamplerSettings {
            slice_key: Some(FIRST_SLICE_KEY),
            ..sliced
        };
        let back: SamplerSettings =
            serde_json::from_value(serde_json::to_value(&new).expect("saves")).expect("loads");
        assert_eq!(back.first_slice_key(), 60);
    }

    #[test]
    fn snapshots_share_tracks_and_edits_copy_only_what_they_change() {
        let mut project = crate::demo::demo_project(
            "Shared",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        let snapshot = project.clone();
        for (a, b) in project.tracks.iter().zip(&snapshot.tracks) {
            assert!(Arc::ptr_eq(a, b), "a clone shares every track");
        }

        let first = project.tracks[0].id;
        project.track_mut(first).unwrap().mute = true;

        assert!(!Arc::ptr_eq(&project.tracks[0], &snapshot.tracks[0]));
        assert!(!snapshot.tracks[0].mute, "the snapshot keeps its value");
        for (a, b) in project.tracks.iter().zip(&snapshot.tracks).skip(1) {
            assert!(Arc::ptr_eq(a, b), "untouched tracks stay shared");
        }
        // The edited track's clips still share their notes with the snapshot.
        let notes = |project: &Project| match &project.tracks[0].clips[0] {
            Clip::Midi(clip) => clip.notes.clone(),
            Clip::Audio(_) => unreachable!("the demo lead is MIDI"),
        };
        assert!(Arc::ptr_eq(&notes(&project), &notes(&snapshot)));
    }

    fn sample_project() -> Project {
        let sr = SampleRate::new(48_000).expect("sample rate");
        let tempo = Tempo::new(124.0).expect("tempo");
        Project::new("Test", sr, tempo)
    }

    #[test]
    fn new_project_defaults() {
        let project = sample_project();
        assert_eq!(project.name, "Test");
        assert_eq!(project.sample_rate.get(), 48_000);
        assert!((project.tempo.bpm() - 124.0).abs() < f64::EPSILON);
        assert_eq!(project.time_signature, TimeSignature::default());
        assert_eq!(project.next_id, 1);
        assert!(project.tracks.is_empty());
        assert_eq!(project.duration_ticks(), 0);
        assert_eq!(project.note_count(), 0);
    }

    #[test]
    fn ids_are_allocated_sequentially() {
        let mut project = sample_project();
        assert_eq!(project.alloc_id(), 1);
        assert_eq!(project.alloc_id(), 2);
        assert_eq!(project.next_id, 3);
    }

    #[test]
    fn duration_and_counts() {
        let mut project = sample_project();
        let mut track = Track::instrument(
            TrackId::new(1),
            "Lead",
            Instrument::Subtractive(SubtractiveSettings::default()),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Clip", 960, 3_840);
        Arc::make_mut(&mut clip.notes).push(Note::new(NoteId::new(3), 69, 100, 0, 480));
        Arc::make_mut(&mut clip.notes).push(Note::new(NoteId::new(4), 72, 100, 480, 480));
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(track.into());

        assert_eq!(project.duration_ticks(), 4_800);
        assert_eq!(project.clip_count(), 1);
        assert_eq!(project.note_count(), 2);
        assert!(project.duration_seconds() > 0.0);
    }

    #[test]
    fn instrument_serde_shape() {
        let instrument = Instrument::Subtractive(SubtractiveSettings::default());
        let value = serde_json::to_value(&instrument).expect("serialize");
        assert_eq!(value["type"], "subtractive");
        assert!(value.get("oscillator").is_some());
        assert!(value.get("filter").is_some());

        let decoded: Instrument = serde_json::from_value(value).expect("deserialize");
        assert_eq!(decoded, instrument);
    }

    #[test]
    fn clip_serde_shape() {
        let clip = Clip::Midi(MidiClip::new(ClipId::new(5), "Clip", 0, 3_840));
        let value = serde_json::to_value(&clip).expect("serialize");
        assert_eq!(value["type"], "midi");
        assert_eq!(value["id"], 5);

        let decoded: Clip = serde_json::from_value(value).expect("deserialize");
        assert_eq!(decoded, clip);
    }

    #[test]
    fn project_round_trip() {
        let project = sample_project();
        let json = serde_json::to_string_pretty(&project).expect("serialize");
        let decoded: Project = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, project);
    }

    #[test]
    fn an_eq_band_switched_off_keeps_its_settings() {
        let mut eq = EqSettings {
            low_gain_db: 6.0,
            ..EqSettings::default()
        };
        eq.switch(EqBand::High, false);
        eq.switch(EqBand::Low, false);
        eq.switch(EqBand::Low, false);
        assert_eq!(eq.off, [EqBand::Low, EqBand::High]);
        assert!((eq.low_gain_db - 6.0).abs() < f32::EPSILON);
        let json = serde_json::to_value(&eq).expect("serialize");
        assert_eq!(json["off"], serde_json::json!(["low", "high"]));
        eq.switch(EqBand::Low, true);
        eq.switch(EqBand::High, true);
        assert!(eq.is_on(EqBand::Low));
        // Files without a band off are as before.
        let json = serde_json::to_value(&eq).expect("serialize");
        assert!(json.get("off").is_none());
    }
}
