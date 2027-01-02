//! How a project was looked at: its loop, zoom, selected track and open panels, kept in the
//! project's `cache/view.json` so work goes on where it stopped.
//!
//! It is no part of the document: looking around is not an unsaved change, and a project
//! without the file, or with a broken one, opens as a new one does.

use crate::app::Workspace;
use crate::panels::{PanelId, Panels};
use crate::piano_roll::Target;
use justice_core::{ClipId, Project, TICKS_PER_QUARTER, TrackId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ViewState {
    /// The time range on the ruler, in ticks.
    selection: Option<(f64, f64)>,
    /// Playback loops it; the loop button chose it.
    looping: bool,
    picked_range: bool,
    /// Pixels per tick and the tick at the left edge; `None` while the whole song is fitted.
    timeline: Option<(f32, f64)>,
    track: Option<TrackId>,
    /// The left panel shows the channel and not the browser.
    channel: bool,
    panels: Option<Panels>,
    /// Heights the bottom dock was given, by tab.
    heights: Vec<(PanelId, f32)>,
    piano_roll: Option<(TrackId, ClipId)>,
    sequencer: Option<(TrackId, ClipId)>,
    audio_clip: Option<(TrackId, ClipId)>,
    /// The tempo lane is shown; `None` in a view saved before it existed (it then shows for
    /// a song with changes).
    tempo_lane: Option<bool>,
    /// The groups folded in the arrangement.
    folded_groups: Vec<TrackId>,
}

impl ViewState {
    fn path(root: &Path) -> PathBuf {
        root.join("cache").join("view.json")
    }

    fn load(root: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(Self::path(root)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn save(&self, root: &Path) -> std::io::Result<()> {
        let path = Self::path(root);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)
    }

    /// Drops what makes no sense in `project`: the file may be older than the document, or
    /// come from edits that were not saved.
    fn checked(mut self, project: &Project) -> Self {
        self.selection = self
            .selection
            .filter(|(start, end)| start.is_finite() && end.is_finite() && *start >= 0.0)
            .filter(|(start, end)| end > start);
        self.looping &= self.selection.is_some();
        self.picked_range &= self.looping;
        let quarter = TICKS_PER_QUARTER as f32;
        self.timeline = self
            .timeline
            .filter(|(zoom, scroll)| zoom.is_finite() && scroll.is_finite())
            .map(|(zoom, scroll)| {
                (
                    zoom.clamp(
                        crate::timeline::MIN_PX_PER_QUARTER / quarter,
                        crate::timeline::MAX_PX_PER_QUARTER / quarter,
                    ),
                    scroll.max(0.0),
                )
            });
        self.track = self.track.filter(|id| project.track(*id).is_some());
        self.heights.retain(|(_, height)| height.is_finite());
        self.folded_groups.retain(|id| {
            project
                .track(*id)
                .is_some_and(|track| track.kind == justice_core::TrackKind::Group)
        });
        let there = |target: &(TrackId, ClipId)| {
            project
                .track(target.0)
                .is_some_and(|track| track.clips.iter().any(|clip| clip.id() == target.1))
        };
        self.piano_roll = self.piano_roll.filter(there);
        self.sequencer = self.sequencer.filter(there);
        self.audio_clip = self.audio_clip.filter(there);
        if let Some(panels) = &mut self.panels {
            // An editor without its clip would be an empty panel.
            for (id, target) in [
                (PanelId::PianoRoll, self.piano_roll),
                (PanelId::Sequencer, self.sequencer),
                (PanelId::AudioClip, self.audio_clip),
            ] {
                if target.is_none() {
                    panels.close(id);
                }
            }
        }
        self
    }
}

impl Workspace {
    fn view_state(&self) -> ViewState {
        let target = |target: Option<Target>| target.map(|target| (target.track, target.clip));
        let mut heights: Vec<(PanelId, f32)> = self
            .dock_heights
            .iter()
            .map(|(id, height)| (*id, *height))
            .collect();
        heights.sort_by_key(|(id, _)| *id as usize);
        ViewState {
            selection: self.selection,
            looping: self.looping,
            picked_range: self.loop_picked_range,
            timeline: (!self.auto_fit)
                .then_some((self.timeline.px_per_tick, self.timeline.scroll_tick)),
            track: self
                .selected_track
                .and_then(|index| self.project.tracks.get(index))
                .map(|track| track.id),
            channel: self.left_tab == crate::channel::LeftTab::Channel,
            panels: Some(self.panels.clone()),
            heights,
            piano_roll: target(self.piano.target),
            sequencer: target(self.sequencer.target),
            audio_clip: target(self.audio_editor.target),
            tempo_lane: Some(self.tempo_lane),
            folded_groups: self.folded_groups.iter().copied().collect(),
        }
    }

    /// Keeps how the project is looked at now; an unsaved project has no place for it.
    pub(crate) fn save_view(&self) {
        if let Some(store) = &self.store
            && let Err(error) = self.view_state().save(store.root())
        {
            eprintln!("justice: the view was not saved: {error}");
        }
    }

    /// Goes back to how the project was looked at last.
    pub(crate) fn restore_view(&mut self) {
        // Another project's: its ids mean other tracks here.
        self.folded_groups = Default::default();
        let Some(state) = self
            .store
            .as_ref()
            .and_then(|store| ViewState::load(store.root()))
        else {
            return;
        };
        let state = state.checked(&self.project);
        // As the loop button does it: the button, the ruler and playback agree.
        self.looping = state.looping;
        self.set_selection(state.selection);
        // A restored range is the loop's, or nothing: as after selecting a track.
        self.leave_range();
        self.loop_picked_range = state.picked_range;
        if let Some((zoom, scroll)) = state.timeline {
            self.auto_fit = false;
            self.timeline.px_per_tick = zoom;
            self.timeline.scroll_tick = scroll;
        }
        if let Some(id) = state.track {
            self.selected_track = self.project.tracks.iter().position(|track| track.id == id);
        }
        if state.channel {
            self.left_tab = crate::channel::LeftTab::Channel;
        }
        if let Some(panels) = state.panels {
            self.panels = panels;
        }
        self.dock_heights = state.heights.into_iter().collect();
        let target =
            |ids: Option<(TrackId, ClipId)>| ids.map(|(track, clip)| Target { track, clip });
        self.piano.target = target(state.piano_roll);
        self.piano.center_pending = self.piano.target.is_some();
        self.sequencer.target = target(state.sequencer);
        self.audio_editor.target = target(state.audio_clip);
        self.folded_groups = std::sync::Arc::new(state.folded_groups.into_iter().collect());
        if let Some(shown) = state.tempo_lane {
            self.tempo_lane = shown;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_comes_back_as_it_was() {
        let dir = tempfile::tempdir().expect("a folder");
        let mut panels = Panels::default();
        panels.close(PanelId::Browser);
        panels.show(PanelId::Mixer);
        panels.toggle_placement(PanelId::Mixer);
        let state = ViewState {
            selection: Some((960.0, 3840.0)),
            looping: true,
            timeline: Some((0.05, 480.0)),
            channel: true,
            panels: Some(panels),
            heights: vec![(PanelId::Mixer, 320.0)],
            ..ViewState::default()
        };
        state.save(dir.path()).expect("saved");
        assert_eq!(ViewState::load(dir.path()), Some(state));
    }

    #[test]
    fn a_broken_or_missing_view_is_ignored() {
        let dir = tempfile::tempdir().expect("a folder");
        assert_eq!(ViewState::load(dir.path()), None);
        std::fs::create_dir(dir.path().join("cache")).expect("made");
        std::fs::write(dir.path().join("cache/view.json"), "{ \"loop").expect("written");
        assert_eq!(ViewState::load(dir.path()), None);
    }

    #[test]
    fn what_is_gone_from_the_project_is_dropped() {
        let mut panels = Panels::default();
        panels.show(PanelId::PianoRoll);
        let gone = (TrackId::new(9_999), ClipId::new(9_998));
        let state = ViewState {
            selection: Some((960.0, 960.0)),
            looping: true,
            timeline: Some((1_000.0, -5.0)),
            track: Some(gone.0),
            panels: Some(panels),
            piano_roll: Some(gone),
            ..ViewState::default()
        }
        .checked(&justice_core::demo_project(
            "Song",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        ));
        assert_eq!(state.selection, None);
        assert!(!state.looping);
        assert_eq!(state.track, None);
        assert_eq!(state.piano_roll, None);
        assert_eq!(
            state.timeline,
            Some((
                crate::timeline::MAX_PX_PER_QUARTER / TICKS_PER_QUARTER as f32,
                0.0
            ))
        );
        assert!(!state.panels.expect("kept").get(PanelId::PianoRoll).open);
    }
}
