//! Core types for Justice: identifiers, musical time, the project model and validation.
//!
//! This crate is deliberately free of audio, UI and filesystem dependencies so it can be
//! used by the engine, the project store and the interface without pulling in platform code.

pub mod arrange;
pub mod automation;
pub mod carry;
pub mod controls;
pub mod demo;
pub mod edit;
pub mod freeze;
pub mod groups;
pub mod ids;
pub mod markers;
pub mod midi_file;
pub mod model;
pub mod notes;
pub mod param;
pub mod patterns;
pub mod presets;
pub mod scale;
pub mod sections;
pub mod sidechain;
pub mod swing;
pub mod tempo_map;
pub mod time;
pub mod validation;

pub use automation::{AutomationLane, AutomationPoint, automatable, automatable_on_master, bend};
pub use demo::demo_project;

pub use edit::{Coalesce, Edit, EditError, History, Place, Step};
pub use ids::{ClipId, DeviceId, EffectId, MarkerId, NoteId, SceneId, TrackId};
pub use markers::Marker;
pub use model::{
    AudioClip, AudioTake, CHOKE_GROUPS, ChorusSettings, Clip, CompSegment, CompressorSettings,
    Crossfade, DelaySettings, DeviceSlot, DrumPad, DrumSettings, DrumSound, Effect, EffectKind,
    EnvelopeSettings, EqBand, EqBell, EqSettings, FIRST_SLICE_KEY, FadeCurve, FilterEffectSettings,
    FilterKind, FilterSettings, GAIN_POINT_CEILING_DB, GAIN_POINT_FLOOR_DB, GainPoint, Instrument,
    LIMITER_CEILING_DB, MAX_DRUM_PADS, MAX_FIRST_SLICE_KEY, MAX_SLICES, Master, MidiClip, MidiFrom,
    MidiMapping, Monitor, Note, OscillatorSettings, PITCH_RANGE_SEMITONES, PianoSettings,
    PluginDevice, PluginFormat, Project, ReverbSettings, SEND_MAX_DB, SEND_OFF_DB, STRETCH_RANGE,
    SamplerSettings, SaturationSettings, SliceBy, SubtractiveSettings, TRACK_COLORS, Track,
    TrackInput, TrackKind, TrackSend, Waveform, points_level,
};
pub use param::{
    DrumParam, EffectParam, MissingParam, Param, PianoParam, SamplerParam, Scale, Spec, SynthParam,
};
pub use swing::{Swing, SwingStep};
pub use tempo_map::{BarBeat, ClipTime, SignatureChange, SongTime, TempoChange, TempoMap, Timing};
pub use time::{
    DEFAULT_SAMPLE_RATE, SampleRate, TICKS_PER_QUARTER, Tempo, TimeError, TimeSignature,
    frames_to_seconds, frames_to_ticks, seconds_to_frames, ticks_to_frames,
};
pub use validation::{MAX_NOTE_END, ValidationError};
