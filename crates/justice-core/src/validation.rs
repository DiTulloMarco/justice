//! Project validation.
//!
//! Validation is the boundary between untrusted data (files, UI input, future plugins) and the
//! engine. The engine may assume that a project passed validation. Errors are precise so the UI
//! can point at the offending track, clip or note.

use crate::ids::{ClipId, NoteId, TrackId};
use crate::model::{
    AudioClip, Clip, EnvelopeSettings, FilterSettings, Instrument, MidiClip, OscillatorSettings,
    Project, Track, TrackKind,
};
use crate::time::SampleRate;
use std::collections::HashSet;
use std::path::{Component, Path};
use thiserror::Error;

/// Errors produced when validating a project.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum ValidationError {
    /// An automation lane is on a track its parameter is not of, repeats another lane's
    /// parameter, or has points out of order or not finite.
    #[error("track {track}: automation lane {lane} is invalid: {reason}")]
    InvalidAutomation {
        /// Track identifier.
        track: TrackId,
        /// The lane's index.
        lane: usize,
        /// What is wrong.
        reason: &'static str,
    },
    /// A master automation lane names a parameter that is not the master's, repeats another
    /// lane's parameter, or has points out of order or not finite.
    #[error("master automation lane {lane} is invalid: {reason}")]
    InvalidMasterAutomation {
        /// The lane's index.
        lane: usize,
        /// What is wrong.
        reason: &'static str,
    },
    /// The scale's root is not one of the twelve notes.
    #[error("scale root {0} is not 0 to 11")]
    InvalidScaleRoot(u8),
    /// Two effects share an id.
    #[error("duplicate effect id {0}")]
    InvalidEffect(u64),
    /// A plugin has no id, or its saved state is not base64.
    #[error("invalid plugin on track {track}: {reason}")]
    InvalidPlugin {
        /// Track identifier.
        track: TrackId,
        /// What is wrong.
        reason: &'static str,
    },
    /// A MIDI mapping's channel or controller is out of range, or the controller is bound
    /// twice.
    #[error("invalid MIDI mapping for channel {channel}, controller {controller}")]
    InvalidMidiMapping {
        /// MIDI channel.
        channel: u8,
        /// Controller number.
        controller: u8,
    },
    /// The project name is empty or only whitespace.
    #[error("project name must not be empty")]
    EmptyProjectName,
    /// The project name contains a path separator or control character.
    #[error("project name contains an invalid character: {0:?}")]
    InvalidProjectName(String),
    /// The master volume is not finite or outside the supported range.
    #[error("master volume {0} dB is outside the supported range -96..=24")]
    MasterVolumeOutOfRange(f32),
    /// The limiter's ceiling is not finite or outside the supported range.
    #[error("limiter ceiling {0} dB is outside the supported range -12..=0")]
    LimiterCeilingOutOfRange(f32),
    /// The ID allocator would collide with existing IDs.
    #[error("next_id {next_id} must be greater than the largest allocated id {max_id}")]
    NextIdTooSmall {
        /// Allocator value.
        next_id: u64,
        /// Largest ID found in the project.
        max_id: u64,
    },
    /// The ID allocator is zero.
    #[error("next_id must be at least 1")]
    InvalidNextId,
    /// A song marker is out of order, shares an id or a tick, or has no name.
    #[error("song marker {marker}: {reason}")]
    InvalidMarker {
        /// The marker's id.
        marker: crate::MarkerId,
        /// What is wrong.
        reason: &'static str,
    },
    /// A track ID appears more than once.
    #[error("duplicate track id {0}")]
    DuplicateTrackId(TrackId),
    /// A clip ID appears more than once.
    #[error("duplicate clip id {0}")]
    DuplicateClipId(ClipId),
    /// A note ID appears more than once.
    #[error("duplicate note id {0}")]
    DuplicateNoteId(NoteId),
    /// A track name is empty.
    #[error("track {0} has an empty name")]
    EmptyTrackName(TrackId),
    /// A track parameter is outside its range.
    #[error("track {track}: {parameter} = {value} is out of range")]
    InvalidTrackParameter {
        /// Track containing the parameter.
        track: TrackId,
        /// Parameter name.
        parameter: &'static str,
        /// Invalid value.
        value: f32,
    },
    /// A group has clips, or a track's output is a return's or leads back to the track.
    #[error("track {track}: its group is invalid: {reason}")]
    InvalidGroup {
        /// The track.
        track: TrackId,
        /// What is wrong.
        reason: &'static str,
    },
    /// A send is out of range, sends to its own track, repeats a return, or is on a return.
    #[error("track {track}: send to {to} is invalid: {reason}")]
    InvalidSend {
        /// Track holding the send.
        track: TrackId,
        /// The return it sends to.
        to: TrackId,
        /// What is wrong.
        reason: &'static str,
    },
    /// An audio clip's takes or comp are inconsistent.
    #[error("clip {clip}: takes are invalid: {reason}")]
    InvalidTakes {
        /// Clip identifier.
        clip: ClipId,
        /// What is wrong.
        reason: &'static str,
    },
    /// The punch range is empty or reversed.
    #[error("punch range {0}..{1} is empty")]
    InvalidPunch(u64, u64),
    /// A non-instrument track has an instrument.
    #[error("non-instrument track {0} must not have an instrument")]
    UnexpectedInstrument(TrackId),
    /// An instrument parameter is outside its range.
    #[error("track {track}: instrument parameter {parameter} = {value} is out of range")]
    InvalidInstrumentParameter {
        /// Track containing the instrument.
        track: TrackId,
        /// Parameter name.
        parameter: &'static str,
        /// Invalid value.
        value: f32,
    },
    /// A clip name is empty.
    #[error("clip {0} has an empty name")]
    EmptyClipName(ClipId),
    /// A clip has zero length.
    #[error("clip {0} has zero length")]
    ZeroLengthClip(ClipId),
    /// The tempo or signature changes are out of order, repeat a place, or are at the start.
    #[error("the tempo or time-signature changes are out of order or at the song's start")]
    UntidySongTime,
    /// A MIDI clip's swing is outside 0..=0.75.
    #[error("clip {clip}: swing {amount} is outside 0..=0.75")]
    SwingOutOfRange {
        /// Clip identifier.
        clip: ClipId,
        /// Invalid amount.
        amount: f32,
    },
    /// A note pitch is outside 0..=127.
    #[error("note {note}: pitch {pitch} is outside 0..=127")]
    NotePitchOutOfRange {
        /// Note identifier.
        note: NoteId,
        /// Invalid pitch.
        pitch: u8,
    },
    /// A note velocity is outside 1..=127.
    #[error("note {note}: velocity {velocity} is outside 1..=127")]
    NoteVelocityOutOfRange {
        /// Note identifier.
        note: NoteId,
        /// Invalid velocity.
        velocity: u8,
    },
    /// A note's chance, ratchet or offset is out of its range.
    #[error("note {0}: chance, ratchet or offset is out of range")]
    NoteStepOutOfRange(NoteId),
    /// A note has zero duration.
    #[error("note {0} has zero duration")]
    ZeroLengthNote(NoteId),
    /// A note ends later than [`MAX_NOTE_END`].
    #[error("note {0} is too far into its clip")]
    NoteTooFar(NoteId),
    /// An audio clip has an empty source path.
    #[error("audio clip {0} has an empty source path")]
    EmptyAudioSource(ClipId),
    /// An audio clip source is absolute or uses backslashes.
    #[error("audio clip {0} source must be a relative path using '/' separators")]
    AudioSourceNotRelative(ClipId),
    /// An audio clip source escapes the project directory.
    #[error("audio clip {0} source escapes the project directory")]
    AudioSourceEscapesProject(ClipId),
    /// An audio clip source is outside `samples/` or `renders/`.
    #[error("audio clip {0} source must be inside samples/ or renders/")]
    AudioSourceOutsideAssetFolders(ClipId),
    /// An audio clip gain is outside the supported range.
    #[error("audio clip {clip}: gain {gain_db} dB is outside -96..=24")]
    AudioGainOutOfRange {
        /// Clip identifier.
        clip: ClipId,
        /// Invalid gain.
        gain_db: f32,
    },
    /// An audio clip's stretch is outside [`crate::STRETCH_RANGE`].
    #[error("audio clip {clip}: stretch {stretch} is outside 0.25..=4")]
    AudioStretchOutOfRange {
        /// Clip identifier.
        clip: ClipId,
        /// Invalid stretch.
        stretch: f64,
    },
    /// An audio clip's pitch is outside [`crate::PITCH_RANGE_SEMITONES`] either way.
    #[error("audio clip {clip}: pitch {semitones} semitones is outside -24..=24")]
    AudioPitchOutOfRange {
        /// Clip identifier.
        clip: ClipId,
        /// Invalid pitch.
        semitones: f32,
    },
    /// A MIDI clip's pitch bend or controllers are not as they must be.
    #[error("clip {clip}: its controllers are not right: {reason}")]
    InvalidControls {
        /// Clip identifier.
        clip: ClipId,
        /// What is wrong.
        reason: &'static str,
    },
    /// A track's input channel is beyond what a device can have.
    #[error("track {0}: its input channel is out of range")]
    InvalidTrackInput(TrackId),
    /// A track is played from a MIDI channel there is none of.
    #[error("track {0}: its MIDI channel is out of range")]
    InvalidTrackMidi(TrackId),
    /// A frozen track's recording does not fit it.
    #[error("track {track}: it cannot be frozen so: {reason}")]
    InvalidFreeze {
        /// Track identifier.
        track: TrackId,
        /// What is wrong.
        reason: &'static str,
    },
    /// An audio clip fade is negative or not finite.
    #[error("audio clip {clip}: fade {fade_ms} ms is invalid")]
    AudioFadeOutOfRange {
        /// Clip identifier.
        clip: ClipId,
        /// Invalid fade time.
        fade_ms: f32,
    },
}

impl Project {
    /// Validates the project and returns the first error found.
    ///
    /// The order of checks is stable: project-level fields, then tracks, then clips and notes.
    pub fn validate(&self) -> Result<(), ValidationError> {
        validate_project(self)
    }
}

/// Validates a project.
pub fn validate_project(project: &Project) -> Result<(), ValidationError> {
    validate_project_name(&project.name)?;
    validate_master(project)?;
    if !crate::SongTime::of(project).is_tidy() {
        return Err(ValidationError::UntidySongTime);
    }
    if let Err((lane, reason)) = check_lanes(&project.master_automation, None) {
        return Err(ValidationError::InvalidMasterAutomation { lane, reason });
    }

    if project.next_id == 0 {
        return Err(ValidationError::InvalidNextId);
    }
    if let Some(scale) = project.scale
        && scale.root > 11
    {
        return Err(ValidationError::InvalidScaleRoot(scale.root));
    }
    if let Some((from, to)) = project.punch
        && to <= from
    {
        return Err(ValidationError::InvalidPunch(from, to));
    }

    let mut track_ids = HashSet::new();
    let mut clip_ids = HashSet::new();
    let mut note_ids = HashSet::new();
    let mut max_id = 0_u64;

    for track in &project.tracks {
        if !track_ids.insert(track.id) {
            return Err(ValidationError::DuplicateTrackId(track.id));
        }
        max_id = max_id.max(track.id.get());
        validate_track(track, project.sample_rate)?;
        validate_automation(track)?;
        if let Some(reason) = crate::groups::fault(project, track) {
            return Err(ValidationError::InvalidGroup {
                track: track.id,
                reason,
            });
        }
        for effect in &track.effects {
            max_id = max_id.max(effect.id.get());
        }
        if track
            .input
            .is_some_and(|input| input.needs() > crate::TrackInput::MOST)
        {
            return Err(ValidationError::InvalidTrackInput(track.id));
        }
        if track.midi_from.channel.is_some_and(|channel| channel > 15) {
            return Err(ValidationError::InvalidTrackMidi(track.id));
        }
        if let Some(reason) = crate::freeze::fault(track) {
            return Err(ValidationError::InvalidFreeze {
                track: track.id,
                reason,
            });
        }
        if let Some(frozen) = &track.frozen {
            if !clip_ids.insert(frozen.clip.id) {
                return Err(ValidationError::DuplicateClipId(frozen.clip.id));
            }
            max_id = max_id.max(frozen.clip.id.get());
            validate_audio_clip(&frozen.clip)?;
        }

        for clip in &track.clips {
            if !clip_ids.insert(clip.id()) {
                return Err(ValidationError::DuplicateClipId(clip.id()));
            }
            max_id = max_id.max(clip.id().get());

            match clip {
                Clip::Midi(clip) => {
                    validate_midi_clip(clip, &mut note_ids, &mut max_id)?;
                }
                Clip::Audio(clip) => validate_audio_clip(clip)?,
            }
        }
    }

    for effect in &project.master.effects {
        max_id = max_id.max(effect.id.get());
    }

    validate_markers(&project.markers, &mut max_id)?;

    if project.next_id <= max_id {
        return Err(ValidationError::NextIdTooSmall {
            next_id: project.next_id,
            max_id,
        });
    }

    validate_settings(project)?;

    let mut controllers = HashSet::new();
    for mapping in &project.midi_map {
        if mapping.channel > 15
            || mapping.controller > 127
            || !controllers.insert((mapping.channel, mapping.controller))
        {
            return Err(ValidationError::InvalidMidiMapping {
                channel: mapping.channel,
                controller: mapping.controller,
            });
        }
    }

    Ok(())
}

/// Markers: sorted by tick with at most one on a tick, ids not used twice, names not
/// blank (as for tracks). Their ids count towards `max_id`.
fn validate_markers(markers: &[crate::Marker], max_id: &mut u64) -> Result<(), ValidationError> {
    let mut ids = HashSet::new();
    let mut last: Option<u64> = None;
    for marker in markers {
        let reason = if !ids.insert(marker.id) {
            Some("its id is used twice")
        } else if last.is_some_and(|last| marker.tick <= last) {
            Some("markers must be sorted, at most one on a tick")
        } else if marker.name.trim().is_empty() {
            Some("its name is empty")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(ValidationError::InvalidMarker {
                marker: marker.id,
                reason,
            });
        }
        last = Some(marker.tick);
        *max_id = (*max_id).max(marker.id.get());
    }
    Ok(())
}

fn validate_project_name(name: &str) -> Result<(), ValidationError> {
    if name.trim().is_empty() {
        return Err(ValidationError::EmptyProjectName);
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return Err(ValidationError::InvalidProjectName(name.to_owned()));
    }
    if name
        .chars()
        .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return Err(ValidationError::InvalidProjectName(name.to_owned()));
    }
    Ok(())
}

fn validate_master(project: &Project) -> Result<(), ValidationError> {
    let volume = project.master.volume_db;
    if !volume.is_finite() || !(-96.0..=24.0).contains(&volume) {
        return Err(ValidationError::MasterVolumeOutOfRange(volume));
    }
    let ceiling = project.master.limiter_ceiling_db;
    if !ceiling.is_finite() || !(-12.0..=0.0).contains(&ceiling) {
        return Err(ValidationError::LimiterCeilingOutOfRange(ceiling));
    }
    Ok(())
}

fn validate_automation(track: &Track) -> Result<(), ValidationError> {
    check_lanes(&track.automation, Some(track.id)).map_err(|(lane, reason)| {
        ValidationError::InvalidAutomation {
            track: track.id,
            lane,
            reason,
        }
    })
}

/// Checks lanes that belong to `owner` (a track, or the master for `None`): the failing
/// lane's index and why.
fn check_lanes(
    lanes: &[crate::AutomationLane],
    owner: Option<TrackId>,
) -> Result<(), (usize, &'static str)> {
    let mut params = HashSet::new();
    for (lane, automation) in lanes.iter().enumerate() {
        if automation.param.track() != owner {
            return Err((
                lane,
                if owner.is_some() {
                    "its parameter is another track's"
                } else {
                    "its parameter is not the master's"
                },
            ));
        }
        if !params.insert(automation.param) {
            return Err((lane, "another lane has its parameter"));
        }
        if automation
            .points
            .iter()
            .any(|point| !point.value.is_finite())
        {
            return Err((lane, "a value is not finite"));
        }
        if automation
            .points
            .iter()
            .any(|point| !point.curve.is_finite() || point.curve.abs() > 1.0)
        {
            return Err((lane, "a curve is not between -1 and 1"));
        }
        if automation
            .points
            .windows(2)
            .any(|pair| pair[0].tick >= pair[1].tick)
        {
            return Err((lane, "its points are out of order"));
        }
    }
    Ok(())
}

fn validate_track(track: &Track, sample_rate: SampleRate) -> Result<(), ValidationError> {
    if track.name.trim().is_empty() {
        return Err(ValidationError::EmptyTrackName(track.id));
    }
    if !track.volume_db.is_finite() || !(-96.0..=24.0).contains(&track.volume_db) {
        return Err(ValidationError::InvalidTrackParameter {
            track: track.id,
            parameter: "volume_db",
            value: track.volume_db,
        });
    }
    if !track.pan.is_finite() || !(-1.0..=1.0).contains(&track.pan) {
        return Err(ValidationError::InvalidTrackParameter {
            track: track.id,
            parameter: "pan",
            value: track.pan,
        });
    }

    let mut sent = HashSet::new();
    for send in &track.sends {
        let invalid = |reason| ValidationError::InvalidSend {
            track: track.id,
            to: send.to,
            reason,
        };
        if track.kind == TrackKind::Bus {
            return Err(invalid("a return track has no sends"));
        }
        if send.to == track.id {
            return Err(invalid("a track cannot send to itself"));
        }
        if !sent.insert(send.to) {
            return Err(invalid("more than one send to the same return"));
        }
        if !send.level_db.is_finite()
            || !(crate::SEND_OFF_DB..=crate::SEND_MAX_DB).contains(&send.level_db)
        {
            return Err(invalid("level out of range"));
        }
    }

    match (track.kind, &track.instrument) {
        // An empty track (Add track): its patterns wait for an instrument from the browser.
        (TrackKind::Instrument, None) => {}
        (TrackKind::Instrument, Some(instrument)) => {
            validate_instrument(track.id, instrument, sample_rate)?;
        }
        (TrackKind::Audio | TrackKind::Bus | TrackKind::Group, Some(_)) => {
            return Err(ValidationError::UnexpectedInstrument(track.id));
        }
        (TrackKind::Audio | TrackKind::Bus | TrackKind::Group, None) => {}
    }

    Ok(())
}

/// Piano and effect settings must lie in their parameters' ranges; effect ids are unique.
fn validate_settings(project: &Project) -> Result<(), ValidationError> {
    use crate::{EffectParam, Instrument, Param, PianoParam};
    let mut ids = HashSet::new();
    let chains = project
        .tracks
        .iter()
        .map(|track| (track.id, track.instrument.as_ref(), &track.effects))
        .chain([(TrackId::MASTER, None, &project.master.effects)]);
    for (owner, instrument, effects) in chains {
        let mut params: Vec<Param> = Vec::new();
        if let Some(Instrument::Piano(_)) = instrument {
            params.extend(PianoParam::ALL.map(|p| Param::Piano(owner, p)));
        }
        for effect in effects {
            if !ids.insert(effect.id) {
                return Err(ValidationError::InvalidEffect(effect.id.get()));
            }
            if let crate::EffectKind::Plugin(plugin) = &effect.kind {
                validate_plugin(owner, plugin)?;
            }
            params.extend(
                EffectParam::of(&effect.kind)
                    .iter()
                    .map(|p| Param::Effect(owner, effect.id, *p)),
            );
        }
        for param in params {
            let spec = param.spec();
            let value = param.get(project).unwrap_or(f64::NAN);
            // Stored as f32: allow its rounding at the ends.
            let slack = (spec.max - spec.min).abs() * 1.0e-6;
            if !(value >= spec.min - slack && value <= spec.max + slack) {
                return Err(ValidationError::InvalidInstrumentParameter {
                    track: owner,
                    parameter: param.label(),
                    value: value as f32,
                });
            }
        }
    }
    Ok(())
}

fn validate_plugin(track: TrackId, plugin: &crate::PluginDevice) -> Result<(), ValidationError> {
    if plugin.plugin_id.trim().is_empty() {
        return Err(ValidationError::InvalidPlugin {
            track,
            reason: "no plugin id",
        });
    }
    let base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    if plugin
        .state
        .as_deref()
        .is_some_and(|state| !state.chars().all(base64))
    {
        return Err(ValidationError::InvalidPlugin {
            track,
            reason: "state is not base64",
        });
    }
    Ok(())
}

fn validate_instrument(
    track: TrackId,
    instrument: &Instrument,
    sample_rate: SampleRate,
) -> Result<(), ValidationError> {
    match instrument {
        Instrument::Subtractive(settings) => {
            validate_oscillator(track, &settings.oscillator)?;
            validate_filter(track, &settings.filter, sample_rate)?;
            validate_envelope(track, "amp_envelope", &settings.amp_envelope)?;
            validate_envelope(track, "filter_envelope", &settings.filter_envelope)?;
            validate_instrument_value(track, "gain_db", f64::from(settings.gain_db), -60.0, 12.0)?;
            if !(1..=64).contains(&settings.polyphony) {
                return Err(ValidationError::InvalidInstrumentParameter {
                    track,
                    parameter: "polyphony",
                    value: f32::from(settings.polyphony),
                });
            }
        }
        Instrument::Drums(drums) => validate_drums(track, drums)?,
        // Checked against the parameter ranges in `validate_settings`.
        Instrument::Piano(_) => {}
        Instrument::Plugin(plugin) => validate_plugin(track, plugin)?,
        Instrument::Sampler(sampler) => {
            // No sample is a sampler still waiting for one, as the browser adds it.
            if sampler.root > 127 {
                return Err(ValidationError::InvalidInstrumentParameter {
                    track,
                    parameter: "root",
                    value: f32::from(sampler.root),
                });
            }
            validate_instrument_value(track, "tune", f64::from(sampler.tune), -24.0, 24.0)?;
            validate_instrument_value(track, "start", f64::from(sampler.start), 0.0, 1.0)?;
            validate_instrument_value(
                track,
                "end",
                f64::from(sampler.end),
                f64::from(sampler.start),
                1.0,
            )?;
            validate_instrument_value(track, "gain_db", f64::from(sampler.gain_db), -60.0, 12.0)?;
            if sampler.low_key > sampler.high_key || sampler.high_key > 127 {
                return Err(ValidationError::InvalidInstrumentParameter {
                    track,
                    parameter: "low_key",
                    value: f32::from(sampler.low_key),
                });
            }
            let rising = sampler.slices.windows(2).all(|pair| pair[0] < pair[1]);
            let inside = sampler
                .slices
                .iter()
                .all(|at| at.is_finite() && (0.0..1.0).contains(at));
            if sampler.slices.len() > crate::MAX_SLICES || !rising || !inside {
                return Err(ValidationError::InvalidInstrumentParameter {
                    track,
                    parameter: "slices",
                    value: sampler.slices.len() as f32,
                });
            }
            validate_instrument_value(
                track,
                "slice_key",
                f64::from(sampler.first_slice_key()),
                0.0,
                f64::from(crate::MAX_FIRST_SLICE_KEY),
            )?;
            validate_instrument_value(
                track,
                "slice_sensitivity",
                f64::from(sampler.slice_sensitivity),
                0.0,
                1.0,
            )?;
            validate_instrument_value(
                track,
                "slice_count",
                f64::from(sampler.slice_count),
                2.0,
                crate::MAX_SLICES as f64,
            )?;
            validate_instrument_value(
                track,
                "attack_ms",
                f64::from(sampler.attack_ms),
                0.0,
                20_000.0,
            )?;
            validate_instrument_value(
                track,
                "release_ms",
                f64::from(sampler.release_ms),
                0.0,
                20_000.0,
            )?;
        }
    }
    Ok(())
}

fn validate_drums(track: TrackId, drums: &crate::DrumSettings) -> Result<(), ValidationError> {
    if drums.pads.is_empty() || drums.pads.len() > crate::MAX_DRUM_PADS {
        return Err(ValidationError::InvalidInstrumentParameter {
            track,
            parameter: "pads",
            value: drums.pads.len() as f32,
        });
    }
    for (index, pad) in drums.pads.iter().enumerate() {
        if pad.pitch > 127
            || drums.pads[..index]
                .iter()
                .any(|other| other.pitch == pad.pitch)
        {
            return Err(ValidationError::InvalidInstrumentParameter {
                track,
                parameter: "pads.pitch",
                value: f32::from(pad.pitch),
            });
        }
        validate_instrument_value(track, "pads.level_db", f64::from(pad.level_db), -60.0, 12.0)?;
        validate_instrument_value(track, "pads.tune", f64::from(pad.tune), -24.0, 24.0)?;
        validate_instrument_value(track, "pads.decay", f64::from(pad.decay), 0.1, 4.0)?;
        validate_instrument_value(track, "pads.pan", f64::from(pad.pan), -1.0, 1.0)?;
        if let Some(group) = pad.choke {
            validate_instrument_value(
                track,
                "pads.choke",
                f64::from(group),
                1.0,
                f64::from(crate::CHOKE_GROUPS),
            )?;
        }
    }
    Ok(())
}

fn validate_oscillator(
    track: TrackId,
    oscillator: &OscillatorSettings,
) -> Result<(), ValidationError> {
    if !(-4..=4).contains(&oscillator.octave) {
        return Err(ValidationError::InvalidInstrumentParameter {
            track,
            parameter: "oscillator.octave",
            value: f32::from(oscillator.octave),
        });
    }
    validate_instrument_value(
        track,
        "oscillator.detune_cents",
        f64::from(oscillator.detune_cents),
        -100.0,
        100.0,
    )?;
    validate_instrument_value(
        track,
        "oscillator.pulse_width",
        f64::from(oscillator.pulse_width),
        0.05,
        0.95,
    )
}

fn validate_filter(
    track: TrackId,
    filter: &FilterSettings,
    sample_rate: SampleRate,
) -> Result<(), ValidationError> {
    let max_cutoff = sample_rate.nyquist().min(20_000.0);
    validate_instrument_value(
        track,
        "filter.cutoff_hz",
        f64::from(filter.cutoff_hz),
        20.0,
        max_cutoff,
    )?;
    validate_instrument_value(
        track,
        "filter.resonance",
        f64::from(filter.resonance),
        0.1,
        10.0,
    )?;
    validate_instrument_value(
        track,
        "filter.env_amount",
        f64::from(filter.env_amount),
        -1.0,
        1.0,
    )
}

fn validate_envelope(
    track: TrackId,
    name: &'static str,
    envelope: &EnvelopeSettings,
) -> Result<(), ValidationError> {
    validate_instrument_value(
        track,
        match name {
            "amp_envelope" => "amp_envelope.attack_ms",
            _ => "filter_envelope.attack_ms",
        },
        f64::from(envelope.attack_ms),
        0.0,
        60_000.0,
    )?;
    validate_instrument_value(
        track,
        match name {
            "amp_envelope" => "amp_envelope.decay_ms",
            _ => "filter_envelope.decay_ms",
        },
        f64::from(envelope.decay_ms),
        0.0,
        60_000.0,
    )?;
    validate_instrument_value(
        track,
        match name {
            "amp_envelope" => "amp_envelope.sustain",
            _ => "filter_envelope.sustain",
        },
        f64::from(envelope.sustain),
        0.0,
        1.0,
    )?;
    validate_instrument_value(
        track,
        match name {
            "amp_envelope" => "amp_envelope.release_ms",
            _ => "filter_envelope.release_ms",
        },
        f64::from(envelope.release_ms),
        0.0,
        60_000.0,
    )
}

fn validate_instrument_value(
    track: TrackId,
    parameter: &'static str,
    value: f64,
    min: f64,
    max: f64,
) -> Result<(), ValidationError> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(ValidationError::InvalidInstrumentParameter {
            track,
            parameter,
            value: value as f32,
        });
    }
    Ok(())
}

/// The latest tick a note may end at: far beyond any song, and safe to calculate with.
pub const MAX_NOTE_END: u64 = u64::MAX / 4;

fn validate_midi_clip(
    clip: &MidiClip,
    note_ids: &mut HashSet<NoteId>,
    max_id: &mut u64,
) -> Result<(), ValidationError> {
    validate_clip_header(clip.id, &clip.name, clip.length_ticks)?;
    let amount = clip.swing.amount;
    if !amount.is_finite() || !(0.0..=crate::Swing::MAX).contains(&amount) {
        return Err(ValidationError::SwingOutOfRange {
            clip: clip.id,
            amount,
        });
    }

    if let Some(reason) = crate::controls::fault(&clip.controls) {
        return Err(ValidationError::InvalidControls {
            clip: clip.id,
            reason,
        });
    }

    for note in clip.notes.iter() {
        if !note_ids.insert(note.id) {
            return Err(ValidationError::DuplicateNoteId(note.id));
        }
        *max_id = (*max_id).max(note.id.get());

        if note.pitch > 127 {
            return Err(ValidationError::NotePitchOutOfRange {
                note: note.id,
                pitch: note.pitch,
            });
        }
        if note.velocity == 0 || note.velocity > 127 {
            return Err(ValidationError::NoteVelocityOutOfRange {
                note: note.id,
                velocity: note.velocity,
            });
        }
        if note.chance > 100
            || !(1..=crate::model::MAX_RATCHET).contains(&note.ratchet)
            || note.offset.abs() > crate::model::MAX_NOTE_OFFSET
        {
            return Err(ValidationError::NoteStepOutOfRange(note.id));
        }
        if note.duration_ticks == 0 {
            return Err(ValidationError::ZeroLengthNote(note.id));
        }
        // Notes past the clip's end are fine: they are kept, and not played.
        if note.start_tick.saturating_add(note.duration_ticks) > MAX_NOTE_END {
            return Err(ValidationError::NoteTooFar(note.id));
        }
    }

    Ok(())
}

fn validate_audio_clip(clip: &AudioClip) -> Result<(), ValidationError> {
    validate_clip_header(clip.id, &clip.name, clip.length_ticks)?;
    validate_audio_source(clip.id, &clip.source)?;
    for take in &clip.takes {
        validate_audio_source(clip.id, &take.source)?;
    }
    let takes = |reason| ValidationError::InvalidTakes {
        clip: clip.id,
        reason,
    };
    if clip.takes.is_empty() && !clip.comp.is_empty() {
        return Err(takes("a comp without takes"));
    }
    if !clip.takes.is_empty() {
        if clip.comp.first().is_none_or(|first| first.from_tick != 0) {
            return Err(takes("the comp does not start at the clip's start"));
        }
        if clip
            .comp
            .iter()
            .any(|segment| segment.take as usize >= clip.takes.len())
        {
            return Err(takes("the comp names a take that does not exist"));
        }
        if clip
            .comp
            .windows(2)
            .any(|pair| pair[0].from_tick >= pair[1].from_tick)
        {
            return Err(takes("the comp is out of order"));
        }
        if !clip.takes_in_step() {
            return Err(takes("the clip's source does not match its comp"));
        }
    }
    if !clip.gain_db.is_finite() || !(-96.0..=24.0).contains(&clip.gain_db) {
        return Err(ValidationError::AudioGainOutOfRange {
            clip: clip.id,
            gain_db: clip.gain_db,
        });
    }
    for point in &clip.gain_points {
        if !point.db.is_finite()
            || !(crate::GAIN_POINT_FLOOR_DB..=crate::GAIN_POINT_CEILING_DB).contains(&point.db)
        {
            return Err(ValidationError::AudioGainOutOfRange {
                clip: clip.id,
                gain_db: point.db,
            });
        }
    }
    let (shortest, longest) = crate::STRETCH_RANGE;
    if !clip.stretch.is_finite() || !(shortest..=longest).contains(&clip.stretch) {
        return Err(ValidationError::AudioStretchOutOfRange {
            clip: clip.id,
            stretch: clip.stretch,
        });
    }
    for take in &clip.takes {
        // At a limit, rounding may put the product a hair past it.
        let stretch = clip.stretch * take.stretch;
        if !stretch.is_finite() || !(shortest - 1e-6..=longest + 1e-6).contains(&stretch) {
            return Err(ValidationError::AudioStretchOutOfRange {
                clip: clip.id,
                stretch,
            });
        }
    }
    let reach = crate::PITCH_RANGE_SEMITONES;
    if !clip.pitch_semitones.is_finite() || !(-reach..=reach).contains(&clip.pitch_semitones) {
        return Err(ValidationError::AudioPitchOutOfRange {
            clip: clip.id,
            semitones: clip.pitch_semitones,
        });
    }
    let crossfade = clip.crossfade.ms;
    // Any length: playback limits it by the clips and the file.
    if !crossfade.is_finite() || crossfade < 0.0 {
        return Err(ValidationError::AudioFadeOutOfRange {
            clip: clip.id,
            fade_ms: crossfade,
        });
    }
    for fade in [clip.fade_in_ms, clip.fade_out_ms] {
        if !fade.is_finite() || fade < 0.0 {
            return Err(ValidationError::AudioFadeOutOfRange {
                clip: clip.id,
                fade_ms: fade,
            });
        }
    }
    Ok(())
}

fn validate_clip_header(id: ClipId, name: &str, length_ticks: u64) -> Result<(), ValidationError> {
    if name.trim().is_empty() {
        return Err(ValidationError::EmptyClipName(id));
    }
    if length_ticks == 0 {
        return Err(ValidationError::ZeroLengthClip(id));
    }
    Ok(())
}

fn validate_audio_source(id: ClipId, source: &str) -> Result<(), ValidationError> {
    if source.trim().is_empty() {
        return Err(ValidationError::EmptyAudioSource(id));
    }
    if source.contains('\\') || source.contains('\0') {
        return Err(ValidationError::AudioSourceNotRelative(id));
    }

    let path = Path::new(source);
    // A file linked where it is: the project has no folder to copy it into yet.
    if path.is_absolute() {
        return Ok(());
    }

    let mut components = path.components();
    let first = components.next();
    let first_is_asset_folder = matches!(
        first,
        Some(Component::Normal(folder)) if folder == "samples" || folder == "renders"
    );
    if !first_is_asset_folder {
        return Err(ValidationError::AudioSourceOutsideAssetFolders(id));
    }

    for component in components {
        if !matches!(component, Component::Normal(_)) {
            return Err(ValidationError::AudioSourceEscapesProject(id));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TrackId;
    use crate::model::{
        Clip, EnvelopeSettings, FilterKind, MidiClip, Note, OscillatorSettings,
        SubtractiveSettings, Waveform,
    };
    use crate::time::Tempo;

    fn base_project() -> Project {
        Project::new(
            "Validation",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    #[test]
    fn markers_must_be_sorted_unique_and_named() {
        let marker = |id: u64, tick: u64, name: &str| crate::Marker {
            id: crate::MarkerId::new(id),
            tick,
            name: name.to_owned(),
            color: None,
        };
        let with = |markers: Vec<crate::Marker>| {
            let mut project = base_project();
            project.markers = markers;
            project.next_id = 10;
            project.validate()
        };
        assert_eq!(
            with(vec![marker(1, 0, "Intro"), marker(2, 960, "Verse")]),
            Ok(())
        );
        let invalid = |result: Result<(), ValidationError>| {
            matches!(result, Err(ValidationError::InvalidMarker { .. }))
        };
        assert!(invalid(with(vec![marker(1, 960, "A"), marker(2, 0, "B")])));
        assert!(invalid(with(vec![marker(1, 0, "A"), marker(2, 0, "B")])));
        assert!(invalid(with(vec![marker(1, 0, "A"), marker(1, 960, "B")])));
        assert!(invalid(with(vec![marker(1, 0, " ")])));
        // Their ids count: next_id must be past them.
        let mut project = base_project();
        project.markers = vec![marker(40, 0, "Intro")];
        project.next_id = 5;
        assert!(matches!(
            project.validate(),
            Err(ValidationError::NextIdTooSmall { .. })
        ));
    }

    fn valid_instrument_track() -> Track {
        let mut track = Track::instrument(
            TrackId::new(1),
            "Lead",
            Instrument::Subtractive(SubtractiveSettings::default()),
        );
        track
            .clips
            .push(Clip::Midi(MidiClip::new(ClipId::new(2), "Clip", 0, 3_840)));
        track
    }

    #[test]
    fn a_plugin_device_round_trips_and_bad_ones_are_rejected() {
        let mut project = base_project();
        let mut track = valid_instrument_track();
        let mut device = crate::PluginDevice::new("org.example.synth", "Example");
        device.state = Some("AAEC/w==".into());
        track.instrument = Some(Instrument::Plugin(device.clone()));
        project.tracks.push(track.into());
        project.next_id = 3;
        project.validate().expect("valid plugin");
        let json = serde_json::to_string(&project).expect("serialize");
        let back: Project = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.tracks[0].instrument, Some(Instrument::Plugin(device)));

        let mut bad = project.clone();
        if let Some(Instrument::Plugin(device)) =
            &mut std::sync::Arc::make_mut(&mut bad.tracks[0]).instrument
        {
            device.state = Some("not base64!".into());
        }
        assert!(matches!(
            bad.validate(),
            Err(ValidationError::InvalidPlugin { .. })
        ));
        let mut bad = project;
        if let Some(Instrument::Plugin(device)) =
            &mut std::sync::Arc::make_mut(&mut bad.tracks[0]).instrument
        {
            device.plugin_id = " ".into();
        }
        assert!(matches!(
            bad.validate(),
            Err(ValidationError::InvalidPlugin { .. })
        ));
    }

    #[test]
    fn sends_round_trip_old_tracks_save_as_before_and_bad_sends_are_rejected() {
        use crate::model::{TrackKind, TrackSend};
        let mut project = base_project();
        project.tracks.push(valid_instrument_track().into());
        project
            .tracks
            .push(Track::new(TrackId::new(3), "Reverb", TrackKind::Bus).into());
        project.next_id = 4;
        let plain = serde_json::to_string(&project).expect("serialize");
        assert!(
            !plain.contains("sends"),
            "no sends: nothing new in the file"
        );

        let send = TrackSend {
            to: TrackId::new(3),
            level_db: -6.0,
            pre_fader: true,
        };
        std::sync::Arc::make_mut(&mut project.tracks[0])
            .sends
            .push(send);
        project.validate().expect("valid send");
        let json = serde_json::to_string(&project).expect("serialize");
        let back: Project = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.tracks[0].sends, vec![send]);

        let bad = |change: &dyn Fn(&mut Project)| {
            let mut bad = project.clone();
            change(&mut bad);
            matches!(bad.validate(), Err(ValidationError::InvalidSend { .. }))
        };
        assert!(bad(&|p| std::sync::Arc::make_mut(&mut p.tracks[0]).sends
            [0]
        .level_db = 7.0));
        assert!(bad(&|p| {
            let track = std::sync::Arc::make_mut(&mut p.tracks[0]);
            track.sends.push(track.sends[0]);
        }));
        assert!(bad(&|p| std::sync::Arc::make_mut(&mut p.tracks[0]).sends
            [0]
        .to = TrackId::new(1)));
        assert!(bad(&|p| std::sync::Arc::make_mut(&mut p.tracks[1])
            .sends
            .push(TrackSend {
                to: TrackId::new(1),
                level_db: 0.0,
                pre_fader: false,
            })));
    }

    #[test]
    fn valid_project_passes() {
        let mut project = base_project();
        project.tracks.push(valid_instrument_track().into());
        project.next_id = 3;
        project.validate().expect("valid project");
    }

    #[test]
    fn empty_name_is_rejected() {
        let mut project = base_project();
        project.name = "   ".into();
        assert_eq!(project.validate(), Err(ValidationError::EmptyProjectName));
    }

    #[test]
    fn path_separator_in_name_is_rejected() {
        let mut project = base_project();
        project.name = "a/b".into();
        assert!(matches!(
            project.validate(),
            Err(ValidationError::InvalidProjectName(_))
        ));
    }

    #[test]
    fn duplicate_track_id_is_rejected() {
        let mut project = base_project();
        project.tracks.push(valid_instrument_track().into());
        project.tracks.push(valid_instrument_track().into());
        project.next_id = 3;
        assert_eq!(
            project.validate(),
            Err(ValidationError::DuplicateTrackId(TrackId::new(1)))
        );
    }

    #[test]
    fn an_instrument_track_may_wait_for_its_instrument() {
        let mut project = base_project();
        let mut track = Track::new(TrackId::new(1), "Empty", TrackKind::Instrument);
        track
            .clips
            .push(Clip::Midi(MidiClip::new(ClipId::new(2), "Clip", 0, 3_840)));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert_eq!(project.validate(), Ok(()));
    }

    #[test]
    fn notes_past_the_clip_end_are_kept_but_not_absurdly_far() {
        let mut project = base_project();
        let mut track = valid_instrument_track();
        if let Some(Clip::Midi(clip)) = track.clips.first_mut() {
            std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
                NoteId::new(3),
                69,
                100,
                3_800,
                100,
            ));
        }
        project.tracks.push(track.into());
        project.next_id = 4;
        assert_eq!(project.validate(), Ok(()));
        if let Some(Clip::Midi(clip)) = std::sync::Arc::make_mut(&mut project.tracks[0])
            .clips
            .first_mut()
        {
            let notes = std::sync::Arc::make_mut(&mut clip.notes);
            notes.last_mut().expect("a note").start_tick = u64::MAX;
        }
        assert_eq!(
            project.validate(),
            Err(ValidationError::NoteTooFar(NoteId::new(3)))
        );
    }

    #[test]
    fn invalid_pitch_is_rejected() {
        let mut project = base_project();
        let mut track = valid_instrument_track();
        if let Some(Clip::Midi(clip)) = track.clips.first_mut() {
            std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
                NoteId::new(3),
                200,
                100,
                0,
                100,
            ));
        }
        project.tracks.push(track.into());
        project.next_id = 4;
        assert_eq!(
            project.validate(),
            Err(ValidationError::NotePitchOutOfRange {
                note: NoteId::new(3),
                pitch: 200,
            })
        );
    }

    #[test]
    fn next_id_must_cover_existing_ids() {
        let mut project = base_project();
        project.tracks.push(valid_instrument_track().into());
        project.next_id = 2;
        assert_eq!(
            project.validate(),
            Err(ValidationError::NextIdTooSmall {
                next_id: 2,
                max_id: 2,
            })
        );
    }

    #[test]
    fn a_controller_is_bound_once() {
        use crate::{MidiMapping, Param};
        let mut project = base_project();
        project.midi_map = vec![
            MidiMapping {
                channel: 0,
                controller: 21,
                param: Param::MasterVolume,
            },
            MidiMapping {
                channel: 1,
                controller: 21,
                param: Param::MasterLimiter,
            },
        ];
        assert_eq!(project.validate(), Ok(()));
        project.midi_map[1].channel = 0;
        assert_eq!(
            project.validate(),
            Err(ValidationError::InvalidMidiMapping {
                channel: 0,
                controller: 21
            })
        );
    }

    #[test]
    fn audio_sources_may_be_linked_by_absolute_path() {
        let mut project = base_project();
        let mut track = Track::new(TrackId::new(1), "Audio", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip {
            id: ClipId::new(2),
            name: "Loop".into(),
            start_tick: 0,
            length_ticks: 3_840,
            source: "/home/me/Music/Justice/Samples/loop.wav".into(),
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
        }));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert_eq!(project.validate(), Ok(()));
    }

    #[test]
    fn audio_source_traversal_is_rejected() {
        let mut project = base_project();
        let mut track = Track::new(TrackId::new(1), "Audio", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip {
            id: ClipId::new(2),
            name: "Bad".into(),
            start_tick: 0,
            length_ticks: 3_840,
            source: "samples/../../etc/passwd".into(),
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
        }));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert_eq!(
            project.validate(),
            Err(ValidationError::AudioSourceEscapesProject(ClipId::new(2)))
        );
    }

    #[test]
    fn audio_source_outside_asset_folders_is_rejected() {
        let mut project = base_project();
        let mut track = Track::new(TrackId::new(1), "Audio", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip {
            id: ClipId::new(2),
            name: "Bad".into(),
            start_tick: 0,
            length_ticks: 3_840,
            source: "other/file.wav".into(),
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
        }));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert_eq!(
            project.validate(),
            Err(ValidationError::AudioSourceOutsideAssetFolders(
                ClipId::new(2)
            ))
        );
    }

    #[test]
    fn envelope_and_filter_ranges_are_checked() {
        let mut project = base_project();
        let settings = SubtractiveSettings {
            amp_envelope: EnvelopeSettings {
                attack_ms: -1.0,
                ..EnvelopeSettings::default()
            },
            ..SubtractiveSettings::default()
        };
        let mut track =
            Track::instrument(TrackId::new(1), "Lead", Instrument::Subtractive(settings));
        track
            .clips
            .push(Clip::Midi(MidiClip::new(ClipId::new(2), "Clip", 0, 3_840)));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert!(matches!(
            project.validate(),
            Err(ValidationError::InvalidInstrumentParameter { .. })
        ));

        let mut project = base_project();
        let settings = SubtractiveSettings {
            filter: FilterSettings {
                kind: FilterKind::LowPass,
                cutoff_hz: 30_000.0,
                ..FilterSettings::default()
            },
            ..SubtractiveSettings::default()
        };
        let mut track =
            Track::instrument(TrackId::new(1), "Lead", Instrument::Subtractive(settings));
        track
            .clips
            .push(Clip::Midi(MidiClip::new(ClipId::new(2), "Clip", 0, 3_840)));
        project.tracks.push(track.into());
        project.next_id = 3;
        assert!(matches!(
            project.validate(),
            Err(ValidationError::InvalidInstrumentParameter { .. })
        ));
    }

    #[test]
    fn oscillator_defaults_are_valid() {
        let oscillator = OscillatorSettings {
            waveform: Waveform::Sine,
            ..OscillatorSettings::default()
        };
        assert!(validate_oscillator(TrackId::new(1), &oscillator).is_ok());
    }
}
