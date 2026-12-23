//! Hosted plug-in parameters as project parameters: a turn of one (on its card, or in the
//! plug-in's own editor) is an undo step, and writes automation when its lane exists, like
//! the built-in knobs. [`Param::Plugin`] values are normalized (0..=1); the plug-ins' own
//! ranges are learned from the parameter lists the host reads.
//!
//! Editor turns are found by comparing each refresh of the selected track's parameters
//! with the last values seen. Values Justice set itself are noted first, so they are not
//! taken for turns, and a parameter with automation is left to its lane (its playback moves
//! it).

use crate::app::Workspace;
use gpui::Context;
use justice_core::{Coalesce, Edit, Instrument, Param};
use justice_engine::DeviceKey;
use justice_plugins::ParamView;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Editor turns of one parameter this close together are one undo step.
const EDITOR_GESTURE: Duration = Duration::from_millis(800);

/// A parameter as last seen: its plain value and range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Known {
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

impl Known {
    pub fn normalize(&self, plain: f64) -> f64 {
        let span = self.max - self.min;
        if span.abs() < f64::EPSILON {
            0.0
        } else {
            ((plain - self.min) / span).clamp(0.0, 1.0)
        }
    }

    pub fn plain(&self, normalized: f64) -> f64 {
        self.min + normalized.clamp(0.0, 1.0) * (self.max - self.min)
    }
}

/// What the window knows of the plug-ins' parameters.
#[derive(Default)]
pub(crate) struct PluginParams {
    /// By device, by parameter id.
    known: HashMap<DeviceKey, HashMap<u32, Known>>,
    /// Each parameter's name, for lanes and menus.
    pub names: Arc<HashMap<Param, String>>,
    /// A card drag has made its first change (later ones join its undo step).
    pub dragging: bool,
    /// The last editor turn, to join quick ones into one undo step.
    editor_turn: Option<(Param, Instant)>,
}

fn param_of(key: DeviceKey, id: u32) -> Param {
    Param::Plugin(key.0, key.1, id)
}

impl PluginParams {
    /// Takes a device's parameter list in; returns the parameters that moved since the
    /// last one (normalized before and after).
    pub fn learn(&mut self, key: DeviceKey, params: &[ParamView]) -> Vec<(u32, f64, f64)> {
        let mut moved = Vec::new();
        let known = self.known.entry(key).or_default();
        let mut names: Option<HashMap<Param, String>> = None;
        for view in params {
            let now = Known {
                value: view.value,
                min: view.min,
                max: view.max,
            };
            if let Some(was) = known.insert(view.id, now)
                && (was.value - now.value).abs() > 1e-9
            {
                moved.push((view.id, was.normalize(was.value), now.normalize(now.value)));
            }
            let param = param_of(key, view.id);
            if self.names.get(&param) != Some(&view.name) {
                names
                    .get_or_insert_with(|| (*self.names).clone())
                    .insert(param, view.name.clone());
            }
        }
        if let Some(names) = names {
            self.names = Arc::new(names);
        }
        moved
    }

    /// The parameter as last seen.
    pub fn known(&self, key: DeviceKey, id: u32) -> Option<Known> {
        self.known.get(&key)?.get(&id).copied()
    }

    /// Notes a value Justice sets, so the next refresh does not take it for a turn.
    pub fn expect(&mut self, key: DeviceKey, id: u32, plain: f64) {
        if let Some(known) = self
            .known
            .get_mut(&key)
            .and_then(|params| params.get_mut(&id))
        {
            known.value = plain;
        }
    }

    /// Whether an editor turn of `param` now joins the last one's undo step.
    fn editor_coalesce(&mut self, param: Param) -> Coalesce {
        let now = Instant::now();
        let join = self
            .editor_turn
            .is_some_and(|(last, at)| last == param && now - at < EDITOR_GESTURE);
        self.editor_turn = Some((param, now));
        if join {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        }
    }
}

impl Workspace {
    /// Records a parameter change: automation at the playhead when its lane exists, else
    /// an undo step (merged into the previous one with [`Coalesce::WithPrevious`]).
    fn record_plugin_param(
        &mut self,
        param: Param,
        before: f64,
        after: f64,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) {
        if self.write_automation(param, after, coalesce, cx) {
            return;
        }
        self.commit(
            Edit::SetParam {
                param,
                before,
                after,
            },
            coalesce,
            cx,
        );
    }

    /// A card turn (or reset) of plug-in parameter `id` to `plain`: sent to the plug-in,
    /// and recorded. The first change of a drag starts an undo step; the rest join it.
    pub(crate) fn turn_plugin_param(
        &mut self,
        key: DeviceKey,
        id: u32,
        plain: f64,
        drag: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(known) = self.plugin_params.known(key, id) else {
            self.hosted.host.set_param(key, id, plain);
            return;
        };
        let coalesce = if drag && self.plugin_params.dragging {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.plugin_params.dragging = drag;
        let (before, after) = (known.normalize(known.value), known.normalize(plain));
        self.hosted.host.set_param(key, id, plain);
        self.plugin_params.expect(key, id, plain);
        self.record_plugin_param(param_of(key, id), before, after, coalesce, cx);
    }

    /// After undo or redo of a plug-in parameter's step: the plug-in takes the value.
    pub(crate) fn replay_plugin_edit(&mut self, edit: &Edit, forward: bool) {
        let Edit::SetParam {
            param: Param::Plugin(track, effect, id),
            before,
            after,
        } = *edit
        else {
            return;
        };
        let key = (track, effect);
        let value = if forward { after } else { before };
        let Some(known) = self.plugin_params.known(key, id) else {
            return;
        };
        let plain = known.plain(value);
        self.hosted.host.set_param(key, id, plain);
        self.plugin_params.expect(key, id, plain);
        self.hosted.invalidate();
    }

    /// Parameter lists read for the cards: turns in the plug-ins' editors become undo
    /// steps (or automation, while its lane is being written).
    pub(crate) fn take_editor_turns(
        &mut self,
        lists: Vec<(DeviceKey, Vec<ParamView>)>,
        cx: &mut Context<'_, Self>,
    ) {
        for (key, params) in lists {
            let turns = self.plugin_params.learn(key, &params);
            // One control moved, not a preset loaded: the card offers a knob for it.
            if let [(id, ..)] = turns[..]
                && self.hosted.last_moved.insert(key, id) != Some(id)
            {
                self.hosted.invalidate();
            }
            for (id, before, after) in turns {
                let param = param_of(key, id);
                // Its lane moves it while playing: not a turn.
                if crate::automation::is_automated(&self.project, param) {
                    continue;
                }
                let coalesce = self.plugin_params.editor_coalesce(param);
                self.record_plugin_param(param, before, after, coalesce, cx);
            }
        }
    }

    /// Reads every plug-in parameter of track `index` (for the automation lane's menu).
    pub(crate) fn learn_track_plugin_params(&mut self, index: usize) {
        let Some(track) = self.project.tracks.get(index).cloned() else {
            return;
        };
        let mut keys: Vec<DeviceKey> = Vec::new();
        if let Some(Instrument::Plugin(_)) = &track.instrument {
            keys.push((track.id, None));
        }
        for effect in &track.effects {
            if let justice_core::EffectKind::Plugin(_) = &effect.kind {
                keys.push((track.id, Some(effect.id)));
            }
        }
        for key in keys {
            let params = self.hosted.host.params(key);
            // Read for names; a change seen here is not recorded as a turn.
            let _ = self.plugin_params.learn(key, &params);
        }
    }

    /// The plug-in parameters of track `index` the window knows, by device name.
    pub(crate) fn plugin_param_groups(&self, index: usize) -> Vec<(String, Vec<Param>)> {
        let Some(track) = self.project.tracks.get(index) else {
            return Vec::new();
        };
        let mut devices: Vec<(DeviceKey, String)> = Vec::new();
        if let Some(Instrument::Plugin(device)) = &track.instrument {
            devices.push(((track.id, None), device.name.clone()));
        }
        for effect in &track.effects {
            if let justice_core::EffectKind::Plugin(device) = &effect.kind {
                devices.push(((track.id, Some(effect.id)), device.name.clone()));
            }
        }
        devices
            .into_iter()
            .filter_map(|(key, name)| {
                let params = self.plugin_params.known.get(&key)?;
                let mut ids: Vec<u32> = params.keys().copied().collect();
                ids.sort_unstable();
                let params: Vec<Param> = ids.into_iter().map(|id| param_of(key, id)).collect();
                (!params.is_empty()).then_some((name, params))
            })
            .collect()
    }

    /// A parameter's name as the window shows it: a plug-in's own for its parameters.
    pub(crate) fn param_name(&self, param: Param) -> String {
        match param {
            Param::Plugin(..) => self
                .plugin_params
                .names
                .get(&param)
                .cloned()
                .unwrap_or_else(|| param.name()),
            // Which return it goes to: "Send A: Reverb".
            Param::Send(_, to) => crate::sends::returns(&self.project)
                .find(|(_, track)| track.id == to)
                .map_or_else(
                    || param.name(),
                    |(letter, track)| format!("Send {letter}: {}", track.name),
                ),
            _ => param.name(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::TrackId;

    fn view(id: u32, value: f64) -> ParamView {
        ParamView {
            id,
            name: format!("P{id}"),
            module: String::new(),
            min: 20.0,
            max: 220.0,
            default: 20.0,
            value,
            text: String::new(),
            stepped: false,
        }
    }

    #[test]
    fn learning_finds_what_moved_normalized_and_what_justice_set_is_not_a_turn() {
        let key = (TrackId::new(1), None);
        let mut params = PluginParams::default();
        assert!(
            params.learn(key, &[view(3, 20.0)]).is_empty(),
            "first sight"
        );
        assert_eq!(params.learn(key, &[view(3, 120.0)]), vec![(3, 0.0, 0.5)]);
        params.expect(key, 3, 220.0);
        assert!(params.learn(key, &[view(3, 220.0)]).is_empty());
        assert_eq!(
            params
                .names
                .get(&Param::Plugin(key.0, None, 3))
                .map(String::as_str),
            Some("P3")
        );
        let known = params.known(key, 3).expect("known");
        assert!((known.plain(0.25) - 70.0).abs() < 1e-9);
    }
}
