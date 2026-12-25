//! Editors whose clip is gone: an undo, a redo or any other edit can take away the clip
//! (or its track) that the piano roll, the step sequencer or the audio clip editor shows.
//! Such an editor closes, and the bottom tab in front before it comes back; no editor
//! keeps an id that a later edit could act on.

use crate::app::Workspace;
use crate::panels::PanelId;
use crate::piano_roll::Target;
use justice_core::{Clip, Project};

/// Where an editor's clip is now: its track, which a move to another track changes, or
/// `None` when the clip is gone. The editor's kind must match: an audio editor never
/// follows a MIDI clip that took its id.
fn locate(project: &Project, panel: PanelId, target: Target) -> Option<Target> {
    project.tracks.iter().find_map(|track| {
        track
            .clips
            .iter()
            .any(|clip| {
                clip.id() == target.clip
                    && match panel {
                        PanelId::AudioClip => matches!(clip, Clip::Audio(_)),
                        _ => matches!(clip, Clip::Midi(_)),
                    }
            })
            .then_some(Target {
                track: track.id,
                clip: target.clip,
            })
    })
}

/// For each editor given that shows a clip: where its clip is now, or `None` if gone.
fn follow(
    project: &Project,
    editors: [(PanelId, Option<Target>); 3],
) -> Vec<(PanelId, Option<Target>)> {
    editors
        .into_iter()
        .filter_map(|(panel, target)| Some((panel, locate(project, panel, target?))))
        .collect()
}

impl Workspace {
    /// After any change to the project: an editor follows its clip to another track, and
    /// closes when the clip or its track is gone.
    pub(crate) fn close_stale_editors(&mut self) {
        let editors = [
            (PanelId::PianoRoll, self.piano.target),
            (PanelId::Sequencer, self.sequencer.target),
            (PanelId::AudioClip, self.audio_editor.target),
        ];
        for (panel, now) in follow(&self.project, editors) {
            match panel {
                PanelId::PianoRoll => {
                    if now.is_none() {
                        self.piano.selection = std::sync::Arc::default();
                    }
                    self.piano.target = now;
                }
                PanelId::Sequencer => self.sequencer.target = now,
                _ => self.audio_editor.target = now,
            }
            if now.is_none() {
                self.panels.close(panel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{ClipId, SampleRate, Tempo};

    fn project() -> Project {
        justice_core::demo_project(
            "Editors",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    /// The first MIDI clip of the demo, as an editor would name it.
    fn midi_target(project: &Project) -> (usize, Target) {
        project
            .tracks
            .iter()
            .enumerate()
            .find_map(|(index, track)| {
                track.clips.iter().find_map(|clip| match clip {
                    Clip::Midi(midi) => Some((
                        index,
                        Target {
                            track: track.id,
                            clip: midi.id,
                        },
                    )),
                    _ => None,
                })
            })
            .expect("a MIDI clip")
    }

    #[test]
    fn an_editor_whose_clip_is_removed_is_gone() {
        let mut project = project();
        let (index, target) = midi_target(&project);
        let editors = |target| {
            [
                (PanelId::PianoRoll, Some(target)),
                (PanelId::Sequencer, None),
                (PanelId::AudioClip, None),
            ]
        };
        assert_eq!(
            follow(&project, editors(target)),
            [(PanelId::PianoRoll, Some(target))]
        );
        std::sync::Arc::make_mut(&mut project.tracks[index])
            .clips
            .retain(|clip| clip.id() != target.clip);
        assert_eq!(
            follow(&project, editors(target)),
            [(PanelId::PianoRoll, None)]
        );
    }

    #[test]
    fn an_editor_whose_track_is_removed_is_gone() {
        let mut project = project();
        let (index, target) = midi_target(&project);
        let audio = Target {
            track: target.track,
            clip: ClipId::new(9_999),
        };
        let editors = [
            (PanelId::PianoRoll, None),
            (PanelId::Sequencer, Some(target)),
            // An audio clip that was never there is gone too.
            (PanelId::AudioClip, Some(audio)),
        ];
        assert_eq!(
            follow(&project, editors),
            [
                (PanelId::Sequencer, Some(target)),
                (PanelId::AudioClip, None)
            ]
        );
        project.tracks.remove(index);
        assert_eq!(
            follow(&project, editors),
            [(PanelId::Sequencer, None), (PanelId::AudioClip, None)]
        );
    }

    #[test]
    fn an_editor_follows_its_clip_to_another_track() {
        let mut project = project();
        let (index, target) = midi_target(&project);
        let to = (index + 1) % project.tracks.len();
        let clip = project.tracks[index]
            .clips
            .iter()
            .find(|clip| clip.id() == target.clip)
            .cloned()
            .expect("clip");
        std::sync::Arc::make_mut(&mut project.tracks[index])
            .clips
            .retain(|clip| clip.id() != target.clip);
        std::sync::Arc::make_mut(&mut project.tracks[to])
            .clips
            .push(clip);
        let editors = [
            (PanelId::PianoRoll, Some(target)),
            (PanelId::Sequencer, None),
            (PanelId::AudioClip, None),
        ];
        let moved = Target {
            track: project.tracks[to].id,
            clip: target.clip,
        };
        assert_eq!(
            follow(&project, editors),
            [(PanelId::PianoRoll, Some(moved))]
        );
    }
}
