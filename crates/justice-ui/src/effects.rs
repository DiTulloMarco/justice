//! Effects in a track's device chain: adding, moving, removing, and their cards. Folding any
//! device's card (instrument or effect) is a view setting, kept per track and device.
//!
//! Every change is one undo step: adding, moving and removing replace the track list
//! ([`Edit::SetTracks`]); a power button or knob is a [`Param`].

use crate::app::Workspace;
use crate::controls;
use crate::format;
use crate::region::WorkspaceHandle;
use crate::theme::Theme;
use gpui::{AnyElement, Context, Div, div, prelude::*};
use justice_core::{
    Coalesce, CompressorSettings, DelaySettings, Effect, EffectId, EffectKind, EffectParam,
    EqSettings, Param, PianoParam, Project, ReverbSettings, TrackId,
};
use std::collections::HashSet;
use std::sync::Arc;

/// A device in a chain: a track's instrument (`None`) or one of its effects.
pub(crate) type DeviceKey = (TrackId, Option<EffectId>);

/// The devices whose cards are folded.
pub(crate) type Folded = Arc<HashSet<DeviceKey>>;

/// A built-in effect the browser and the add menu offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EffectType {
    Eq,
    Compressor,
    Delay,
    Reverb,
    Filter,
    Saturation,
    Chorus,
}

impl EffectType {
    pub(crate) const ALL: [Self; 7] = [
        Self::Eq,
        Self::Compressor,
        Self::Filter,
        Self::Saturation,
        Self::Chorus,
        Self::Delay,
        Self::Reverb,
    ];

    pub(crate) fn kind(self) -> EffectKind {
        match self {
            Self::Eq => EffectKind::Eq(EqSettings::default()),
            Self::Compressor => EffectKind::Compressor(CompressorSettings::default()),
            Self::Delay => EffectKind::Delay(DelaySettings::default()),
            Self::Reverb => EffectKind::Reverb(ReverbSettings::default()),
            Self::Filter => EffectKind::Filter(justice_core::FilterEffectSettings::default()),
            Self::Saturation => EffectKind::Saturation(justice_core::SaturationSettings::default()),
            Self::Chorus => EffectKind::Chorus(justice_core::ChorusSettings::default()),
        }
    }

    /// As added to a track. On a return the dry sound already comes from the tracks that
    /// send to it, so there an effect gives only its own.
    fn kind_on(self, track: justice_core::TrackKind) -> EffectKind {
        let mut kind = self.kind();
        if track == justice_core::TrackKind::Bus {
            match &mut kind {
                EffectKind::Delay(delay) => delay.mix = 1.0,
                EffectKind::Reverb(reverb) => reverb.mix = 1.0,
                EffectKind::Chorus(chorus) => chorus.mix = 1.0,
                _ => {}
            }
        }
        kind
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Compressor => "Compressor",
            Self::Delay => "Delay",
            Self::Reverb => "Reverb",
            Self::Filter => "Filter",
            Self::Saturation => "Saturation",
            Self::Chorus => "Chorus",
        }
    }
}

impl Workspace {
    /// Adds an effect at the end of a track's chain and shows it, in the Channel panel or
    /// the device chain.
    pub(crate) fn add_effect(
        &mut self,
        index: usize,
        effect: EffectType,
        cx: &mut Context<'_, Self>,
    ) {
        if index >= self.project.tracks.len() {
            return;
        }
        let id = EffectId::new(self.alloc_id());
        let mut after = self.project.tracks.clone();
        self.recent_effects
            .remember(crate::effect_picker::builtin_key(effect));
        let kind = effect.kind_on(after[index].kind);
        Arc::make_mut(&mut after[index])
            .effects
            .push(Effect::new(id, kind));
        if self.set_tracks(after, "Add Effect", Coalesce::No, cx) {
            self.select_track(index, cx);
            self.show_new_device(id, cx);
            // The Channel panel shows the chain too: leave the bottom dock as it is. There the
            // new effect stays folded (name and on/off), so the sends and fader stay in view.
            if !self.channel_visible() {
                self.panels.show(crate::panels::PanelId::Devices);
            }
        }
    }

    /// Removes an effect from a track.
    pub(crate) fn remove_effect(
        &mut self,
        track: TrackId,
        id: EffectId,
        cx: &mut Context<'_, Self>,
    ) {
        self.edit_chain(track, "Remove Effect", cx, |effects| {
            effects.retain(|effect| effect.id != id);
        });
    }

    /// Takes a track's instrument away, leaving its clips, effects and automation: it is
    /// silent until another is loaded.
    pub(crate) fn remove_instrument(&mut self, track: TrackId, cx: &mut Context<'_, Self>) {
        let mut after = self.project.tracks.clone();
        let Some(slot) = after
            .iter_mut()
            .find(|candidate| candidate.id == track && candidate.instrument.is_some())
        else {
            return;
        };
        let slot = Arc::make_mut(slot);
        slot.instrument = None;
        // "Piano 1" without its piano is a plain track again. A name typed in stays, and so
        // does any name once there are clips, which are called after it.
        if slot.clips.is_empty() && crate::clips::is_automatic_name(&slot.name, &self.user_presets)
        {
            slot.name = self.free_track_name("Track");
        }
        self.set_tracks(after, "Remove Instrument", Coalesce::No, cx);
    }

    /// Moves an effect `by` places along its chain.
    pub(crate) fn move_effect(
        &mut self,
        track: TrackId,
        id: EffectId,
        by: isize,
        cx: &mut Context<'_, Self>,
    ) {
        self.edit_chain(track, "Move Effect", cx, |effects| {
            if let Some(from) = effects.iter().position(|effect| effect.id == id) {
                let to = from.saturating_add_signed(by).min(effects.len() - 1);
                let effect = effects.remove(from);
                effects.insert(to, effect);
            }
        });
    }

    /// An effect dropped on another of its chain takes that one's place; the ones between
    /// move over.
    pub(crate) fn drop_effect(
        &mut self,
        dragged: crate::drag::DraggedEffect,
        onto: EffectId,
        cx: &mut Context<'_, Self>,
    ) {
        let crate::drag::DraggedEffect(track, id) = dragged;
        self.edit_chain(track, "Move Effect", cx, |effects| {
            let place = |id| effects.iter().position(|effect| effect.id == id);
            if let (Some(from), Some(to)) = (place(id), place(onto)) {
                let effect = effects.remove(from);
                effects.insert(to, effect);
            }
        });
    }

    fn edit_chain(
        &mut self,
        track: TrackId,
        label: &'static str,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut Vec<Effect>),
    ) {
        let mut after = self.project.tracks.clone();
        let Some(slot) = after.iter_mut().find(|candidate| candidate.id == track) else {
            return;
        };
        change(&mut Arc::make_mut(slot).effects);
        self.set_tracks(after, label, Coalesce::No, cx);
    }

    /// Folds or unfolds a device's card.
    pub(crate) fn toggle_folded(&mut self, key: DeviceKey, cx: &mut Context<'_, Self>) {
        let folded = Arc::make_mut(&mut self.folded_devices);
        if !folded.remove(&key) {
            folded.insert(key);
        }
        cx.notify();
    }
}

/// An effect's card body: its knobs.
pub(crate) fn effect_body(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    effect: &Effect,
    stacked: bool,
) -> Div {
    let p = |param| Param::Effect(track, effect.id, param);
    let knob = |param, label, format: fn(f64) -> String| {
        controls::knob(t, ws, project, p(param), label, format)
    };
    let gain = |v: f64| format::decibels(v as f32);
    let hertz = |v: f64| format::hertz(v as f32);
    let millis = |v: f64| format::millis(v as f32);
    let percent = |v: f64| format!("{:.0}%", v * 100.0);
    let sections: Vec<(&'static str, Vec<AnyElement>)> = match &effect.kind {
        EffectKind::Eq(_) => vec![
            (
                "CUTS",
                vec![
                    knob(EffectParam::EqLowCut, "Low", crate::channel::low_cut),
                    knob(EffectParam::EqHighCut, "High", crate::channel::high_cut),
                ],
            ),
            (
                "LOW",
                vec![
                    knob(EffectParam::EqLowGain, "Gain", gain),
                    knob(EffectParam::EqLowFreq, "Freq", hertz),
                ],
            ),
            (
                "BELL 1",
                vec![
                    knob(EffectParam::EqBell1Gain, "Gain", gain),
                    knob(EffectParam::EqBell1Freq, "Freq", hertz),
                    knob(EffectParam::EqBell1Q, "Q", |v| format!("{v:.2}")),
                ],
            ),
            (
                "BELL 2",
                vec![
                    knob(EffectParam::EqBell2Gain, "Gain", gain),
                    knob(EffectParam::EqBell2Freq, "Freq", hertz),
                    knob(EffectParam::EqBell2Q, "Q", |v| format!("{v:.2}")),
                ],
            ),
            (
                "MID",
                vec![
                    knob(EffectParam::EqMidGain, "Gain", gain),
                    knob(EffectParam::EqMidFreq, "Freq", hertz),
                    knob(EffectParam::EqMidQ, "Q", |v| format!("{v:.2}")),
                ],
            ),
            (
                "BELL 3",
                vec![
                    knob(EffectParam::EqBell3Gain, "Gain", gain),
                    knob(EffectParam::EqBell3Freq, "Freq", hertz),
                    knob(EffectParam::EqBell3Q, "Q", |v| format!("{v:.2}")),
                ],
            ),
            (
                "HIGH",
                vec![
                    knob(EffectParam::EqHighGain, "Gain", gain),
                    knob(EffectParam::EqHighFreq, "Freq", hertz),
                ],
            ),
        ],
        EffectKind::Compressor(_) => vec![
            (
                "DETECT",
                vec![
                    knob(EffectParam::CompThreshold, "Thresh", gain),
                    knob(EffectParam::CompRatio, "Ratio", |v| format!("{v:.1}:1")),
                ],
            ),
            (
                "TIME",
                vec![
                    knob(EffectParam::CompAttack, "Attack", millis),
                    knob(EffectParam::CompRelease, "Release", millis),
                ],
            ),
            ("OUT", vec![knob(EffectParam::CompMakeup, "Makeup", gain)]),
        ],
        EffectKind::Delay(_) => vec![
            (
                "ECHO",
                vec![
                    knob(EffectParam::DelayTime, "Time", millis),
                    knob(EffectParam::DelayFeedback, "Feedback", percent),
                    controls::selector(
                        t,
                        ws,
                        project,
                        p(EffectParam::DelayPingPong),
                        "Ping-pong",
                        &["Off", "On"],
                    ),
                ],
            ),
            ("OUT", vec![knob(EffectParam::DelayMix, "Mix", percent)]),
        ],
        EffectKind::Reverb(_) => vec![
            (
                "ROOM",
                vec![
                    knob(EffectParam::ReverbSize, "Size", percent),
                    knob(EffectParam::ReverbDamping, "Damping", percent),
                    knob(EffectParam::ReverbPredelay, "Pre-delay", millis),
                ],
            ),
            ("OUT", vec![knob(EffectParam::ReverbMix, "Mix", percent)]),
        ],
        EffectKind::Filter(_) => vec![
            (
                "FILTER",
                vec![
                    controls::selector(
                        t,
                        ws,
                        project,
                        p(EffectParam::FilterType),
                        "Type",
                        &["Low", "Band", "High"],
                    ),
                    knob(EffectParam::FilterCutoff, "Cutoff", hertz),
                    knob(EffectParam::FilterResonance, "Res", |v| format!("{v:.2}")),
                ],
            ),
            ("OUT", vec![knob(EffectParam::FilterMix, "Mix", percent)]),
        ],
        EffectKind::Saturation(_) => vec![
            (
                "DRIVE",
                vec![knob(EffectParam::SaturationDrive, "Drive", gain)],
            ),
            (
                "OUT",
                vec![
                    knob(EffectParam::SaturationOutput, "Output", gain),
                    knob(EffectParam::SaturationMix, "Mix", percent),
                ],
            ),
        ],
        EffectKind::Chorus(_) => vec![
            (
                "SWEEP",
                vec![
                    knob(EffectParam::ChorusRate, "Rate", |v| format!("{v:.2} Hz")),
                    knob(EffectParam::ChorusDepth, "Depth", percent),
                ],
            ),
            ("OUT", vec![knob(EffectParam::ChorusMix, "Mix", percent)]),
        ],
        // A plugin's card body is `hosted::plugin_body`.
        EffectKind::Plugin(_) => Vec::new(),
    };
    let count = sections.len();
    div()
        .flex()
        .flex_1()
        .when(stacked, |body| body.flex_col().min_w(gpui::px(0.0)))
        .children(
            sections
                .into_iter()
                .enumerate()
                .map(|(index, (label, controls))| {
                    let section = crate::dock::section(t, label, controls);
                    let last = index + 1 == count;
                    section
                        .when(stacked || last, Styled::border_r_0)
                        .when(stacked && !last, Styled::border_b_1)
                }),
        )
}

/// The piano's card body.
pub(crate) fn piano_body(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
) -> Div {
    let knob = |param, label, format: fn(f64) -> String| {
        controls::knob(t, ws, project, Param::Piano(track, param), label, format)
    };
    div()
        .flex()
        .flex_1()
        .child(crate::dock::section(
            t,
            "SOUND",
            vec![
                knob(PianoParam::Tone, "Tone", |v| {
                    if v.abs() < 0.005 {
                        "Neutral".to_owned()
                    } else if v < 0.0 {
                        format!("Mellow {:.0}", -v * 100.0)
                    } else {
                        format!("Bright {:.0}", v * 100.0)
                    }
                }),
                knob(PianoParam::Decay, "Decay", |v| format!("{:.0}%", v * 100.0)),
                knob(PianoParam::Release, "Release", |v| format::millis(v as f32)),
            ],
        ))
        .child(
            crate::dock::section(
                t,
                "OUT",
                vec![knob(PianoParam::Gain, "Gain", |v| {
                    format::decibels(v as f32)
                })],
            )
            .border_r_0(),
        )
}
