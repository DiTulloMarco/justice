//! Undoable project edits.
//!
//! Every change to a [`Project`] made by the user is an [`Edit`] carrying both the value before
//! and after the change, so it can be applied and reverted deterministically. [`History`] keeps
//! the undo and redo stacks, coalesces continuous gestures (a tempo drag is one undo step, not
//! one per pixel) and tracks whether the project differs from its last save.

use crate::{ClipId, Monitor, Note, Param, Project, Tempo, TimeSignature, Track, TrackId};
use justice_i18n::msg;
use std::sync::Arc;

/// Where an edit acted, for its name in the undo history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// One bar, counted from 1.
    Bar(u64),
    /// The first and last bar, counted from 1.
    Bars(u64, u64),
    /// The one track it changed, by name.
    Track(String),
}

/// A step of the history: its label (English, compared by code) and where it acted.
pub type Step = (&'static str, Option<Place>);

/// A single, invertible change to a project.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Change the project tempo.
    SetTempo {
        /// Tempo before the edit.
        before: Tempo,
        /// Tempo after the edit.
        after: Tempo,
        /// What it does to the audio clips ([`crate::arrange::follow_tempo`]), as a
        /// [`Edit::SetTracks`]; `None` when there are none.
        clips: Option<Box<Edit>>,
    },
    /// Change the project time signature.
    SetTimeSignature {
        /// Signature before the edit.
        before: TimeSignature,
        /// Signature after the edit.
        after: TimeSignature,
    },
    /// Mute or unmute a track.
    SetTrackMute {
        /// Target track.
        track: TrackId,
        /// State before the edit.
        before: bool,
        /// State after the edit.
        after: bool,
    },
    /// Change when a track hears the audio input.
    SetTrackMonitor {
        /// Target track.
        track: TrackId,
        /// Setting before the edit.
        before: Monitor,
        /// Setting after the edit.
        after: Monitor,
    },
    /// Change what an audio track hears and records.
    SetTrackInput {
        /// Target track.
        track: TrackId,
        /// Input before the edit.
        before: Option<crate::TrackInput>,
        /// Input after the edit.
        after: Option<crate::TrackInput>,
    },
    /// Change the keyboard and the channel an instrument track is played from.
    SetTrackMidi {
        /// Target track.
        track: TrackId,
        /// Setting before the edit.
        before: crate::MidiFrom,
        /// Setting after the edit.
        after: crate::MidiFrom,
    },
    /// Set or clear the punch range.
    SetPunch {
        /// Range before the edit.
        before: Option<(u64, u64)>,
        /// Range after the edit.
        after: Option<(u64, u64)>,
    },
    /// Solo or unsolo a track.
    SetTrackSolo {
        /// Target track.
        track: TrackId,
        /// State before the edit.
        before: bool,
        /// State after the edit.
        after: bool,
    },
    /// Change a knob, fader or selector value ([`Param`]).
    SetParam {
        /// Target parameter.
        param: Param,
        /// Value before the edit.
        before: f64,
        /// Value after the edit.
        after: f64,
    },
    /// Change several parameters at once, as one step: linked controls in a plug-in's
    /// editor. Each is (parameter, before, after); they are set in order, and undone in
    /// reverse.
    SetParams {
        /// What the step is called ("Plug-in Controls").
        label: &'static str,
        /// The parameters and their values.
        changes: Arc<Vec<(Param, f64, f64)>>,
    },
    /// Replace a MIDI clip's notes: drawing, moving, resizing, deleting, velocity. Both lists
    /// are shared, so a step costs two pointers however many notes the clip holds.
    SetNotes {
        /// Track holding the clip.
        track: TrackId,
        /// Target clip.
        clip: ClipId,
        /// What the change was, for the undo menu ("Move Notes").
        label: &'static str,
        /// Notes before the edit.
        before: Arc<Vec<Note>>,
        /// Notes after the edit.
        after: Arc<Vec<Note>>,
        /// The clip's length before and after: drawing or moving notes past its end grows it.
        length: (u64, u64),
    },
    /// Replaces the track list: adding, removing or reordering tracks, and adding, moving,
    /// resizing or removing clips. Tracks are shared, so both lists cost a pointer per track.
    SetTracks {
        /// What the change was, for the undo menu ("Move Clip").
        label: &'static str,
        /// Tracks before the edit.
        before: Vec<Arc<Track>>,
        /// Tracks after the edit.
        after: Vec<Arc<Track>>,
    },
    /// Adds or removes a stretch of the song's time ([`crate::sections`]): what lies after it
    /// moves on every track, with the automation and the punch range.
    SetTime {
        /// What it does to the tracks, as an [`Edit::SetTracks`]; its label is this edit's.
        tracks: Box<Edit>,
        /// The master's automation before the edit.
        master_before: Vec<crate::AutomationLane>,
        /// The master's automation after the edit.
        master_after: Vec<crate::AutomationLane>,
        /// The punch range before the edit.
        punch_before: Option<(u64, u64)>,
        /// The punch range after the edit.
        punch_after: Option<(u64, u64)>,
        /// The stretch of time it adds, removes or copies, in ticks, for its name in the
        /// history ("Delete Time, bars 21–24").
        range: (u64, u64),
        /// The song markers before the edit; they move with the time.
        markers_before: Arc<Vec<crate::Marker>>,
        /// The song markers after the edit.
        markers_after: Arc<Vec<crate::Marker>>,
        /// The tempo and signature changes before the edit; they move with the time too.
        time_before: Arc<crate::SongTime>,
        /// The tempo and signature changes after the edit.
        time_after: Arc<crate::SongTime>,
    },
    /// Replaces the MIDI controller bindings (MIDI Learn).
    SetMidiMap {
        /// What the change was ("Learn MIDI").
        label: &'static str,
        /// Bindings before the edit.
        before: Vec<crate::MidiMapping>,
        /// Bindings after the edit.
        after: Vec<crate::MidiMapping>,
    },
    /// Replaces the song's tempo and signature changes, the first segment included: adding,
    /// moving or removing a change.
    SetTempoMap {
        /// What the change was ("Add Tempo Change").
        label: &'static str,
        /// The song's time before the edit; shared, so a step costs two pointers.
        before: Arc<crate::SongTime>,
        /// The song's time after the edit.
        after: Arc<crate::SongTime>,
        /// What it does to the audio clips ([`crate::arrange::follow_tempo`]), as a
        /// [`Edit::SetTracks`]; `None` when there are none.
        clips: Option<Box<Edit>>,
    },
    /// Replaces the song markers ([`crate::markers`]). Both lists are shared, so a step
    /// costs two pointers.
    SetMarkers {
        /// What the change was ("Move Marker").
        label: &'static str,
        /// Markers before the edit.
        before: Arc<Vec<crate::Marker>>,
        /// Markers after the edit.
        after: Arc<Vec<crate::Marker>>,
    },
    /// Replaces the master's effects: adding, moving or removing one.
    SetMasterEffects {
        /// What the change was ("Add Effect").
        label: &'static str,
        /// Effects before the edit.
        before: Vec<crate::Effect>,
        /// Effects after the edit.
        after: Vec<crate::Effect>,
    },
    /// Replaces the master's automation lanes.
    SetMasterAutomation {
        /// What the change was ("Automate").
        label: &'static str,
        /// Lanes before the edit.
        before: Vec<crate::AutomationLane>,
        /// Lanes after the edit.
        after: Vec<crate::AutomationLane>,
    },
    /// Choose the project's scale, or none.
    SetScale {
        before: Option<crate::scale::Scale>,
        after: Option<crate::scale::Scale>,
    },
}

/// An edit could not be applied because its target no longer exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// The edit refers to a track that is not in the project.
    #[error("track {0} does not exist")]
    MissingTrack(TrackId),
    /// The edit refers to a parameter whose track or instrument is not in the project.
    #[error(transparent)]
    MissingParam(#[from] crate::param::MissingParam),
    /// The edit refers to a MIDI clip that is not on its track.
    #[error("MIDI clip {0} does not exist")]
    MissingClip(ClipId),
}

impl Edit {
    /// Applies the edit, moving the project to the "after" state.
    ///
    /// # Errors
    ///
    /// Returns an error, leaving the project unchanged, if the target does not exist.
    pub fn apply(&self, project: &mut Project) -> Result<(), EditError> {
        self.set(project, true)
    }

    /// Reverts the edit, moving the project back to the "before" state.
    ///
    /// # Errors
    ///
    /// Returns an error, leaving the project unchanged, if the target does not exist.
    pub fn revert(&self, project: &mut Project) -> Result<(), EditError> {
        self.set(project, false)
    }

    fn set(&self, project: &mut Project, forward: bool) -> Result<(), EditError> {
        fn pick<T>(forward: bool, before: T, after: T) -> T {
            if forward { after } else { before }
        }
        match *self {
            Self::SetTempo {
                before,
                after,
                ref clips,
            } => {
                if let Some(clips) = clips {
                    clips.set(project, forward)?;
                }
                project.tempo = pick(forward, before, after);
            }
            Self::SetTimeSignature { before, after } => {
                project.time_signature = pick(forward, before, after);
            }
            Self::SetTrackMute {
                track,
                before,
                after,
            } => {
                project
                    .track_mut(track)
                    .ok_or(EditError::MissingTrack(track))?
                    .mute = pick(forward, before, after);
            }
            Self::SetTrackSolo {
                track,
                before,
                after,
            } => {
                project
                    .track_mut(track)
                    .ok_or(EditError::MissingTrack(track))?
                    .solo = pick(forward, before, after);
            }
            Self::SetPunch { before, after } => project.punch = pick(forward, before, after),
            Self::SetTrackInput {
                track,
                before,
                after,
            } => {
                project
                    .track_mut(track)
                    .ok_or(EditError::MissingTrack(track))?
                    .input = pick(forward, before, after);
            }
            Self::SetTrackMidi {
                track,
                ref before,
                ref after,
            } => {
                project
                    .track_mut(track)
                    .ok_or(EditError::MissingTrack(track))?
                    .midi_from = pick(forward, before, after).clone();
            }
            Self::SetTrackMonitor {
                track,
                before,
                after,
            } => {
                project
                    .track_mut(track)
                    .ok_or(EditError::MissingTrack(track))?
                    .monitor = pick(forward, before, after);
            }
            Self::SetParam {
                param,
                before,
                after,
            } => param.set(project, pick(forward, before, after))?,
            Self::SetParams { ref changes, .. } => {
                if forward {
                    for &(param, _, after) in changes.iter() {
                        param.set(project, after)?;
                    }
                } else {
                    for &(param, before, _) in changes.iter().rev() {
                        param.set(project, before)?;
                    }
                }
            }
            Self::SetNotes {
                track,
                clip,
                ref before,
                ref after,
                length,
                ..
            } => {
                let clip = project
                    .midi_clip_mut(track, clip)
                    .ok_or(EditError::MissingClip(clip))?;
                clip.notes = Arc::clone(pick(forward, before, after));
                clip.length_ticks = pick(forward, length.0, length.1);
            }
            Self::SetTracks {
                ref before,
                ref after,
                ..
            } => {
                // Arming is not an edit: tracks keep the arm they have now, so undo never
                // disarms one mid-take (or arms one).
                let armed: Vec<(TrackId, bool)> = project
                    .tracks
                    .iter()
                    .map(|track| (track.id, track.armed))
                    .collect();
                project.tracks.clone_from(pick(forward, before, after));
                for track in &mut project.tracks {
                    let now = armed
                        .iter()
                        .find(|(id, _)| *id == track.id)
                        .is_some_and(|(_, armed)| *armed);
                    if track.armed != now {
                        Arc::make_mut(track).armed = now;
                    }
                }
            }
            Self::SetTime {
                ref tracks,
                ref master_before,
                ref master_after,
                punch_before,
                punch_after,
                ref markers_before,
                ref markers_after,
                ref time_before,
                ref time_after,
                ..
            } => {
                tracks.set(project, forward)?;
                pick(forward, time_before, time_after).put(project);
                project
                    .master_automation
                    .clone_from(pick(forward, master_before, master_after));
                project.punch = pick(forward, punch_before, punch_after);
                project.markers = pick(forward, markers_before, markers_after).to_vec();
            }
            Self::SetMarkers {
                ref before,
                ref after,
                ..
            } => project.markers = pick(forward, before, after).to_vec(),
            Self::SetTempoMap {
                ref before,
                ref after,
                ref clips,
                ..
            } => {
                if let Some(clips) = clips {
                    clips.set(project, forward)?;
                }
                pick(forward, before, after).put(project);
            }
            Self::SetMidiMap {
                ref before,
                ref after,
                ..
            } => project.midi_map.clone_from(pick(forward, before, after)),
            Self::SetMasterEffects {
                ref before,
                ref after,
                ..
            } => project
                .master
                .effects
                .clone_from(pick(forward, before, after)),
            Self::SetMasterAutomation {
                ref before,
                ref after,
                ..
            } => project
                .master_automation
                .clone_from(pick(forward, before, after)),
            Self::SetScale { before, after } => project.scale = *pick(forward, &before, &after),
        }
        Ok(())
    }

    /// Where the edit acted, worked out from what it holds: the bars of a time edit, or
    /// the one track it changed, named as in `project`. `None` when it is not one place.
    /// Parts, not a sentence: the UI words it ("Delete Time, bars 21–24").
    #[must_use]
    pub fn place(&self, project: &Project) -> Option<Place> {
        let name = |id: TrackId| {
            project
                .tracks
                .iter()
                .find(|track| track.id == id)
                .map(|track| track.name.clone())
        };
        match self {
            Self::SetTime {
                range: (from, to), ..
            } => {
                let bar = project.ticks_per_bar().max(1);
                let first = from / bar + 1;
                let last = to.div_ceil(bar).max(first);
                Some(if first == last {
                    Place::Bar(first)
                } else {
                    Place::Bars(first, last)
                })
            }
            // The bar of the marker added, moved, renamed, coloured or deleted.
            Self::SetMarkers { before, after, .. } => {
                let changed = after
                    .iter()
                    .find(|marker| !before.contains(marker))
                    .or_else(|| before.iter().find(|marker| !after.contains(marker)))?;
                Some(Place::Bar(
                    changed.tick / project.ticks_per_bar().max(1) + 1,
                ))
            }
            Self::SetTrackMute { track, .. }
            | Self::SetTrackSolo { track, .. }
            | Self::SetTrackMonitor { track, .. }
            | Self::SetTrackInput { track, .. }
            | Self::SetTrackMidi { track, .. }
            | Self::SetNotes { track, .. } => name(*track).map(Place::Track),
            Self::SetParam { param, .. } => param.track().and_then(name).map(Place::Track),
            Self::SetTracks { before, after, .. } => {
                // The one track that differs, if only one does.
                let mut changed = after
                    .iter()
                    .filter(|track| !before.iter().any(|old| Arc::ptr_eq(old, track)))
                    .chain(
                        before
                            .iter()
                            .filter(|old| !after.iter().any(|track| track.id == old.id)),
                    )
                    .map(|track| track.id);
                let one = changed.next()?;
                if changed.any(|other| other != one) {
                    return None;
                }
                let held = after
                    .iter()
                    .chain(before)
                    .find(|track| track.id == one)
                    .map(|track| track.name.clone());
                name(one).or(held).map(Place::Track)
            }
            _ => None,
        }
    }

    /// A short, human-readable description for menus ("Undo Set Tempo").
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::SetTempo { .. } => msg("Set Tempo"),
            Self::SetTimeSignature { .. } => msg("Set Time Signature"),
            Self::SetTrackMute { after: true, .. } => msg("Mute Track"),
            Self::SetTrackMute { after: false, .. } => msg("Unmute Track"),
            Self::SetTrackSolo { after: true, .. } => msg("Solo Track"),
            Self::SetTrackSolo { after: false, .. } => msg("Unsolo Track"),
            Self::SetTrackMonitor { .. } => msg("Set Monitoring"),
            Self::SetTrackInput { .. } => msg("Set Input"),
            Self::SetTrackMidi { .. } => msg("Set MIDI Input"),
            Self::SetPunch { after: Some(_), .. } => msg("Set Punch Range"),
            Self::SetPunch { after: None, .. } => msg("Clear Punch Range"),
            Self::SetParam { param, .. } => param.label(),
            Self::SetNotes { label, .. }
            | Self::SetParams { label, .. }
            | Self::SetTracks { label, .. }
            | Self::SetMidiMap { label, .. }
            | Self::SetMasterEffects { label, .. }
            | Self::SetMasterAutomation { label, .. }
            | Self::SetMarkers { label, .. }
            | Self::SetTempoMap { label, .. } => label,
            Self::SetTime { tracks, .. } => tracks.label(),
            Self::SetScale { .. } => msg("Set Scale"),
        }
    }

    /// Folds a later edit of the same target into this one, keeping this edit's "before".
    /// Returns false, changing nothing, when the edits target different things.
    fn absorb(&mut self, next: &Self) -> bool {
        match (self, next) {
            (
                Self::SetTempo { after, clips, .. },
                Self::SetTempo {
                    after: next,
                    clips: next_clips,
                    ..
                },
            ) => {
                *after = *next;
                match (clips, next_clips) {
                    (Some(clips), Some(next)) => {
                        clips.absorb(next);
                    }
                    (clips @ None, Some(next)) => *clips = Some(next.clone()),
                    (_, None) => {}
                }
                true
            }
            (
                Self::SetTempoMap {
                    label,
                    after,
                    clips,
                    ..
                },
                Self::SetTempoMap {
                    label: next_label,
                    after: next,
                    clips: next_clips,
                    ..
                },
            ) if label == next_label => {
                after.clone_from(next);
                match (clips, next_clips) {
                    (Some(clips), Some(next)) => {
                        clips.absorb(next);
                    }
                    (clips @ None, Some(next)) => *clips = Some(next.clone()),
                    (_, None) => {}
                }
                true
            }
            (Self::SetTimeSignature { after, .. }, Self::SetTimeSignature { after: next, .. }) => {
                *after = *next;
                true
            }
            (
                Self::SetParam { param, after, .. },
                Self::SetParam {
                    param: next_param,
                    after: next,
                    ..
                },
            ) if param == next_param => {
                *after = *next;
                true
            }
            (Self::SetParams { changes, .. }, Self::SetParams { changes: next, .. })
                if changes.len() == next.len()
                    && changes.iter().zip(next.iter()).all(|(a, b)| a.0 == b.0) =>
            {
                let changes = Arc::make_mut(changes);
                for (change, next) in changes.iter_mut().zip(next.iter()) {
                    change.2 = next.2;
                }
                true
            }
            (
                Self::SetNotes {
                    clip,
                    label,
                    after,
                    length,
                    ..
                },
                Self::SetNotes {
                    clip: next_clip,
                    label: next_label,
                    after: next,
                    length: next_length,
                    ..
                },
            ) if clip == next_clip && label == next_label => {
                *after = Arc::clone(next);
                length.1 = next_length.1;
                true
            }
            (
                Self::SetTracks { label, after, .. },
                Self::SetTracks {
                    label: next_label,
                    after: next,
                    ..
                },
            ) if label == next_label => {
                after.clone_from(next);
                true
            }
            (
                Self::SetMarkers { label, after, .. },
                Self::SetMarkers {
                    label: next_label,
                    after: next,
                    ..
                },
            ) if label == next_label => {
                after.clone_from(next);
                true
            }
            (
                Self::SetMasterAutomation { label, after, .. },
                Self::SetMasterAutomation {
                    label: next_label,
                    after: next,
                    ..
                },
            ) if label == next_label => {
                after.clone_from(next);
                true
            }
            _ => false,
        }
    }

    /// Whether applying the edit changes nothing.
    pub(crate) fn is_noop(&self) -> bool {
        match self {
            Self::SetTempo { before, after, .. } => before == after,
            Self::SetTimeSignature { before, after } => before == after,
            Self::SetTrackMute { before, after, .. } | Self::SetTrackSolo { before, after, .. } => {
                before == after
            }
            Self::SetTrackMonitor { before, after, .. } => before == after,
            Self::SetTrackInput { before, after, .. } => before == after,
            Self::SetTrackMidi { before, after, .. } => before == after,
            Self::SetPunch { before, after } => before == after,
            Self::SetParam { before, after, .. } => before == after,
            Self::SetParams { changes, .. } => changes.iter().all(|(_, b, a)| b == a),
            Self::SetNotes {
                before,
                after,
                length,
                ..
            } => length.0 == length.1 && (Arc::ptr_eq(before, after) || before == after),
            Self::SetTracks { before, after, .. } => {
                before.len() == after.len()
                    && before
                        .iter()
                        .zip(after)
                        .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
            }
            Self::SetTime {
                tracks,
                master_before,
                master_after,
                punch_before,
                punch_after,
                markers_before,
                markers_after,
                time_before,
                time_after,
                ..
            } => {
                tracks.is_noop()
                    && master_before == master_after
                    && punch_before == punch_after
                    && markers_before == markers_after
                    && time_before == time_after
            }
            Self::SetMidiMap { before, after, .. } => before == after,
            Self::SetMasterEffects { before, after, .. } => before == after,
            Self::SetMasterAutomation { before, after, .. } => before == after,
            Self::SetMarkers { before, after, .. } => Arc::ptr_eq(before, after) || before == after,
            Self::SetTempoMap {
                before,
                after,
                clips,
                ..
            } => {
                (Arc::ptr_eq(before, after) || before == after)
                    && clips.as_ref().is_none_or(|clips| clips.is_noop())
            }
            Self::SetScale { before, after } => before == after,
        }
    }
}

/// How a committed edit relates to the previous one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coalesce {
    /// A new undo step.
    No,
    /// Part of the same gesture as the previous edit: merge when the targets match.
    WithPrevious,
}

/// Undo and redo stacks for one project.
#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    limit: usize,
    /// Undo depth that matches the saved file, or `None` if that state is no longer reachable.
    saved_depth: Option<usize>,
}

impl Default for History {
    fn default() -> Self {
        Self::new(500)
    }
}

impl History {
    /// An empty history keeping at most `limit` undo steps, matching the saved project.
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            saved_depth: Some(0),
        }
    }

    /// Applies an edit and records it.
    ///
    /// # Errors
    ///
    /// Returns an error, recording nothing, if the edit cannot be applied.
    pub fn commit(
        &mut self,
        project: &mut Project,
        edit: Edit,
        coalesce: Coalesce,
    ) -> Result<(), EditError> {
        edit.apply(project)?;
        self.redo.clear();

        let depth = self.undo.len();
        if coalesce == Coalesce::WithPrevious
            && let Some(last) = self.undo.last_mut()
            && last.absorb(&edit)
        {
            let empty = last.is_noop();
            if self.saved_depth == Some(depth) {
                self.saved_depth = None;
            }
            if empty {
                // The gesture came back to where it started: drop the step entirely.
                self.undo.pop();
            }
            return Ok(());
        }

        if edit.is_noop() {
            return Ok(());
        }
        if self
            .saved_depth
            .is_some_and(|depth| depth > self.undo.len())
        {
            // The saved state was on the redo branch we just discarded.
            self.saved_depth = None;
        }
        self.undo.push(edit);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
            self.saved_depth = self.saved_depth.and_then(|depth| depth.checked_sub(1));
        }
        Ok(())
    }

    /// Drops the steps `stale` picks from both stacks, keeping the rest in order. For steps
    /// that no longer mean anything, such as a plug-in's knob turns once it loaded another
    /// preset: they change nothing in the project itself. The saved depth follows the
    /// steps dropped under it.
    pub fn forget(&mut self, stale: impl Fn(&Edit) -> bool) {
        if let Some(depth) = self.saved_depth {
            let below = self.undo[..depth.min(self.undo.len())]
                .iter()
                .filter(|edit| stale(edit))
                .count();
            self.saved_depth = Some(depth - below);
        }
        self.undo.retain(|edit| !stale(edit));
        self.redo.retain(|edit| !stale(edit));
    }

    /// Reverts the most recent edit. Returns its label, or `None` if there was nothing to undo.
    ///
    /// # Errors
    ///
    /// Returns an error if the edit no longer applies; it is dropped from the history.
    pub fn undo(&mut self, project: &mut Project) -> Result<Option<&'static str>, EditError> {
        let Some(edit) = self.undo.pop() else {
            return Ok(None);
        };
        edit.revert(project)?;
        let label = edit.label();
        self.redo.push(edit);
        Ok(Some(label))
    }

    /// Re-applies the most recently undone edit. Returns its label, or `None` if there was
    /// nothing to redo.
    ///
    /// # Errors
    ///
    /// Returns an error if the edit no longer applies; it is dropped from the history.
    pub fn redo(&mut self, project: &mut Project) -> Result<Option<&'static str>, EditError> {
        let Some(edit) = self.redo.pop() else {
            return Ok(None);
        };
        edit.apply(project)?;
        let label = edit.label();
        self.undo.push(edit);
        Ok(Some(label))
    }

    /// The edit [`History::undo`] would revert.
    #[must_use]
    pub fn next_undo(&self) -> Option<&Edit> {
        self.undo.last()
    }

    /// How many steps can be undone.
    #[must_use]
    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }

    /// The steps, each its label and where it acted ([`Edit::place`]): those that can be
    /// undone, oldest first, and those that can be redone, the next first. Read-only, for
    /// a list of the history.
    #[must_use]
    pub fn steps(&self, project: &Project) -> (Vec<Step>, Vec<Step>) {
        let step = |edit: &Edit| (edit.label(), edit.place(project));
        (
            self.undo.iter().map(step).collect(),
            self.redo.iter().rev().map(step).collect(),
        )
    }

    /// The edit [`History::redo`] would re-apply.
    #[must_use]
    pub fn next_redo(&self) -> Option<&Edit> {
        self.redo.last()
    }

    /// Label of the edit [`History::undo`] would revert.
    #[must_use]
    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(Edit::label)
    }

    /// Label of the edit [`History::redo`] would re-apply.
    #[must_use]
    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(Edit::label)
    }

    /// Records that the project was saved in its current state.
    pub fn mark_saved(&mut self) {
        self.saved_depth = Some(self.undo.len());
    }

    /// Records that the last save failed, so the project counts as modified.
    pub fn mark_unsaved(&mut self) {
        self.saved_depth = None;
    }

    /// Whether the project differs from the last save.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.undo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SampleRate, demo_project};

    fn project() -> Project {
        demo_project(
            "Edit",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    #[test]
    fn a_step_is_named_with_where_it_acted() {
        let project = project();
        let bar = project.ticks_per_bar();
        let mut next = 10_000;
        let mut alloc = || {
            next += 1;
            next
        };
        let delete = crate::sections::delete(&project, (0, 2 * bar), &mut alloc).expect("a delete");
        assert_eq!(delete.place(&project), Some(Place::Bars(1, 2)));
        let insert = crate::sections::insert(&project, bar, bar, &mut alloc).expect("an insert");
        assert_eq!(insert.place(&project), Some(Place::Bar(2)));

        // One track changed: named after it; two: just the label.
        let first = &project.tracks[0];
        let mut after = project.tracks.clone();
        Arc::make_mut(&mut after[0]).mute = !first.mute;
        let one = Edit::SetTracks {
            label: "Move Clip",
            before: project.tracks.clone(),
            after: after.clone(),
        };
        assert_eq!(one.place(&project), Some(Place::Track(first.name.clone())));
        Arc::make_mut(&mut after[1]).mute = !project.tracks[1].mute;
        let two = Edit::SetTracks {
            label: "Move Clips",
            before: project.tracks.clone(),
            after,
        };
        assert_eq!(two.place(&project), None);

        // A track's parameter: its name.
        let volume = Edit::SetParam {
            param: Param::TrackVolume(first.id),
            before: 0.0,
            after: -6.0,
        };
        assert_eq!(
            volume.place(&project),
            Some(Place::Track(first.name.clone()))
        );
        // Nothing placed: the label alone.
        let set = Edit::SetTempo {
            before: tempo(120.0),
            after: tempo(100.0),
            clips: None,
        };
        assert_eq!(set.place(&project), None);
    }

    fn tempo(bpm: f64) -> Tempo {
        Tempo::new(bpm).expect("tempo")
    }

    #[test]
    fn a_marker_drag_is_one_undo_step() {
        let mut project = project();
        let mut history = History::default();
        let marker = |tick: u64| crate::Marker {
            id: crate::MarkerId::new(500),
            tick,
            name: "Verse".to_owned(),
            color: None,
        };
        let first = Arc::new(vec![marker(0)]);
        history
            .commit(
                &mut project,
                Edit::SetMarkers {
                    label: crate::markers::ADD,
                    before: Arc::default(),
                    after: Arc::clone(&first),
                },
                Coalesce::No,
            )
            .expect("add");
        let mut was = Arc::clone(&first);
        for (tick, coalesce) in [(960, Coalesce::No), (1_920, Coalesce::WithPrevious)] {
            let now = Arc::new(vec![marker(tick)]);
            history
                .commit(
                    &mut project,
                    Edit::SetMarkers {
                        label: crate::markers::MOVE,
                        before: Arc::clone(&was),
                        after: Arc::clone(&now),
                    },
                    coalesce,
                )
                .expect("move");
            was = now;
        }
        assert_eq!(project.markers[0].tick, 1_920);
        assert_eq!(history.undo_count(), 2);
        history.undo(&mut project).expect("undo");
        assert_eq!(project.markers[0].tick, 0);
        history.undo(&mut project).expect("undo");
        assert!(project.markers.is_empty());
    }

    fn set_tempo(project: &Project, bpm: f64) -> Edit {
        Edit::SetTempo {
            before: project.tempo,
            after: tempo(bpm),
            clips: None,
        }
    }

    #[test]
    fn apply_then_revert_restores_the_project() {
        let original = project();
        let mut edited = original.clone();
        let track = edited.tracks[0].id;
        let edits = [
            set_tempo(&edited, 140.0),
            Edit::SetTimeSignature {
                before: edited.time_signature,
                after: TimeSignature::new(7, 8).expect("signature"),
            },
            Edit::SetTrackMute {
                track,
                before: false,
                after: true,
            },
            Edit::SetTrackSolo {
                track,
                before: false,
                after: true,
            },
        ];
        for edit in &edits {
            edit.apply(&mut edited).expect("apply");
        }
        assert_ne!(edited, original);
        for edit in edits.iter().rev() {
            edit.revert(&mut edited).expect("revert");
        }
        assert_eq!(edited, original);
    }

    #[test]
    fn master_automation_is_undone_and_a_drag_is_one_step() {
        let mut project = project();
        let lane = |value: f64| {
            let mut lane = crate::AutomationLane::new(Param::MasterVolume);
            lane.put(0, value);
            lane
        };
        let mut history = History::new(10);
        for (value, coalesce) in [(-6.0, Coalesce::No), (-9.0, Coalesce::WithPrevious)] {
            let edit = Edit::SetMasterAutomation {
                label: "Move Automation Point",
                before: project.master_automation.clone(),
                after: vec![lane(value)],
            };
            history
                .commit(&mut project, edit, coalesce)
                .expect("commit");
        }
        assert_eq!(project.master_automation, vec![lane(-9.0)]);
        crate::validation::validate_project(&project).expect("valid");
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Move Automation Point")
        );
        assert!(project.master_automation.is_empty());
        // A track's parameter is not the master's.
        project.master_automation = vec![crate::AutomationLane {
            param: Param::TrackVolume(project.tracks[0].id),
            points: Vec::new(),
        }];
        assert!(crate::validation::validate_project(&project).is_err());
    }

    #[test]
    fn master_effects_are_edited_automated_and_undone() {
        use crate::{Effect, EffectId, EffectKind, EffectParam, SaturationSettings};
        let mut project = project();
        let plain = serde_json::to_string(&project).expect("json");
        assert!(!plain.contains("\"effects\":[]"), "left out when empty");
        let original = project.clone();
        let id = EffectId::new(project.alloc_id());
        let effect = Effect::new(id, EffectKind::Saturation(SaturationSettings::default()));
        let mut history = History::new(10);
        let edit = Edit::SetMasterEffects {
            label: "Add Effect",
            before: Vec::new(),
            after: vec![effect],
        };
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        let drive = Param::Effect(TrackId::MASTER, id, EffectParam::SaturationDrive);
        assert_eq!(drive.track(), None, "the master's, for lanes");
        let before = drive.get(&project).expect("drive");
        drive.set(&mut project, before + 1.0).expect("set");
        assert!((drive.get(&project).expect("drive") - before - 1.0).abs() < 1.0e-4);
        let mut lane = crate::AutomationLane::new(drive);
        lane.put(0, before);
        project.master_automation = vec![lane];
        crate::validation::validate_project(&project).expect("valid");
        let json = serde_json::to_string(&project).expect("json");
        let read: Project = serde_json::from_str(&json).expect("read");
        assert_eq!(read, project);
        // Its id counts: a new one must not repeat it.
        project.next_id = id.get();
        assert!(crate::validation::validate_project(&project).is_err());
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Add Effect")
        );
        assert_eq!(project.master, original.master);
    }

    #[test]
    fn missing_tracks_are_reported() {
        let mut project = project();
        let edit = Edit::SetTrackMute {
            track: TrackId::new(9_999),
            before: false,
            after: true,
        };
        assert_eq!(
            edit.apply(&mut project),
            Err(EditError::MissingTrack(TrackId::new(9_999)))
        );
    }

    #[test]
    fn undo_and_redo_walk_the_history() {
        let mut project = project();
        let mut history = History::default();
        let edit = set_tempo(&project, 100.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        assert_eq!(project.tempo, tempo(100.0));
        assert_eq!(history.undo_label(), Some("Set Tempo"));

        assert_eq!(history.undo(&mut project), Ok(Some("Set Tempo")));
        assert_eq!(project.tempo, tempo(120.0));
        assert_eq!(history.undo(&mut project), Ok(None));

        assert_eq!(history.redo(&mut project), Ok(Some("Set Tempo")));
        assert_eq!(project.tempo, tempo(100.0));
        assert_eq!(history.redo(&mut project), Ok(None));
    }

    #[test]
    fn a_gesture_is_one_undo_step() {
        let mut project = project();
        let mut history = History::default();
        for (index, bpm) in [121.0, 125.0, 131.0].into_iter().enumerate() {
            let coalesce = if index == 0 {
                Coalesce::No
            } else {
                Coalesce::WithPrevious
            };
            let edit = set_tempo(&project, bpm);
            history
                .commit(&mut project, edit, coalesce)
                .expect("commit");
        }
        assert_eq!(project.tempo, tempo(131.0));
        history.undo(&mut project).expect("undo");
        assert_eq!(project.tempo, tempo(120.0));
        assert_eq!(history.undo_label(), None);
    }

    #[test]
    fn a_gesture_that_returns_to_the_start_leaves_no_step() {
        let mut project = project();
        let mut history = History::default();
        let up = set_tempo(&project, 125.0);
        history
            .commit(&mut project, up, Coalesce::No)
            .expect("commit");
        let back = set_tempo(&project, 120.0);
        history
            .commit(&mut project, back, Coalesce::WithPrevious)
            .expect("commit");
        assert_eq!(history.undo_label(), None);
        assert!(!history.is_dirty());
    }

    #[test]
    fn different_targets_do_not_merge() {
        let mut project = project();
        let mut history = History::default();
        let edit = set_tempo(&project, 100.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        let track = project.tracks[0].id;
        history
            .commit(
                &mut project,
                Edit::SetTrackMute {
                    track,
                    before: false,
                    after: true,
                },
                Coalesce::WithPrevious,
            )
            .expect("commit");
        assert_eq!(history.undo_label(), Some("Mute Track"));
        history.undo(&mut project).expect("undo");
        assert_eq!(history.undo_label(), Some("Set Tempo"));
    }

    #[test]
    fn new_edits_clear_redo() {
        let mut project = project();
        let mut history = History::default();
        let edit = set_tempo(&project, 100.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        history.undo(&mut project).expect("undo");
        let edit = set_tempo(&project, 90.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        assert_eq!(history.redo_label(), None);
    }

    #[test]
    fn undo_keeps_the_arm_a_track_has_now() {
        let mut project = project();
        let mut history = History::default();
        let id = project.tracks[0].id;
        let before = project.tracks.clone();
        let mut after = before.clone();
        Arc::make_mut(&mut after[0]).name = "Renamed".to_owned();
        history
            .commit(
                &mut project,
                Edit::SetTracks {
                    label: "Rename Track",
                    before,
                    after,
                },
                Coalesce::No,
            )
            .expect("commit");
        // Armed after the edit, outside the history.
        Arc::make_mut(&mut project.tracks[0]).armed = true;
        history.undo(&mut project).expect("undo");
        let track = project.track(id).expect("track");
        assert_ne!(track.name, "Renamed");
        assert!(track.armed, "undo does not disarm");
        Arc::make_mut(&mut project.tracks[0]).armed = false;
        history.redo(&mut project).expect("redo");
        assert!(!project.track(id).expect("track").armed, "nor redo arm");
    }

    #[test]
    fn dirty_tracking_follows_the_save_point() {
        let mut project = project();
        let mut history = History::default();
        assert!(!history.is_dirty());

        let edit = set_tempo(&project, 100.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        assert!(history.is_dirty());
        history.mark_saved();
        assert!(!history.is_dirty());

        history.undo(&mut project).expect("undo");
        assert!(history.is_dirty());
        history.redo(&mut project).expect("redo");
        assert!(!history.is_dirty());

        // Saved state discarded by branching after an undo.
        history.undo(&mut project).expect("undo");
        let edit = set_tempo(&project, 90.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        history.undo(&mut project).expect("undo");
        assert!(history.is_dirty());
    }

    #[test]
    fn merging_into_the_saved_step_makes_the_project_dirty() {
        let mut project = project();
        let mut history = History::default();
        let edit = set_tempo(&project, 100.0);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        history.mark_saved();
        let edit = set_tempo(&project, 101.0);
        history
            .commit(&mut project, edit, Coalesce::WithPrevious)
            .expect("commit");
        assert!(history.is_dirty());
    }

    #[test]
    fn history_is_bounded() {
        let mut project = project();
        let mut history = History::new(3);
        for bpm in [100.0, 101.0, 102.0, 103.0, 104.0] {
            let edit = set_tempo(&project, bpm);
            history
                .commit(&mut project, edit, Coalesce::No)
                .expect("commit");
        }
        let mut steps = 0;
        while history.undo(&mut project).expect("undo").is_some() {
            steps += 1;
        }
        assert_eq!(steps, 3);
        assert_eq!(project.tempo, tempo(101.0));
    }

    #[test]
    fn a_parameter_drag_is_one_undo_step() {
        use crate::{Param, SynthParam};
        let mut project = project();
        let mut history = History::default();
        let cutoff = Param::Synth(project.tracks[0].id, SynthParam::Cutoff);
        let start = cutoff.get(&project).expect("cutoff");
        let mut previous = start;
        for (i, value) in [900.0, 600.0, 400.0].into_iter().enumerate() {
            let coalesce = if i == 0 {
                Coalesce::No
            } else {
                Coalesce::WithPrevious
            };
            let edit = Edit::SetParam {
                param: cutoff,
                before: previous,
                after: value,
            };
            history
                .commit(&mut project, edit, coalesce)
                .expect("commit");
            previous = value;
        }
        assert_eq!(cutoff.get(&project).expect("cutoff"), 400.0);
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Set Cutoff")
        );
        assert_eq!(cutoff.get(&project).expect("cutoff"), start);
        assert_eq!(history.undo(&mut project).expect("undo"), None);
    }

    #[test]
    fn forgotten_steps_leave_the_others() {
        let mut project = project();
        let mut history = History::default();
        for bpm in [100.0, 101.0, 102.0] {
            let edit = set_tempo(&project, bpm);
            history
                .commit(&mut project, edit, Coalesce::No)
                .expect("commit");
        }
        history
            .forget(|edit| matches!(edit, Edit::SetTempo { after, .. } if *after == tempo(101.0)));
        assert_eq!(history.undo(&mut project).expect("undo"), Some("Set Tempo"));
        assert_eq!(history.undo(&mut project).expect("undo"), Some("Set Tempo"));
        assert_eq!(history.undo(&mut project).expect("undo"), None);
        assert_eq!(project.tempo, tempo(120.0));
    }

    #[test]
    fn several_parameters_are_one_step() {
        use crate::{Param, SynthParam};
        let mut project = project();
        let mut history = History::default();
        let track = project.tracks[0].id;
        let cutoff = Param::Synth(track, SynthParam::Cutoff);
        let volume = Param::TrackVolume(track);
        let (cutoff_was, volume_was) = (
            cutoff.get(&project).expect("cutoff"),
            volume.get(&project).expect("volume"),
        );
        let edit = Edit::SetParams {
            label: "Plug-in Controls",
            changes: Arc::new(vec![
                (cutoff, cutoff_was, 500.0),
                (volume, volume_was, -6.0),
            ]),
        };
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        assert_eq!(cutoff.get(&project).expect("cutoff"), 500.0);
        assert_eq!(volume.get(&project).expect("volume"), -6.0);
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Plug-in Controls")
        );
        assert_eq!(cutoff.get(&project).expect("cutoff"), cutoff_was);
        assert_eq!(volume.get(&project).expect("volume"), volume_was);
        assert_eq!(history.undo(&mut project).expect("undo"), None);
    }

    #[test]
    fn different_parameters_are_separate_steps() {
        use crate::{Param, SynthParam};
        let mut project = project();
        let mut history = History::default();
        let track = project.tracks[0].id;
        let (cutoff, res) = (
            Param::Synth(track, SynthParam::Cutoff),
            Param::Synth(track, SynthParam::Resonance),
        );
        for (param, value) in [(cutoff, 500.0), (res, 2.0)] {
            let before = param.get(&project).expect("value");
            let edit = Edit::SetParam {
                param,
                before,
                after: value,
            };
            history
                .commit(&mut project, edit, Coalesce::WithPrevious)
                .expect("commit");
        }
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Set Resonance")
        );
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Set Cutoff")
        );
    }

    /// The first MIDI clip of the first track, and a copy of its notes with one moved.
    fn notes_edit(project: &Project, label: &'static str, shift: u64) -> Edit {
        let track = &project.tracks[0];
        let Some(crate::Clip::Midi(clip)) = track.clips.first() else {
            panic!("the demo's first clip is MIDI");
        };
        let mut after = (*clip.notes).clone();
        after[0].start_tick += shift;
        Edit::SetNotes {
            track: track.id,
            clip: clip.id,
            label,
            before: Arc::clone(&clip.notes),
            after: Arc::new(after),
            length: (clip.length_ticks, clip.length_ticks),
        }
    }

    fn first_note_start(project: &Project) -> u64 {
        match project.tracks[0].clips.first() {
            Some(crate::Clip::Midi(clip)) => clip.notes[0].start_tick,
            _ => panic!("MIDI clip"),
        }
    }

    #[test]
    fn note_edits_undo_and_redo() {
        let mut project = project();
        let start = first_note_start(&project);
        let mut history = History::default();
        let edit = notes_edit(&project, "Move Notes", 120);
        history
            .commit(&mut project, edit, Coalesce::No)
            .expect("commit");
        assert_eq!(first_note_start(&project), start + 120);
        assert_eq!(
            history.undo(&mut project).expect("undo"),
            Some("Move Notes")
        );
        assert_eq!(first_note_start(&project), start);
        history.redo(&mut project).expect("redo");
        assert_eq!(first_note_start(&project), start + 120);
    }

    #[test]
    fn track_list_edits_undo_redo_and_coalesce() {
        let mut project = Project::new("t", SampleRate::default(), Tempo::default());
        let mut history = History::default();
        let before = project.tracks.clone();
        let id = TrackId::new(project.alloc_id());
        let mut added = before.clone();
        added.push(Arc::new(Track::new(
            id,
            "Synth 1",
            crate::TrackKind::Instrument,
        )));
        history
            .commit(
                &mut project,
                Edit::SetTracks {
                    label: "Add Track",
                    before: before.clone(),
                    after: added.clone(),
                },
                Coalesce::No,
            )
            .expect("commit");
        assert_eq!(project.tracks.len(), 1);
        // A drag commits on every move: one undo step.
        let mut renamed = added.clone();
        Arc::make_mut(&mut renamed[0]).name = "Bass".into();
        for _ in 0..3 {
            let before = project.tracks.clone();
            history
                .commit(
                    &mut project,
                    Edit::SetTracks {
                        label: "Rename",
                        before,
                        after: renamed.clone(),
                    },
                    Coalesce::WithPrevious,
                )
                .expect("commit");
        }
        assert_eq!(project.tracks[0].name, "Bass");
        history.undo(&mut project).expect("undo rename");
        assert_eq!(project.tracks[0].name, "Synth 1");
        history.undo(&mut project).expect("undo add");
        assert!(project.tracks.is_empty());
        history.redo(&mut project).expect("redo add");
        assert_eq!(project.tracks.len(), 1);
    }

    #[test]
    fn a_note_drag_is_one_undo_step() {
        let mut project = project();
        let start = first_note_start(&project);
        let mut history = History::default();
        for (step, coalesce) in [(60, Coalesce::No), (120, Coalesce::WithPrevious)] {
            // Each move recomputes from the gesture's start, as the piano roll does.
            let mut edit = notes_edit(&project, "Move Notes", 0);
            if let Edit::SetNotes { after, .. } = &mut edit {
                let mut notes = (**after).clone();
                notes[0].start_tick = start + step;
                *after = Arc::new(notes);
            }
            history
                .commit(&mut project, edit, coalesce)
                .expect("commit");
        }
        assert_eq!(first_note_start(&project), start + 120);
        history.undo(&mut project).expect("undo");
        assert_eq!(
            first_note_start(&project),
            start,
            "one step back to the start"
        );
        assert_eq!(history.undo_label(), None);
    }

    #[test]
    fn a_note_edit_on_a_missing_clip_fails_cleanly() {
        let mut project = project();
        let mut edit = notes_edit(&project, "Move Notes", 10);
        if let Edit::SetNotes { clip, .. } = &mut edit {
            *clip = crate::ClipId::new(999_999);
        }
        let before = project.clone();
        assert_eq!(
            edit.apply(&mut project),
            Err(EditError::MissingClip(crate::ClipId::new(999_999)))
        );
        assert_eq!(project, before);
    }

    #[test]
    fn a_tempo_drag_moves_the_audio_clips_in_one_step() {
        let mut project = project();
        let clip = crate::AudioClip::new(ClipId::new(900), "Loop", 0, 3_840, "samples/a.wav");
        Arc::make_mut(&mut project.tracks[0])
            .clips
            .push(crate::Clip::Audio(clip));
        let original = project.clone();
        let mut history = History::default();
        for (bpm, coalesce) in [(110.0, Coalesce::No), (90.0, Coalesce::WithPrevious)] {
            let after = crate::arrange::follow_tempo(&original.tracks, original.tempo, tempo(bpm));
            let edit = Edit::SetTempo {
                before: project.tempo,
                after: tempo(bpm),
                clips: Some(Box::new(Edit::SetTracks {
                    label: "Set Tempo",
                    before: project.tracks.clone(),
                    after,
                })),
            };
            history
                .commit(&mut project, edit, coalesce)
                .expect("commit");
        }
        let changed = project.clone();
        assert_ne!(changed.tracks, original.tracks);
        assert_eq!(history.undo(&mut project).expect("undo"), Some("Set Tempo"));
        assert_eq!(
            (&project.tracks, project.tempo),
            (&original.tracks, original.tempo)
        );
        assert_eq!(history.undo_label(), None);
        history.redo(&mut project).expect("redo");
        assert_eq!(
            (project.tracks, project.tempo),
            (changed.tracks, changed.tempo)
        );
    }
}
