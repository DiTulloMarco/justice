//! Dragging from the browser: plug-ins onto tracks, samples onto drum pads.
//!
//! What can be dropped where:
//! - an instrument on a track header or lane: it replaces that track's instrument;
//!   on empty space below the tracks or on "+ Add track": a new track playing it;
//! - an effect on a track header or lane: it joins the end of that track's chain;
//!   on the device chain: the end of the shown track's chain;
//! - a sample on the timeline: an audio clip where it was dropped (`audio_tracks`);
//!   on the track headers: a sampler track, or a new pad on a drum track's header;
//!   on a drum pad (device card or drum editor): that pad plays it.

use crate::{app::Workspace, samples::SampleFile, theme::Theme};
use gpui::{Context, Entity, Render, SharedString, Window, div, prelude::*, px};
use justice_core::{
    Coalesce, DrumPad, DrumSettings, DrumSound, Instrument, MAX_DRUM_PADS, TrackKind,
};
use justice_i18n::{msg, tr, tr_format};
use std::sync::Arc;

/// A built-in plug-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginKind {
    Subtractive,
    Drums,
    Piano,
    /// The sampler, empty until a sample is dropped on it.
    Sampler,
    Effect(crate::effects::EffectType),
}

impl PluginKind {
    /// The instrument a new track or a drop gets (the synth's for an effect, never used).
    pub(crate) fn instrument(self) -> Instrument {
        match self {
            Self::Subtractive | Self::Effect(_) => Instrument::default(),
            Self::Drums => Instrument::Drums(DrumSettings::default()),
            Self::Piano => Instrument::Piano(justice_core::PianoSettings::default()),
            Self::Sampler => Instrument::Sampler(justice_core::SamplerSettings::new(String::new())),
        }
    }

    /// The effect, if this is one.
    pub(crate) fn effect(self) -> Option<crate::effects::EffectType> {
        match self {
            Self::Effect(effect) => Some(effect),
            _ => None,
        }
    }

    /// Its name ("Reverb").
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Subtractive => msg("Subtractive"),
            Self::Drums => msg("Drums"),
            Self::Piano => msg("Piano"),
            Self::Sampler => msg("Sampler"),
            Self::Effect(effect) => effect.name(),
        }
    }

    /// What tracks playing it are named after ("Drums 2").
    pub(crate) fn track_name(self) -> &'static str {
        match self {
            Self::Subtractive | Self::Effect(_) => "Synth",
            Self::Drums => "Drums",
            Self::Piano => "Piano",
            Self::Sampler => "Sampler",
        }
    }
}

/// What is being dragged.
#[derive(Clone, Debug)]
pub(crate) enum Dragged {
    Plugin(PluginKind),
    /// An installed plugin (CLAP, VST3, VST2).
    Hosted(justice_plugins::PluginInfo),
    Sample(SampleFile),
    /// A MIDI file from the browser.
    Midi(SampleFile),
}

impl Dragged {
    fn label(&self) -> SharedString {
        match self {
            Self::Plugin(kind) => tr(kind.name()).into(),
            Self::Hosted(info) => info.name.clone().into(),
            Self::Sample(file) | Self::Midi(file) => file.name.clone().into(),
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
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text)
            .child(self.label.clone())
    }
}

/// A track dragged by its header or mixer strip, to another place among the tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DraggedTrack(pub justice_core::TrackId);

/// An effect dragged by its row in the Channel panel, to another place in its chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DraggedEffect(pub justice_core::TrackId, pub justice_core::EffectId);

/// The chip for a dragged track or effect: its name.
pub(crate) fn track_ghost(name: &str, t: &Theme, cx: &mut gpui::App) -> Entity<DragGhost> {
    let ghost = DragGhost {
        label: name.to_owned().into(),
        theme: t.clone(),
    };
    cx.new(|_| ghost)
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
fn sample_pad(sample: &SampleFile, source: String, taken: &[DrumPad]) -> Option<DrumPad> {
    let pitch = (DrumSound::Kick.pitch()..=127)
        .chain((0..DrumSound::Kick.pitch()).rev())
        .find(|pitch| taken.iter().all(|pad| pad.pitch != *pitch))?;
    Some(DrumPad {
        name: sample.name.clone(),
        pitch,
        sound: DrumSound::Kick,
        sample: Some(source),
        ..DrumPad::new(DrumSound::Kick)
    })
}

impl Workspace {
    /// Drops on the track headers: on a header (`Some(index)`) or below them (`None`).
    /// A plug-in replaces the track's instrument, or adds a track below the others; a
    /// sample adds a pad to a drum track, or else becomes a sampler track.
    pub(crate) fn drop_on_header(
        &mut self,
        dragged: &Dragged,
        track: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        match (dragged, track) {
            (Dragged::Plugin(kind), Some(index)) => self.load_plugin_on(*kind, index, cx),
            // An effect needs a track: below the tracks it goes nowhere.
            (Dragged::Plugin(kind), None) if kind.effect().is_some() => {}
            (Dragged::Plugin(kind), None) => self.add_plugin_track_last(*kind, cx),
            (Dragged::Hosted(info), Some(index)) => self.load_hosted(info, Some(index), cx),
            // An effect needs a track: below the tracks it goes nowhere.
            (Dragged::Hosted(info), None) if info.kind == justice_plugins::PluginKind::Effect => {}
            (Dragged::Hosted(info), None) => self.load_hosted(info, None, cx),
            (Dragged::Sample(sample), Some(index)) if self.is_drum_track(index) => {
                self.add_sample_pad(index, sample, cx);
            }
            (Dragged::Midi(file), _) => {
                self.import_midi(std::slice::from_ref(&file.path), None, cx);
            }
            (Dragged::Sample(sample), _) => {
                self.add_sampler_tracks(std::slice::from_ref(sample), track, cx);
            }
        }
    }

    /// Drops on the timeline at window x: a sample becomes an audio clip there; a plug-in
    /// acts as on the track's header.
    pub(crate) fn drop_on_timeline(
        &mut self,
        dragged: &Dragged,
        lane: Option<usize>,
        x: gpui::Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        match dragged {
            Dragged::Midi(file) => {
                self.drop_midi_on_timeline(std::slice::from_ref(&file.path), x, cx);
            }
            Dragged::Sample(sample) => {
                self.drop_samples_on_timeline(std::slice::from_ref(sample), lane, x, cx);
            }
            Dragged::Plugin(kind) => match lane {
                Some(index) => self.load_plugin_on(*kind, index, cx),
                None if kind.effect().is_some() => {}
                None => self.add_plugin_track_last(*kind, cx),
            },
            Dragged::Hosted(info) => match lane {
                Some(index) => self.load_hosted(info, Some(index), cx),
                None if info.kind == justice_plugins::PluginKind::Effect => {}
                None => self.load_hosted(info, None, cx),
            },
        }
    }

    pub(crate) fn is_drum_track(&self, index: usize) -> bool {
        self.project
            .tracks
            .get(index)
            .and_then(|track| track.instrument.as_ref())
            .and_then(Instrument::drums)
            .is_some()
    }

    /// Adds a track playing a plug-in after the last track.
    pub(crate) fn add_plugin_track_last(&mut self, kind: PluginKind, cx: &mut Context<'_, Self>) {
        if let Some(last) = justice_core::arrange::first_return(&self.project.tracks).checked_sub(1)
        {
            self.select_track(last, cx);
        }
        self.add_plugin_track(kind, cx);
    }

    /// Replaces a track's instrument with a plug-in in its default state.
    pub(crate) fn load_plugin_on(
        &mut self,
        kind: PluginKind,
        index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(effect) = kind.effect() {
            self.add_effect(index, effect, cx);
            return;
        }
        // Return and audio tracks take no instrument: it gets a track of its own.
        if self
            .project
            .tracks
            .get(index)
            .is_some_and(|track| track.kind != TrackKind::Instrument)
        {
            self.add_plugin_track_last(kind, cx);
            self.notify_user(
                tr("Return and audio tracks don't take instruments: it's on a new track."),
                cx,
            );
            return;
        }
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
        if crate::clips::is_automatic_name(&track.name, &self.user_presets) {
            track.name = self.free_track_name(kind.track_name());
        }
        let label = match kind {
            PluginKind::Piano => msg("Load Piano"),
            PluginKind::Sampler => msg("Load Sampler"),
            _ => msg("Load Drums"),
        };
        if self.set_tracks(after, label, Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// Adds a track playing a plug-in. A drum track starts without clips: the drum editor
    /// shows it with its "New Pattern" button.
    pub(crate) fn add_plugin_track(&mut self, kind: PluginKind, cx: &mut Context<'_, Self>) {
        match kind {
            PluginKind::Subtractive => self.load_preset(0, true, cx),
            PluginKind::Drums => self.add_drum_track(kind.instrument(), "Drums", cx),
            PluginKind::Piano | PluginKind::Sampler => {
                self.add_track_with(kind.track_name(), kind.instrument(), cx);
            }
            PluginKind::Effect(effect) => match self.effects_owner() {
                Some(owner) => self.add_effect_to(owner, effect, cx),
                None => self.notify_user(tr("Select a track to add the effect to."), cx),
            },
        }
    }

    /// Adds a drum track, without a clip nobody asked for, and shows it in the drum editor,
    /// whose "New Pattern" button makes its first.
    fn add_drum_track(&mut self, instrument: Instrument, base: &str, cx: &mut Context<'_, Self>) {
        if self.add_track_with(base, instrument, cx) {
            self.sequencer.target = None;
            self.panels.show(crate::panels::PanelId::Sequencer);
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
        let source = self.import_sample(sample, cx);
        self.forget_sample(&source);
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
        pad.sample = Some(source);
        pad.name = sample.name.clone();
        self.set_tracks(after, msg("Load Sample"), Coalesce::No, cx);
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
        self.set_tracks(after, msg("Remove Sample"), Coalesce::No, cx);
    }

    /// Adds a pad playing a sample to a drum track.
    pub(crate) fn add_sample_pad(
        &mut self,
        index: usize,
        sample: &SampleFile,
        cx: &mut Context<'_, Self>,
    ) {
        if self
            .project
            .tracks
            .get(index)
            .and_then(|t| t.instrument.as_ref())
            .and_then(Instrument::drums)
            .is_some_and(|d| d.pads.len() >= MAX_DRUM_PADS)
        {
            self.notify_user(
                tr_format!(
                    "A drum machine has at most {pads} pads: drop the sample on a pad to \
                     replace its sound.",
                    pads = MAX_DRUM_PADS
                ),
                cx,
            );
            return;
        }
        let source = self.import_sample(sample, cx);
        self.forget_sample(&source);
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        let Some(Instrument::Drums(drums)) = Arc::make_mut(track).instrument.as_mut() else {
            return;
        };
        let Some(pad) = sample_pad(sample, source, &drums.pads) else {
            return;
        };
        drums.pads.push(pad);
        if self.set_tracks(after, msg("Add Pad"), Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// The engine read the file once; read it again in case it changed or was missing.
    pub(crate) fn forget_sample(&mut self, source: &str) {
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.forget_sample(source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{Project, SampleRate, Tempo, Track, TrackId};

    #[test]
    fn every_instrument_can_be_saved_as_the_browser_adds_it() {
        for kind in [
            PluginKind::Subtractive,
            PluginKind::Drums,
            PluginKind::Piano,
            PluginKind::Sampler,
        ] {
            let mut project = Project::new(
                "New",
                SampleRate::new(48_000).expect("rate"),
                Tempo::new(120.0).expect("tempo"),
            );
            let mut track = Track::new(TrackId::new(1), kind.track_name(), TrackKind::Instrument);
            track.instrument = Some(kind.instrument());
            project.tracks.push(Arc::new(track));
            project.next_id = 2;
            assert_eq!(project.validate(), Ok(()), "{}", kind.name());
            assert!(project.sample_sources().is_empty(), "no file to copy");
        }
    }
}
