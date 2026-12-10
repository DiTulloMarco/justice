//! Dragging from the browser: plug-ins onto tracks, samples onto drum pads.
//!
//! What can be dropped where:
//! - a plug-in on a track header or lane: it replaces that track's instrument;
//!   on empty space below the tracks or on "+ Add track": a new track playing it;
//! - a sample on a drum pad (device card or step grid): that pad plays it;
//!   on a drum track: a new pad for it; anywhere else: a new drum track with one pad.

use crate::{app::Workspace, samples::SampleFile, theme::Theme};
use gpui::{Context, Entity, Render, SharedString, Window, div, prelude::*, px};
use justice_core::{
    Coalesce, DrumPad, DrumSettings, DrumSound, Instrument, MAX_DRUM_PADS, TrackKind,
};
use std::sync::Arc;

/// A built-in plug-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginKind {
    Subtractive,
    Drums,
}

impl PluginKind {
    /// The instrument a new track or a drop gets.
    pub(crate) fn instrument(self) -> Instrument {
        match self {
            Self::Subtractive => Instrument::default(),
            Self::Drums => Instrument::Drums(DrumSettings::default()),
        }
    }

    /// What tracks playing it are named after ("Drums 2").
    pub(crate) fn track_name(self) -> &'static str {
        match self {
            Self::Subtractive => "Synth",
            Self::Drums => "Drums",
        }
    }
}

/// What is being dragged.
#[derive(Clone, Debug)]
pub(crate) enum Dragged {
    Plugin(PluginKind),
    Sample(SampleFile),
}

impl Dragged {
    fn label(&self) -> SharedString {
        match self {
            Self::Plugin(PluginKind::Subtractive) => "Subtractive".into(),
            Self::Plugin(PluginKind::Drums) => "Drums".into(),
            Self::Sample(sample) => sample.name.clone().into(),
        }
    }
}

/// The chip that follows the pointer.
pub(crate) struct DragGhost {
    label: SharedString,
    theme: Theme,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(crate::theme::RADIUS)
            .bg(t.elevated)
            .border_1()
            .border_color(t.accent)
            .shadow_md()
            .text_size(px(12.0))
            .text_color(t.text)
            .child(self.label.clone())
    }
}

/// Builds the ghost for `on_drag`.
pub(crate) fn ghost(dragged: &Dragged, t: &Theme, cx: &mut gpui::App) -> Entity<DragGhost> {
    let ghost = DragGhost {
        label: dragged.label(),
        theme: t.clone(),
    };
    cx.new(|_| ghost)
}

/// A pad for a sample: named after the file, on the first free note from the kick's.
fn sample_pad(sample: &SampleFile, taken: &[DrumPad]) -> Option<DrumPad> {
    let pitch = (DrumSound::Kick.pitch()..=127)
        .chain((0..DrumSound::Kick.pitch()).rev())
        .find(|pitch| taken.iter().all(|pad| pad.pitch != *pitch))?;
    Some(DrumPad {
        name: sample.name.clone(),
        pitch,
        sound: DrumSound::Kick,
        sample: Some(sample.path.display().to_string()),
        ..DrumPad::new(DrumSound::Kick)
    })
}

impl Workspace {
    /// Drops on a track (`Some(index)`) or below the tracks (`None`).
    pub(crate) fn drop_on_track(
        &mut self,
        dragged: &Dragged,
        track: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        // A new track goes after the one dropped on, or last when dropped below the tracks.
        let after = track.or_else(|| self.project.tracks.len().checked_sub(1));
        match (dragged, track) {
            (Dragged::Plugin(kind), Some(index)) => self.load_plugin_on(*kind, index, cx),
            (Dragged::Plugin(kind), None) => {
                if let Some(last) = after {
                    self.select_track(last, cx);
                }
                self.add_plugin_track(*kind, cx);
            }
            (Dragged::Sample(sample), Some(index))
                if self
                    .project
                    .tracks
                    .get(index)
                    .and_then(|track| track.instrument.as_ref())
                    .and_then(Instrument::drums)
                    .is_some() =>
            {
                self.add_sample_pad(index, sample, cx);
            }
            (Dragged::Sample(sample), _) => {
                if let Some(index) = after {
                    self.select_track(index, cx);
                }
                self.add_sample_track(sample, cx);
            }
        }
    }

    /// Replaces a track's instrument with a plug-in in its default state.
    pub(crate) fn load_plugin_on(
        &mut self,
        kind: PluginKind,
        index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        if kind == PluginKind::Subtractive {
            self.select_track(index, cx);
            self.load_preset(0, false, cx);
            return;
        }
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        if track.kind != TrackKind::Instrument {
            return;
        }
        let track = Arc::make_mut(track);
        track.instrument = Some(kind.instrument());
        if crate::clips::is_automatic_name(&track.name) {
            track.name = self.free_track_name(kind.track_name());
        }
        if self.set_tracks(after, "Load Drums", Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// Adds a track playing a plug-in. A drum track starts with an empty two-bar pattern,
    /// open in the step grid.
    pub(crate) fn add_plugin_track(&mut self, kind: PluginKind, cx: &mut Context<'_, Self>) {
        match kind {
            PluginKind::Subtractive => self.load_preset(0, true, cx),
            PluginKind::Drums => self.add_drum_track(kind.instrument(), "Drums", cx),
        }
    }

    /// Adds a drum track with an empty two-bar pattern at the start, and opens it.
    fn add_drum_track(&mut self, instrument: Instrument, base: &str, cx: &mut Context<'_, Self>) {
        let name = self.free_track_name(base);
        let length = 2 * self.ticks_per_bar();
        if let Some((track, clip)) = self.insert_track_with_clip(name, instrument, length, cx) {
            self.open_piano_roll(track, clip, cx);
        }
    }

    /// Plays a sample on a pad of a drum track.
    pub(crate) fn set_pad_sample(
        &mut self,
        index: usize,
        pad: usize,
        sample: &SampleFile,
        cx: &mut Context<'_, Self>,
    ) {
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        let Some(Instrument::Drums(drums)) = Arc::make_mut(track).instrument.as_mut() else {
            return;
        };
        let Some(pad) = drums.pads.get_mut(pad) else {
            return;
        };
        pad.sample = Some(sample.path.display().to_string());
        pad.name = sample.name.clone();
        self.forget_sample(sample);
        self.set_tracks(after, "Load Sample", Coalesce::No, cx);
    }

    /// Puts a pad back on its built-in sound.
    pub(crate) fn clear_pad_sample(
        &mut self,
        index: usize,
        pad: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        let Some(Instrument::Drums(drums)) = Arc::make_mut(track).instrument.as_mut() else {
            return;
        };
        let Some(pad) = drums.pads.get_mut(pad) else {
            return;
        };
        if pad.sample.take().is_none() {
            return;
        }
        pad.name = pad.sound.name().to_owned();
        self.set_tracks(after, "Remove Sample", Coalesce::No, cx);
    }

    /// Adds a pad playing a sample to a drum track.
    fn add_sample_pad(&mut self, index: usize, sample: &SampleFile, cx: &mut Context<'_, Self>) {
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        let Some(Instrument::Drums(drums)) = Arc::make_mut(track).instrument.as_mut() else {
            return;
        };
        if drums.pads.len() >= MAX_DRUM_PADS {
            self.notify_user(
                format!(
                    "A drum machine has at most {MAX_DRUM_PADS} pads: drop the sample on a pad \
                     to replace its sound."
                ),
                cx,
            );
            return;
        }
        let Some(pad) = sample_pad(sample, &drums.pads) else {
            return;
        };
        drums.pads.push(pad);
        self.forget_sample(sample);
        if self.set_tracks(after, "Add Pad", Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// Adds a drum track with one pad playing the sample, named after it.
    fn add_sample_track(&mut self, sample: &SampleFile, cx: &mut Context<'_, Self>) {
        let Some(pad) = sample_pad(sample, &[]) else {
            return;
        };
        self.forget_sample(sample);
        let instrument = Instrument::Drums(DrumSettings { pads: vec![pad] });
        self.add_drum_track(instrument, &sample.name.clone(), cx);
    }

    /// The engine read the file once; read it again in case it changed or was missing.
    fn forget_sample(&mut self, sample: &SampleFile) {
        if let Some(audio) = self.transport.audio_mut() {
            audio
                .engine
                .forget_sample(&sample.path.display().to_string());
        }
    }
}
