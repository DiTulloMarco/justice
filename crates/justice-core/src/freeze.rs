//! Frozen tracks: a track that plays a recording of itself, so that its instrument and
//! effects need not run. All it is made of stays in the project, and unfreezing it is
//! forgetting the recording.
//!
//! The recording is the track's sound before its volume, pan, sends and group: those, and
//! their automation, go on working. The engine is given [`playing`], where a frozen track is
//! an audio track with the recording as its one clip.

use crate::{AudioClip, Clip, ClipId, Param, Project, Track, TrackId, TrackKind};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeSet, sync::Arc};

/// The recording a frozen track plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frozen {
    /// The recording, from the song's start.
    pub clip: AudioClip,
    /// A mark of what was recorded: with another one now, the recording is out of date.
    pub mark: u64,
}

/// Whether `param` is one a frozen track still has: its volume, pan and sends.
#[must_use]
pub fn still_works(param: Param) -> bool {
    matches!(
        param,
        Param::TrackVolume(_) | Param::TrackPan(_) | Param::Send(..)
    )
}

/// Whether a track can be frozen: one that makes a sound of its own.
#[must_use]
pub fn can_freeze(track: &Track) -> bool {
    matches!(track.kind, TrackKind::Instrument | TrackKind::Audio)
        && track.clips.iter().any(|clip| !clip.muted())
}

/// The project as it plays: frozen tracks with their recording in place of their clips,
/// instrument and effects.
#[must_use]
pub fn playing(project: &Project) -> Cow<'_, Project> {
    if project.tracks.iter().all(|track| track.frozen.is_none()) {
        return Cow::Borrowed(project);
    }
    let mut playing = project.clone();
    for track in &mut playing.tracks {
        let Some(frozen) = track.frozen.clone() else {
            continue;
        };
        let track = Arc::make_mut(track);
        track.frozen = None;
        track.kind = TrackKind::Audio;
        track.instrument = None;
        track.effects.clear();
        track.automation.retain(|lane| still_works(lane.param));
        track.clips = vec![Clip::Audio(frozen.clip)];
    }
    Cow::Owned(playing)
}

/// The project whose mix is the sound of `track` alone, before its volume and pan (centred, so
/// at the level a centred track has): what freezing and bouncing record. With `clips`, only
/// those of its clips.
#[must_use]
pub fn alone(project: &Project, track: TrackId, clips: Option<&BTreeSet<ClipId>>) -> Project {
    let mut project = project.clone();
    project.master.volume_db = 0.0;
    project.master.limiter_enabled = false;
    project.master.effects.clear();
    project.master_automation.clear();
    for other in &mut project.tracks {
        let other = Arc::make_mut(other);
        other.solo = false;
        // The others still run: a compressor may listen to one of them.
        other.mute = other.id != track;
        if other.id != track {
            continue;
        }
        other.frozen = None;
        other.volume_db = 0.0;
        other.pan = 0.0;
        other.sends.clear();
        other.output = None;
        other.automation.retain(|lane| !still_works(lane.param));
        if let Some(clips) = clips {
            other.clips.retain(|clip| clips.contains(&clip.id()));
        }
    }
    project
}

/// Gives `to` the volume, pan, sends and group of `from`, and their automation: with the
/// sound of `from` as its clip, it is heard as `from` was.
pub fn copy_mixer(from: &Track, to: &mut Track) {
    to.volume_db = from.volume_db;
    to.pan = from.pan;
    to.sends = from.sends.clone();
    to.output = from.output;
    for lane in from
        .automation
        .iter()
        .filter(|lane| still_works(lane.param))
    {
        if let Some(param) = crate::carry::on_track(lane.param, to) {
            to.automation.push(crate::AutomationLane {
                param,
                points: lane.points.clone(),
            });
        }
    }
}

/// What is wrong with a track's recording, if anything.
pub(crate) fn fault(track: &Track) -> Option<&'static str> {
    let frozen = track.frozen.as_ref()?;
    if !matches!(track.kind, TrackKind::Instrument | TrackKind::Audio) {
        return Some("only instrument and audio tracks can be frozen");
    }
    (frozen.clip.start_tick != 0).then_some("its recording must begin with the song")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AutomationLane, SampleRate, Tempo, demo_project};

    fn song() -> Project {
        demo_project(
            "Frozen",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    fn freeze(project: &mut Project, index: usize) {
        let id = ClipId::new(project.alloc_id());
        Arc::make_mut(&mut project.tracks[index]).frozen = Some(Box::new(Frozen {
            clip: AudioClip::new(id, "Frozen", 0, 7_680, "samples/frozen/a.wav"),
            mark: 5,
        }));
    }

    #[test]
    fn a_frozen_track_plays_its_recording_and_keeps_its_mixer() {
        let mut project = song();
        let id = project.tracks[0].id;
        for param in [Param::TrackVolume(id), Param::TrackPan(id)] {
            let mut lane = AutomationLane::new(param);
            lane.put(0, 0.0);
            Arc::make_mut(&mut project.tracks[0]).automation.push(lane);
        }
        assert!(matches!(playing(&project), Cow::Borrowed(_)));
        freeze(&mut project, 0);
        project.validate().expect("valid");
        let played = playing(&project);
        let track = &played.tracks[0];
        assert_eq!(track.kind, TrackKind::Audio);
        assert!(track.instrument.is_none() && track.effects.is_empty());
        assert_eq!(track.clips.len(), 1);
        assert_eq!(track.automation.len(), 2);
        assert_eq!(track.volume_db, project.tracks[0].volume_db);
        played.validate().expect("the engine takes it");
        // What it is made of is still there.
        assert!(project.tracks[0].instrument.is_some());
    }

    #[test]
    fn a_recording_is_saved_and_a_song_without_one_says_nothing_of_it() {
        let mut project = song();
        let text = |project: &Project| serde_json::to_string(project).expect("json");
        assert!(!text(&project).contains("frozen"));
        freeze(&mut project, 0);
        let back: Project = serde_json::from_str(&text(&project)).expect("read");
        assert_eq!(back, project);
    }

    #[test]
    fn a_recording_must_fit_its_track() {
        let mut project = song();
        freeze(&mut project, 0);
        Arc::make_mut(&mut project.tracks[0])
            .frozen
            .as_mut()
            .expect("frozen")
            .clip
            .start_tick = 10;
        assert!(project.validate().is_err());
    }
}
