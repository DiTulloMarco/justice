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
use justice_i18n::{msg, tr_format};
use justice_plugins::ParamView;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Editor turns of one parameter this close together are one undo step.
const EDITOR_GESTURE: Duration = Duration::from_millis(800);

/// More parameters than this moving between two reads is a preset loaded in the editor.
/// Linked controls (a macro, a stereo link) move a few; a preset moves most of them.
const PRESET_MOVES: usize = 8;

/// What one read of a device's parameters found the editor did.
#[derive(Debug, PartialEq)]
enum EditorChange {
    Nothing,
    /// One control turned: (id, before, after), normalized.
    Turn(u32, f64, f64),
    /// A few moved together: one undo step.
    Linked(Vec<(u32, f64, f64)>),
    /// A preset was loaded. It is not an undo step: undoing it would need the plug-in's
    /// whole earlier state (wavetables, samples), which Justice cannot put back in a
    /// running plug-in, and its parameters alone would restore half a sound.
    Preset,
}

/// A plug-in may take this long to load a preset, telling it in parts (Vital: a few
/// parameters at once, the rest up to a second later). Any change read this soon after a
/// preset still belongs to it.
const PRESET_SETTLE: Duration = Duration::from_millis(2_000);

impl EditorChange {
    /// What a read found, given how long ago the device's last preset was read
    /// (`None`: never). A change while a preset settles is part of it: a card turn made
    /// meanwhile may be overwritten by the rest of the preset, and its undo step would
    /// do nothing.
    fn settled(self, since_preset: Option<Duration>) -> Self {
        match self {
            Self::Turn(..) | Self::Linked(_)
                if since_preset.is_some_and(|since| since < PRESET_SETTLE) =>
            {
                Self::Preset
            }
            change => change,
        }
    }

    /// [`Self::settled`] at `now`, and when the last preset was then read. Only a read that
    /// is a preset by itself starts the wait again: turns during it do not, or a user who
    /// goes on turning knobs after a load would never get an undo step.
    fn settling(self, preset_at: Option<Instant>, now: Instant) -> (Self, Option<Instant>) {
        let loaded = self == Self::Preset;
        let since = preset_at.map(|at| now.duration_since(at));
        (
            self.settled(since),
            if loaded { Some(now) } else { preset_at },
        )
    }

    fn of(turns: Vec<(u32, f64, f64)>) -> Self {
        match turns[..] {
            [] => Self::Nothing,
            [(id, before, after)] => Self::Turn(id, before, after),
            _ if turns.len() <= PRESET_MOVES => Self::Linked(turns),
            _ => Self::Preset,
        }
    }
}

/// A parameter as last seen: its plain value and range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Known {
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

impl Known {
    /// Whether `plain` differs from the value seen by more than a plug-in's rounding. A
    /// value comes back through its state or its 32-bit floats a little off (Vital: 1e-8),
    /// which is not a turn: taken for one, it would be an undo step that does nothing.
    pub fn moved_to(&self, plain: f64) -> bool {
        let span = (self.max - self.min).abs().max(f64::EPSILON);
        (plain - self.value).abs() / span > 1e-6
    }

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
    /// When the shown parameters were last looked at.
    polled: Option<Instant>,
    /// When each device's last preset was read (see [`PRESET_SETTLE`]).
    preset_at: HashMap<DeviceKey, Instant>,
}

/// How often the cards' parameters are looked at while their editor is open.
const CARD_POLL: Duration = Duration::from_millis(250);

/// How many parameters the card does not show are looked at with those it does.
const POLLED_OTHERS: usize = 32;

/// Whether an undo step turns a parameter of the device `key`.
fn edit_touches(edit: &Edit, key: DeviceKey) -> bool {
    let of =
        |param: &Param| matches!(*param, Param::Plugin(track, effect, _) if (track, effect) == key);
    match edit {
        Edit::SetParam { param, .. } => of(param),
        Edit::SetParams { changes, .. } => changes.iter().any(|(param, ..)| of(param)),
        _ => false,
    }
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
            match known.get(&view.id).copied() {
                Some(was) if was.moved_to(now.value) => {
                    known.insert(view.id, now);
                    moved.push((view.id, was.normalize(was.value), now.normalize(now.value)));
                }
                // Rounding: the value seen stays the reference, so slow moves add up.
                Some(was) => {
                    known.insert(
                        view.id,
                        Known {
                            value: was.value,
                            ..now
                        },
                    );
                }
                None => {
                    known.insert(view.id, now);
                }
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

    /// Up to [`POLLED_OTHERS`] of the device's parameters, spread over them all.
    fn some_of(&self, key: DeviceKey) -> Vec<u32> {
        let Some(known) = self.known.get(&key) else {
            return Vec::new();
        };
        let mut ids: Vec<u32> = known.keys().copied().collect();
        ids.sort_unstable();
        let step = ids.len().div_ceil(POLLED_OTHERS).max(1);
        ids.into_iter().step_by(step).collect()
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
    /// While a selected track's plug-in has its editor open, looks at the parameters its
    /// card shows, a few times a second: a plug-in may change them without telling the
    /// host (Vital's presets do). A change reads the whole list again, which tells a turn
    /// from a preset.
    pub(crate) fn poll_plugin_cards(&mut self) {
        let due = self
            .plugin_params
            .polled
            .is_none_or(|at| at.elapsed() >= CARD_POLL);
        if !due {
            return;
        }
        self.plugin_params.polled = Some(Instant::now());
        let views = self.hosted.views.clone();
        let log = justice_plugins::param_log();
        for (key, view) in views.iter() {
            if log {
                eprintln!(
                    "param-log poll {key:?}: view editor_open {} hidden {}, host editor_open {}, {} shown",
                    view.editor_open,
                    view.editor_hidden,
                    self.hosted.host.is_editor_open(*key),
                    view.params.len()
                );
            }
            if !view.editor_open
                || view.editor_hidden
                || view.params.is_empty()
                || !self.hosted.host.needs_value_poll(*key)
            {
                continue;
            }
            let mut ids: Vec<u32> = view.params.iter().map(|param| param.id).collect();
            // A preset may leave the shown ones alone: some of the others are looked at too.
            ids.extend(self.plugin_params.some_of(*key));
            let values = self.hosted.host.param_values(*key, &ids);
            let moved = values.iter().any(|&(id, value)| {
                self.plugin_params
                    .known(*key, id)
                    .is_some_and(|known| known.moved_to(value))
            });
            if log {
                let differ = |list: &mut dyn Iterator<Item = (u32, f64)>| {
                    list.filter(|&(id, value)| {
                        self.plugin_params
                            .known(*key, id)
                            .is_some_and(|known| known.moved_to(value))
                    })
                    .count()
                };
                let full = self.hosted.host.params(*key);
                eprintln!(
                    "param-log poll {key:?}: {} ids, {} values back, {} differ; full read {} params, {} differ; first shown {:?} -> {:?}",
                    ids.len(),
                    values.len(),
                    differ(&mut values.iter().copied()),
                    full.len(),
                    differ(&mut full.iter().map(|p| (p.id, p.value))),
                    ids.first()
                        .and_then(|id| self.plugin_params.known(*key, *id))
                        .map(|k| k.value),
                    values.first().map(|v| v.1),
                );
            }
            if moved {
                self.hosted.invalidate();
                return;
            }
        }
    }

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
        if justice_plugins::param_log() {
            eprintln!(
                "param-log card turn {key:?} param {id}: known {} -> {plain}, step {before:.4} -> {after:.4} ({coalesce:?})",
                known.value
            );
        }
        self.hosted.host.set_param(key, id, plain);
        self.plugin_params.expect(key, id, plain);
        self.record_plugin_param(param_of(key, id), before, after, coalesce, cx);
    }

    /// After undo or redo of a plug-in parameter's step: the plug-in takes the value.
    pub(crate) fn replay_plugin_edit(&mut self, edit: &Edit, forward: bool) {
        if let Edit::SetParams { changes, .. } = edit {
            for &(param, before, after) in changes.iter() {
                self.replay_plugin_edit(
                    &Edit::SetParam {
                        param,
                        before,
                        after,
                    },
                    forward,
                );
            }
            return;
        }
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
        if justice_plugins::param_log() {
            eprintln!(
                "param-log {} {key:?} param {id}: step {before:.4} -> {after:.4}, known {}, sets {plain}",
                if forward { "redo" } else { "undo" },
                known.value
            );
        }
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
            let moved = self.plugin_params.learn(key, &params);
            if justice_plugins::param_log() && !moved.is_empty() {
                eprintln!(
                    "param-log read {key:?}: {} of {} params moved",
                    moved.len(),
                    params.len()
                );
            }
            // One control moved, not a preset loaded: the card offers a knob for it.
            if let [(id, ..)] = moved[..]
                && self.hosted.last_moved.insert(key, id) != Some(id)
            {
                self.hosted.invalidate();
            }
            // Its lane moves it while playing: not a turn.
            let turns: Vec<(u32, f64, f64)> = moved
                .into_iter()
                .filter(|(id, ..)| {
                    !crate::automation::is_automated(&self.project, param_of(key, *id))
                })
                .collect();
            let preset_at = self.plugin_params.preset_at.get(&key).copied();
            let (change, preset_at) = EditorChange::of(turns).settling(preset_at, Instant::now());
            if let Some(at) = preset_at {
                self.plugin_params.preset_at.insert(key, at);
            }
            if justice_plugins::param_log() && change != EditorChange::Nothing {
                eprintln!("param-log read {key:?}: {change:?}");
            }
            match change {
                EditorChange::Nothing => {}
                EditorChange::Preset => {
                    // The device's earlier turns were of the sound it had before: undoing
                    // one now would change a single knob of the new preset.
                    self.history.forget(|edit| edit_touches(edit, key));
                    // With no step to show for it, the plug-in's new state still has to
                    // be saved; it may not say so itself (Vital).
                    self.history.mark_unsaved();
                    self.autosave.plugins_changed = true;
                    cx.notify();
                }
                EditorChange::Turn(id, before, after) => {
                    let param = param_of(key, id);
                    let coalesce = self.plugin_params.editor_coalesce(param);
                    self.record_plugin_param(param, before, after, coalesce, cx);
                }
                EditorChange::Linked(turns) => {
                    // One step for them all, joining the last while the control keeps moving.
                    let coalesce = self
                        .plugin_params
                        .editor_coalesce(param_of(key, turns[0].0));
                    let mut changes = Vec::new();
                    for (id, before, after) in turns {
                        let param = param_of(key, id);
                        if !self.write_automation(param, after, coalesce, cx) {
                            changes.push((param, before, after));
                        }
                    }
                    if !changes.is_empty() {
                        let edit = Edit::SetParams {
                            label: msg("Set Plug-in Controls"),
                            changes: Arc::new(changes),
                        };
                        self.commit(edit, coalesce, cx);
                    }
                }
            }
        }
    }

    /// Reads every plug-in parameter of track `index` (for the automation lane's menu).
    pub(crate) fn learn_track_plugin_params(&mut self, index: usize) {
        // The row after the last track is the master's.
        let owner = self
            .project
            .tracks
            .get(index)
            .map_or(justice_core::TrackId::MASTER, |track| track.id);
        let mut keys: Vec<DeviceKey> = Vec::new();
        let track = self.project.track(owner);
        if let Some(Instrument::Plugin(_)) = track.and_then(|t| t.instrument.as_ref()) {
            keys.push((owner, None));
        }
        for effect in self.project.effects(owner).unwrap_or_default() {
            if let justice_core::EffectKind::Plugin(_) = &effect.kind {
                keys.push((owner, Some(effect.id)));
            }
        }
        for key in keys {
            let params = self.hosted.host.params(key);
            // Read for names; a change seen here is not recorded as a turn.
            let _ = self.plugin_params.learn(key, &params);
        }
    }

    /// The plug-in parameters of `owner` (a track, or the master) the window knows, by device
    /// name.
    pub(crate) fn plugin_param_groups(
        &self,
        owner: justice_core::TrackId,
    ) -> Vec<(String, Vec<Param>)> {
        let mut devices: Vec<(DeviceKey, String)> = Vec::new();
        let track = self.project.track(owner);
        if let Some(Instrument::Plugin(device)) = track.and_then(|t| t.instrument.as_ref()) {
            devices.push(((owner, None), device.name.clone()));
        }
        for effect in self.project.effects(owner).unwrap_or_default() {
            if let justice_core::EffectKind::Plugin(device) = &effect.kind {
                devices.push(((owner, Some(effect.id)), device.name.clone()));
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
                .unwrap_or_else(|| crate::names::param_name(param)),
            // Which return it goes to: "Send A: Reverb".
            Param::Send(_, to) => crate::sends::returns(&self.project)
                .find(|(_, track)| track.id == to)
                .map_or_else(
                    || crate::names::param_name(param),
                    |(letter, track)| {
                        tr_format!(
                            "Send {letter}: {track}",
                            letter = letter,
                            track = track.name
                        )
                    },
                ),
            _ => crate::names::param_name(param),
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

    #[test]
    fn a_value_back_from_the_plugin_rounded_is_not_a_turn() {
        let known = Known {
            value: 0.294_337_460_994_720_47,
            min: 0.0,
            max: 1.0,
        };
        // Vital, after a round-trip of its state (the d0afd93 log).
        assert!(!known.moved_to(0.294_337_451_457_977_3));
        // The smallest card step is far above it.
        assert!(known.moved_to(0.314_337_46));
        // Plain ranges count relative to their span.
        let hz = Known {
            value: 1_000.0,
            min: 20.0,
            max: 20_000.0,
        };
        assert!(!hz.moved_to(1_000.000_1));
        assert!(hz.moved_to(1_001.0));
        // A real small turn, a thousandth of the range.
        assert!(known.moved_to(known.value + 0.001));
        // No span: any change is a move, none is not.
        let fixed = Known {
            value: 3.0,
            min: 3.0,
            max: 3.0,
        };
        assert!(!fixed.moved_to(3.0));
    }

    #[test]
    fn tiny_steps_add_up_until_they_count() {
        let mut params = PluginParams::default();
        let key = (justice_core::TrackId::new(1), None);
        let view = |value: f64| ParamView {
            min: 0.0,
            max: 1.0,
            ..view(1, value)
        };
        params.learn(key, &[view(0.5)]);
        let mut moved = 0;
        for step in 1..=10 {
            // 4e-7 each: under the rounding alone, over it after three.
            moved += params
                .learn(key, &[view(0.5 + f64::from(step) * 4e-7)])
                .len();
        }
        assert!(moved >= 2, "{moved}");
        // The log's two values: not a move.
        params.learn(key, &[view(0.294_337_460_994_720_47)]);
        assert!(
            params
                .learn(key, &[view(0.294_337_451_457_977_3)])
                .is_empty()
        );
    }

    #[test]
    fn a_change_while_a_preset_settles_is_part_of_it() {
        let turn = || EditorChange::Turn(7, 0.1, 0.4);
        // Vital tells its preset in parts: a few params at the load, the rest later.
        let late = Some(Duration::from_millis(900));
        assert_eq!(turn().settled(late), EditorChange::Preset);
        assert_eq!(
            EditorChange::Linked(vec![(1, 0.0, 1.0), (2, 0.0, 1.0)]).settled(late),
            EditorChange::Preset
        );
        // Long after, or with no preset: a turn.
        assert_eq!(turn().settled(Some(Duration::from_secs(3))), turn());
        assert_eq!(turn().settled(None), turn());
        assert_eq!(EditorChange::Nothing.settled(late), EditorChange::Nothing);
    }

    #[test]
    fn turning_on_after_a_preset_gets_undo_steps_again() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let turn = || EditorChange::Turn(7, 0.1, 0.4);
        let (_, mut preset) = EditorChange::Preset.settling(None, start);
        // A knob turned without a pause: two seconds after the load it counts.
        for millis in [500, 1_000, 1_500, 1_900] {
            let change;
            (change, preset) = turn().settling(preset, at(millis));
            assert_eq!(change, EditorChange::Preset, "{millis}");
        }
        assert_eq!(turn().settling(preset, at(2_100)).0, turn());
        // The preset's second part starts the wait again.
        let (_, preset) = EditorChange::Preset.settling(preset, at(900));
        assert_eq!(turn().settling(preset, at(2_100)).0, EditorChange::Preset);
        assert_eq!(turn().settling(preset, at(3_000)).0, turn());
    }

    #[test]
    fn a_preset_forgets_the_devices_turns_only() {
        let a = (TrackId::new(1), None);
        let b = (TrackId::new(1), Some(justice_core::EffectId::new(2)));
        let turn = |key: DeviceKey| Edit::SetParam {
            param: param_of(key, 7),
            before: 0.0,
            after: 1.0,
        };
        assert!(edit_touches(&turn(a), a));
        assert!(!edit_touches(&turn(b), a));
        let linked = Edit::SetParams {
            label: "x",
            changes: Arc::new(vec![(param_of(a, 1), 0.0, 1.0)]),
        };
        assert!(edit_touches(&linked, a) && !edit_touches(&linked, b));
    }

    #[test]
    fn one_control_is_a_turn_a_few_are_linked_many_are_a_preset() {
        assert_eq!(EditorChange::of(Vec::new()), EditorChange::Nothing);
        assert_eq!(
            EditorChange::of(vec![(3, 0.1, 0.4)]),
            EditorChange::Turn(3, 0.1, 0.4)
        );
        let linked = vec![(1, 0.0, 0.5), (2, 1.0, 0.5)];
        assert_eq!(
            EditorChange::of(linked.clone()),
            EditorChange::Linked(linked)
        );
        let preset: Vec<_> = (0..772).map(|id| (id, 0.2, 0.7)).collect();
        assert_eq!(EditorChange::of(preset), EditorChange::Preset);
    }

    #[test]
    fn the_parameters_looked_at_are_spread_over_all() {
        let key = (TrackId::new(1), None);
        let mut params = PluginParams::default();
        assert!(params.some_of(key).is_empty());
        let views: Vec<_> = (0..772).map(|id| view(id, 20.0)).collect();
        params.learn(key, &views);
        let ids = params.some_of(key);
        assert!(ids.len() <= POLLED_OTHERS && ids.len() > POLLED_OTHERS / 2);
        assert!(ids[0] == 0 && ids[ids.len() - 1] > 700);
    }
}
