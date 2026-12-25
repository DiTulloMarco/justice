//! Third-party plugins (CLAP, VST3, VST2) in the workspace: finding them, running the ones the project
//! uses, their device cards and their editors.
//!
//! The plugin list comes from a scan in a child process (`justice plugins --json`), so a
//! plugin that crashes while loading takes only the scan down; the last list is kept for the
//! next start. Running plugins live in a [`PluginHost`] on this thread: the workspace keeps it
//! in step with the project after every change, and ticks it about 60 times a second for the
//! plugins' own work (editor drawing, timers, parameter changes from their editors).

use crate::app::{Drag, Workspace};
use crate::effects::DeviceKey;
use crate::help::Help as _;
use crate::region::WorkspaceHandle;
use crate::theme::{self, Theme};
use crate::widgets;
use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, Pixels, SharedString, div,
    prelude::*, px,
};
use justice_core::{Coalesce, Effect, EffectId, EffectKind, Instrument, PluginDevice, TrackKind};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use justice_plugins::{ParamView, PluginHost, PluginInfo, PluginKind};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Parameters a plugin's card shows as knobs; its editor has them all.
const CARD_PARAMS: usize = 8;
/// How many knobs a card has room for: with an editor one row is enough, and the card
/// stays as tall as the others.
pub(crate) const fn card_room(editor: bool) -> usize {
    if editor { CARD_PARAMS / 2 } else { CARD_PARAMS }
}
/// Pointer travel, in pixels, across a parameter's range.
const PARAM_TRAVEL: f32 = 200.0;
/// How often a card's parameter values are read again while they change.
const VIEW_REFRESH: Duration = Duration::from_millis(120);

/// What a plugin device's card shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PluginView {
    /// The plugin is running.
    pub running: bool,
    /// It is installed (in the last scan).
    pub installed: bool,
    /// Why it did not start, if it failed.
    pub failure: Option<String>,
    /// It crashed or hung, and can be reloaded.
    pub crashed: bool,
    /// It has an editor Justice can open, and whether it is open.
    pub editor: bool,
    pub editor_open: bool,
    /// Open, but hidden by a press in Justice's window.
    pub editor_hidden: bool,
    /// The parameters shown as knobs: the user's choice, or the first ones.
    pub params: Vec<ParamView>,
    /// How many parameters it has in all.
    pub total: usize,
    /// The parameter last moved in the editor, when the card doesn't show it.
    pub offered: Option<(u32, String)>,
}

/// Whether a parameter is about the plug-in and not its sound: its bypass (the device has a
/// power button), or how it draws itself. The card's few knobs are not spent on those.
fn is_housekeeping(name: &str) -> bool {
    const WORDS: [&str; 10] = [
        "bypass",
        "view",
        "fft",
        "show",
        "visible",
        "visibility",
        "display",
        "zoom",
        "graph",
        "gui",
    ];
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| WORDS.contains(&word))
}

/// The workspace's plugins.
pub(crate) struct Hosted {
    pub(crate) host: PluginHost,
    /// The installed plugins, for the browser.
    pub(crate) catalog: Arc<Vec<PluginInfo>>,
    /// Cards of the selected track's plugin devices.
    pub(crate) views: Arc<HashMap<DeviceKey, PluginView>>,
    stale: bool,
    refreshed: Option<Instant>,
    pub(crate) scanning: bool,
    /// The plug-in manager's settings (`plugins.json`).
    pub(crate) settings: justice_plugins::manager::PluginSettings,
    /// What the browser lists: the catalog less plug-ins turned off, blocked, or installed
    /// in a preferred format too.
    pub(crate) listed: Arc<Vec<PluginInfo>>,
    /// Libraries that crashed during the last scan, offered for blocking.
    pub(crate) scan_crashed: Vec<(justice_plugins::PluginFormat, std::path::PathBuf)>,
    /// Libraries the last scan could not load, with why.
    pub(crate) failed: Vec<(std::path::PathBuf, String)>,
    /// Late plug-in blocks already logged.
    late_reported: u64,
    /// Editors the current press in Justice's window hid: a press on one's "Close editor"
    /// closes it rather than showing it again.
    pub(crate) hidden_by_press: Vec<DeviceKey>,
    /// Parameter lists read for the cards since the last tick, for editor turns.
    pub(crate) read_params: Vec<(DeviceKey, Vec<ParamView>)>,
    /// What the user chose to show on plug-ins' cards.
    pub(crate) cards: crate::plugin_cards::CardChoices,
    /// The parameter last moved in each device's editor.
    pub(crate) last_moved: HashMap<DeviceKey, u32>,
}

/// Set before the window opens when Justice starts in safe mode (`justice ui --safe`).
pub(crate) static START_SAFE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

impl Hosted {
    pub(crate) fn new(sample_rate: f64) -> Self {
        // Each plug-in in a helper process (`justice plugin-host`), so one that crashes or
        // hangs silences its device instead of taking Justice down. Only the Justice binary
        // has the helper (not test runners).
        let is_justice = std::env::current_exe().is_ok_and(|program| {
            program
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("justice"))
        });
        let mut host = if is_justice && std::env::var_os("JUSTICE_PLUGINS_IN_PROCESS").is_none() {
            PluginHost::isolated(
                sample_rate,
                std::path::PathBuf::from("/proc/self/exe"),
                true,
            )
        } else {
            PluginHost::new(sample_rate)
        };
        let catalog = justice_plugins::load_cache().unwrap_or_default();
        host.set_catalog(catalog.clone());
        let settings = plugin_settings_path()
            .map(|path| justice_plugins::manager::PluginSettings::load(&path))
            .unwrap_or_default();
        host.set_settings(settings.clone());
        let listed = Arc::new(settings.listed(&catalog));
        host.set_safe(START_SAFE.load(std::sync::atomic::Ordering::Relaxed));
        Self {
            host,
            catalog: Arc::new(catalog),
            views: Arc::default(),
            stale: true,
            refreshed: None,
            scanning: false,
            settings,
            listed,
            scan_crashed: Vec::new(),
            failed: justice_plugins::scan::load_failed(),
            late_reported: 0,
            hidden_by_press: Vec::new(),
            read_params: Vec::new(),
            cards: crate::plugin_cards::load(),
            last_moved: HashMap::new(),
        }
    }

    /// The card views need reading again.
    pub(crate) fn invalidate(&mut self) {
        self.stale = true;
    }
}

/// Where the plug-in manager's settings are kept: `plugins.json` beside `browser.json`.
pub(crate) fn plugin_settings_path() -> Option<std::path::PathBuf> {
    Some(justice_audio::config_dir()?.join("plugins.json"))
}

/// The device a plugin becomes in the project.
fn device_of(info: &PluginInfo) -> PluginDevice {
    PluginDevice {
        format: info.format,
        plugin_id: info.id.clone(),
        name: info.name.clone(),
        vendor: info.vendor.clone(),
        state: None,
    }
}

/// Plays the keys pressed in plug-in editor windows into Justice's window too, so shortcuts
/// and the computer keyboard's notes keep working while an editor has the keyboard. The
/// plug-in gets them as well, so typing in it (a preset search) must not also edit the
/// project: plain keys reach Justice only while the computer keyboard plays notes, and even
/// then Backspace, Delete, Enter and the arrows stay the plug-in's. Shortcuts with Ctrl, Alt
/// or Super, and the F keys, always reach Justice.
fn forward_plugin_keys(workspace: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncApp) {
    let keys = justice_plugins::window::take_forwarded_keys();
    if keys.is_empty() {
        return;
    }
    let Ok(Some(handle)) = cx.update(|cx| cx.windows().into_iter().next()) else {
        return;
    };
    let Ok(playing) = workspace.read_with(cx, |workspace, _| workspace.keys.enabled) else {
        return;
    };
    let _ = cx.update_window(handle, |_, window, cx| {
        for key in keys {
            let function_key =
                key.key.len() > 1 && key.key.starts_with('f') && key.key[1..].parse::<u8>().is_ok();
            let shortcut = key.control || key.alt || key.platform || function_key;
            let note_or_space = key.key == "space" || key.key.chars().count() == 1;
            // Releases always pass: they end notes and do nothing else.
            if key.down && !shortcut && !(playing && note_or_space) {
                continue;
            }
            let keystroke = gpui::Keystroke {
                modifiers: gpui::Modifiers {
                    control: key.control,
                    alt: key.alt,
                    shift: key.shift,
                    platform: key.platform,
                    function: false,
                },
                key: key.key,
                key_char: None,
            };
            if key.down && !key.repeat {
                // As if typed in Justice: shortcuts and actions included.
                window.dispatch_keystroke(keystroke, cx);
            } else {
                // Repeats only keep held notes going (a repeated Space must not toggle
                // playback); releases end notes.
                let _ = workspace.update(cx, |workspace, cx| {
                    if key.down {
                        let event = gpui::KeyDownEvent {
                            keystroke,
                            is_held: true,
                        };
                        workspace.on_key_down(&event, window, cx);
                    } else {
                        workspace.on_key_up(&gpui::KeyUpEvent { keystroke }, window, cx);
                    }
                });
            }
        }
    });
}

impl Workspace {
    /// Starts the project's plugins, the tick that serves them, and a fresh scan.
    pub(crate) fn start_plugins(&mut self, cx: &mut Context<'_, Self>) {
        // The engine got the project before its plugins ran: give it the project again, so
        // its plugin tracks play through them (they were silent until the first edit).
        if self.sync_plugins() {
            let position = self.transport.position(self.ticks_per_second());
            self.transport.project_changed(&self.project, position);
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this.update(cx, |this, cx| this.plugin_tick(cx)).is_err() {
                    break;
                }
                forward_plugin_keys(&this, cx);
            }
        })
        .detach();
        self.rescan_plugins(cx);
    }

    /// Starts and stops plugins to match the project; tells the engine when that changed.
    /// Returns whether it did.
    pub(crate) fn sync_plugins(&mut self) -> bool {
        let changed = self.hosted.host.sync(&self.project);
        if changed {
            self.transport.set_plugins(self.hosted.host.slots());
            self.hosted.invalidate();
        }
        changed
    }

    /// Scans for plugins again, in a child process.
    pub(crate) fn rescan_plugins(&mut self, cx: &mut Context<'_, Self>) {
        self.scan_plugins(None, cx);
    }

    /// Scans every plug-in library again (`only`: just that one), in a child process, with
    /// the plug-in manager's folders and blocked libraries.
    pub(crate) fn scan_plugins(
        &mut self,
        only: Option<std::path::PathBuf>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.hosted.scanning {
            return;
        }
        let Ok(program) = std::env::current_exe() else {
            return;
        };
        // Only the Justice binary knows `plugins --json` (not test runners).
        let is_justice = program
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("justice"));
        if !is_justice || std::env::var_os("JUSTICE_NO_PLUGIN_SCAN").is_some() {
            return;
        }
        self.hosted.scanning = true;
        let settings = self.hosted.settings.clone();
        let one = only.clone();
        let task = cx.background_executor().spawn(async move {
            let environment = settings.scan_environment(one.as_deref());
            let result = justice_plugins::scan::scan_isolated_with(&program, &environment);
            if result.is_ok() || one.is_some() {
                return (result, Vec::new());
            }
            // A library crashed the scan: scan them one by one, to keep the others and find
            // which crash.
            let mut report = justice_plugins::ScanReport::default();
            let mut crashed = Vec::new();
            for (format, bundle) in justice_plugins::find_bundles(&settings.search_paths()) {
                let environment = settings.scan_environment(Some(&bundle));
                match justice_plugins::scan::scan_isolated_with(&program, &environment) {
                    Ok(mut one) => {
                        report.plugins.append(&mut one.plugins);
                        report.failed.append(&mut one.failed);
                    }
                    Err(_) => crashed.push((format, bundle)),
                }
            }
            report.plugins.sort_by_key(|info| info.name.to_lowercase());
            if let Err(error) = justice_plugins::save_cache(&report.plugins) {
                eprintln!("justice: plug-in list not saved: {error}");
            }
            (Ok(report), crashed)
        });
        cx.spawn(async move |this, cx| {
            let (result, crashed) = task.await;
            this.update(cx, |this, cx| {
                this.hosted.scanning = false;
                if !crashed.is_empty() {
                    let names: Vec<String> = crashed
                        .iter()
                        .map(|(_, path)| path.display().to_string())
                        .collect();
                    this.notify_user(
                        tr_format!(
                            "These plug-ins crashed while being scanned: {plugins}. The others \
                             were found. Block them in Settings → Plug-ins….",
                            plugins = names.join(", ")
                        ),
                        cx,
                    );
                }
                this.hosted.scan_crashed = crashed;
                match result {
                    Ok(report) => {
                        let mut failed = report.failed;
                        if let Some(only) = &only {
                            let others = this.hosted.failed.iter();
                            failed.extend(others.filter(|(path, _)| path != only).cloned());
                        }
                        failed.sort();
                        if failed != this.hosted.failed {
                            if let Err(error) = justice_plugins::scan::save_failed(&failed) {
                                eprintln!("justice: unloadable plug-ins not saved: {error}");
                            }
                            if failed.len() > this.hosted.failed.len() {
                                this.notify_user(
                                    tr_plural!(
                                        "{n} plug-in file couldn't be loaded: see why in \
                                         Settings → Plug-ins…",
                                        "{n} plug-in files couldn't be loaded: see why in \
                                         Settings → Plug-ins…",
                                        failed.len()
                                    ),
                                    cx,
                                );
                            }
                            this.hosted.failed = failed;
                        }
                        let mut found = report.plugins;
                        // One library rescanned: the rest of the list stays.
                        if let Some(only) = &only {
                            let mut whole: Vec<PluginInfo> = this
                                .hosted
                                .catalog
                                .iter()
                                .filter(|info| info.path != *only)
                                .cloned()
                                .collect();
                            whole.append(&mut found);
                            whole.sort_by_key(|a| a.name.to_lowercase());
                            found = whole;
                            if let Err(error) = justice_plugins::save_cache(&found) {
                                eprintln!("justice: plug-in list not saved: {error}");
                            }
                        }
                        if *this.hosted.catalog != found {
                            this.hosted.host.set_catalog(found.clone());
                            this.hosted.listed = Arc::new(this.hosted.settings.listed(&found));
                            this.hosted.catalog = Arc::new(found);
                            let position = this.transport.position(this.ticks_per_second());
                            if this.sync_plugins() {
                                this.transport.project_changed(&this.project, position);
                            }
                            this.hosted.invalidate();
                        }
                    }
                    Err(error) => this.notify_user(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The plugins' main-thread work, and what it changed.
    fn plugin_tick(&mut self, cx: &mut Context<'_, Self>) {
        let mut restarted = false;
        if let Some(rate) = self
            .transport
            .audio()
            .map(|audio| audio.engine.sample_rate().as_f64())
        {
            restarted |= self.hosted.host.set_sample_rate(rate);
        }
        let tick = self.hosted.host.tick();
        let late = justice_plugins::remote::late_blocks();
        if late > self.hosted.late_reported {
            eprintln!("justice: {late} plug-in blocks late so far");
            self.hosted.late_reported = late;
        }
        if restarted || tick.slots_changed {
            self.transport.set_plugins(self.hosted.host.slots());
            let position = self.transport.position(self.ticks_per_second());
            self.transport.project_changed(&self.project, position);
            self.hosted.invalidate();
        }
        let errors = self.hosted.host.take_errors();
        if !errors.is_empty() {
            self.notify_user(errors.join("; "), cx);
        }
        if tick.dirty {
            self.autosave.plugins_changed = true;
        }
        if tick.dirty && !self.history.is_dirty() {
            self.history.mark_unsaved();
            cx.notify();
        }
        if tick.params_changed || tick.editor_closed {
            self.hosted.invalidate();
        }
        self.poll_plugin_cards();
        let due = self
            .hosted
            .refreshed
            .is_none_or(|at| at.elapsed() >= VIEW_REFRESH);
        if self.hosted.stale && due && self.refresh_plugin_views() {
            cx.notify();
        }
        let lists = std::mem::take(&mut self.hosted.read_params);
        if !lists.is_empty() {
            self.take_editor_turns(lists, cx);
        }
    }

    /// Reads the selected track's plugin cards again. Returns whether they changed.
    pub(crate) fn refresh_plugin_views(&mut self) -> bool {
        self.hosted.stale = false;
        self.hosted.refreshed = Some(Instant::now());
        let mut views = HashMap::new();
        if let Some(track) = self.selected_track.and_then(|i| self.project.tracks.get(i)) {
            let mut devices: Vec<(DeviceKey, &PluginDevice)> = Vec::new();
            if let Some(Instrument::Plugin(device)) = &track.instrument {
                devices.push(((track.id, None), device));
            }
            for effect in &track.effects {
                if let EffectKind::Plugin(device) = &effect.kind {
                    devices.push(((track.id, Some(effect.id)), device));
                }
            }
            for (key, device) in devices {
                let host = &mut self.hosted.host;
                let all = host.params(key);
                let total = all.len();
                // Every parameter, before the card keeps a few: editor turns are found in it.
                self.hosted.read_params.push((key, all.clone()));
                let host = &mut self.hosted.host;
                let editor = host.has_editor(key);
                // Empty slots ("M1: -", "-") say nothing.
                let params = crate::plugin_cards::shown(
                    &all,
                    self.hosted.cards.get(&device.plugin_id),
                    |param| !is_empty_slot(&param.name) && !is_housekeeping(&param.name),
                    card_room(editor),
                );
                let offered = self
                    .hosted
                    .last_moved
                    .get(&key)
                    .filter(|id| params.iter().all(|param| param.id != **id))
                    .and_then(|id| all.iter().find(|param| param.id == *id))
                    .map(|param| (param.id, param.name.clone()));
                views.insert(
                    key,
                    PluginView {
                        running: host.is_running(key),
                        installed: host.info(&device.plugin_id).is_some(),
                        failure: host.failure(key, &device.plugin_id).map(str::to_owned),
                        crashed: host.is_crashed(key),
                        editor,
                        editor_open: host.is_editor_open(key),
                        editor_hidden: host.is_editor_hidden(key),
                        params,
                        total,
                        offered,
                    },
                );
            }
        }
        if *self.hosted.views == views {
            return false;
        }
        self.hosted.views = Arc::new(views);
        true
    }

    /// Starts a crashed plugin again, with the state it last reported.
    /// Whether any track uses a plug-in.
    pub(crate) fn has_plugins(&self) -> bool {
        !justice_project::repair::plugins(&self.project).is_empty()
    }

    /// Leaves safe mode: the project's plug-ins start.
    pub(crate) fn load_plugins(&mut self, cx: &mut Context<'_, Self>) {
        self.hosted.host.set_safe(false);
        if self.sync_plugins() {
            let position = self.transport.position(self.ticks_per_second());
            self.transport.project_changed(&self.project, position);
        }
        let errors = self.hosted.host.take_errors();
        if !errors.is_empty() {
            self.notify_user(errors.join("; "), cx);
        }
        self.refresh_plugin_views();
        cx.notify();
    }

    pub(crate) fn reload_plugin(&mut self, key: DeviceKey, cx: &mut Context<'_, Self>) {
        self.hosted.host.reload(key);
        if self.sync_plugins() {
            let position = self.transport.position(self.ticks_per_second());
            self.transport.project_changed(&self.project, position);
        }
        let errors = self.hosted.host.take_errors();
        if !errors.is_empty() {
            self.notify_user(errors.join("; "), cx);
        }
        self.refresh_plugin_views();
        cx.notify();
    }

    /// A press in Justice's window takes open plug-in windows off the screen; "Show editor"
    /// on the device brings one back.
    pub(crate) fn hide_plugin_editors(&mut self, cx: &mut Context<'_, Self>) {
        self.hosted.hidden_by_press = self.hosted.host.hide_editors();
        if !self.hosted.hidden_by_press.is_empty() {
            self.hosted.invalidate();
            self.refresh_plugin_views();
            cx.notify();
        }
    }

    /// Opens a plugin's editor, shows it when hidden, or closes it when showing.
    pub(crate) fn toggle_plugin_editor(&mut self, key: DeviceKey, cx: &mut Context<'_, Self>) {
        let was_showing = self.hosted.hidden_by_press.contains(&key);
        let showing =
            self.hosted.host.is_editor_open(key) && !self.hosted.host.is_editor_hidden(key);
        if was_showing || showing {
            self.hosted.host.close_editor(key);
        } else {
            let track = self.project.track(key.0);
            let device = track.and_then(|track| match key.1 {
                None => track.instrument.as_ref().and_then(Instrument::plugin),
                Some(effect) => {
                    track
                        .effects
                        .iter()
                        .find(|e| e.id == effect)
                        .and_then(|e| match &e.kind {
                            EffectKind::Plugin(device) => Some(device),
                            _ => None,
                        })
                }
            });
            let title = match (device, track) {
                (Some(device), Some(track)) => format!("{} — {}", device.name, track.name),
                _ => tr("Plug-in").to_owned(),
            };
            if let Err(error) = self.hosted.host.open_editor(key, &title) {
                self.notify_user(
                    tr_format!("The editor did not open: {error}", error = error),
                    cx,
                );
            }
        }
        self.hosted.invalidate();
        self.refresh_plugin_views();
        cx.notify();
    }

    /// Loads an installed plugin: an instrument onto track `index` (or a new track), an
    /// effect at the end of its chain.
    pub(crate) fn load_hosted(
        &mut self,
        info: &PluginInfo,
        index: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let device = device_of(info);
        self.remember_plugin(&info.id);
        match info.kind {
            PluginKind::Instrument => {
                let instrument_track = index.filter(|index| {
                    self.project
                        .tracks
                        .get(*index)
                        .is_some_and(|track| track.kind == TrackKind::Instrument)
                });
                let Some(index) = instrument_track else {
                    if index.is_some() {
                        self.notify_user(
                            tr(
                                "Return and audio tracks don't take instruments: it's on a new \
                             track.",
                            ),
                            cx,
                        );
                    }
                    self.add_track_with(&info.name, Instrument::Plugin(device), cx);
                    self.panels.show(crate::panels::PanelId::Devices);
                    return;
                };
                let mut after = self.project.tracks.clone();
                let track = Arc::make_mut(&mut after[index]);
                track.instrument = Some(Instrument::Plugin(device));
                if crate::clips::is_automatic_name(&track.name, &self.user_presets) {
                    track.name = self.free_track_name(&info.name);
                }
                if self.set_tracks(after, msg("Load Plugin"), Coalesce::No, cx) {
                    self.select_track(index, cx);
                    self.panels.show(crate::panels::PanelId::Devices);
                }
            }
            PluginKind::Effect => {
                let Some(index) = index.or(self.selected_track) else {
                    self.notify_user(tr("Select a track to add the effect to."), cx);
                    return;
                };
                if index >= self.project.tracks.len() {
                    return;
                }
                let id = EffectId::new(self.alloc_id());
                let mut after = self.project.tracks.clone();
                Arc::make_mut(&mut after[index])
                    .effects
                    .push(Effect::new(id, EffectKind::Plugin(device)));
                self.recent_effects.remember(info.id.clone());
                if self.set_tracks(after, msg("Add Effect"), Coalesce::No, cx) {
                    self.select_track(index, cx);
                    self.show_new_device(id, cx);
                    // As for a built-in one: the Channel panel shows it folded where it was
                    // added, so its knobs do not push the fader away.
                    if !self.channel_visible() {
                        self.panels.show(crate::panels::PanelId::Devices);
                    }
                }
            }
        }
    }

    fn start_plugin_param_drag(&mut self, key: DeviceKey, param: &ParamView, y: Pixels) {
        // The drag's first change starts its undo step.
        self.plugin_params.dragging = false;
        let span = (param.max - param.min).max(f64::EPSILON);
        self.drag = Some(Drag::PluginParam {
            key,
            id: param.id,
            min: param.min,
            max: param.max,
            stepped: param.stepped,
            start_y: y,
            start: ((param.value - param.min) / span).clamp(0.0, 1.0),
        });
    }

    /// Follows a plugin knob drag: vertical travel sets the value.
    pub(crate) fn drag_plugin_param(&mut self, y: Pixels, fine: bool, cx: &mut Context<'_, Self>) {
        let Some(Drag::PluginParam {
            key,
            id,
            min,
            max,
            stepped,
            start_y,
            start,
        }) = self.drag
        else {
            return;
        };
        let speed = f64::from(PARAM_TRAVEL) * if fine { 10.0 } else { 1.0 };
        let position = (start + f64::from(f32::from(start_y - y)) / speed).clamp(0.0, 1.0);
        let mut value = min + position * (max - min);
        if stepped {
            value = value.round();
        }
        self.set_plugin_param(key, id, value, true, cx);
    }

    fn set_plugin_param(
        &mut self,
        key: DeviceKey,
        id: u32,
        value: f64,
        drag: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.turn_plugin_param(key, id, value, drag, cx);
        // Shown at once; the plugin's own text for it follows with the next refresh.
        let mut views = (*self.hosted.views).clone();
        if let Some(param) = views
            .get_mut(&key)
            .and_then(|view| view.params.iter_mut().find(|param| param.id == id))
        {
            param.value = value;
        }
        self.hosted.views = Arc::new(views);
        self.hosted.invalidate();
        if !self.history.is_dirty() {
            self.history.mark_unsaved();
        }
        cx.notify();
    }
}

/// A plugin device's card body: its editor button and first parameters.
/// Whether a parameter is an unassigned slot, as plugins name them ("M1: -", "-", "").
fn is_empty_slot(name: &str) -> bool {
    let name = name.trim();
    name.is_empty() || name == "-" || name.ends_with(": -")
}

pub(crate) fn plugin_body(
    t: &Theme,
    ws: &WorkspaceHandle,
    key: DeviceKey,
    device: &PluginDevice,
    view: Option<&PluginView>,
) -> Div {
    let body = div()
        .flex()
        .flex_1()
        .flex_col()
        .justify_center()
        .gap(px(8.0))
        .p(px(10.0))
        .min_w(px(220.0));
    let note = |text: String| {
        div()
            .max_w(px(240.0))
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text_muted)
            .child(text)
    };
    let Some(view) = view.filter(|view| view.running) else {
        let text = if view.is_some_and(|view| !view.installed) {
            tr_format!(
                "{device} is not installed, so this device is silent. Its settings are kept.",
                device = device.name
            )
        } else {
            match view.and_then(|view| view.failure.as_deref()) {
                Some(reason) => tr_format!("{reason}. This device is silent.", reason = reason),
                None => tr_format!(
                    "{device} did not start; this device is silent.",
                    device = device.name
                ),
            }
        };
        if view.and_then(|view| view.failure.as_deref()) == Some(justice_plugins::SAFE_MODE) {
            return body
                .child(note(
                    if START_SAFE.load(std::sync::atomic::Ordering::Relaxed) {
                        tr_format!(
                            "Safe mode: {device} is not loaded, so this device is silent. Its \
                             settings are kept.",
                            device = device.name
                        )
                    } else {
                        tr_format!(
                            "{device} waits for your answer to the recovery banner above. Its \
                             settings are kept.",
                            device = device.name
                        )
                    },
                ))
                .child(
                    button(
                        t,
                        ("plugin-load", crate::dock::device_number(key)),
                        tr("Load plug-ins"),
                    )
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.load_plugins(cx);
                    })),
                );
        }
        let refused = view
            .and_then(|view| view.failure.as_deref())
            .is_some_and(|reason| {
                reason.starts_with(justice_plugins::manager::DISABLED)
                    || reason.starts_with(justice_plugins::manager::BLOCKED)
            });
        if refused {
            return body.child(note(text)).child(
                button(
                    t,
                    ("plugin-manage", crate::dock::device_number(key)),
                    tr("Plug-in manager…"),
                )
                .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_plugin_manager(cx);
                })),
            );
        }
        if view.is_some_and(|view| view.crashed) {
            // A plug-in that crashed can be blocked: never loaded or scanned again.
            let plugin_id = device.plugin_id.clone();
            return body.child(note(text)).child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        button(
                            t,
                            ("plugin-reload", crate::dock::device_number(key)),
                            tr("Reload"),
                        )
                        .on_click(ws.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.reload_plugin(key, cx);
                            },
                        )),
                    )
                    .child(
                        button(
                            t,
                            ("plugin-block", crate::dock::device_number(key)),
                            tr("Block plug-in"),
                        )
                        .on_click(ws.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.block_plugin(&plugin_id, cx);
                            },
                        )),
                    ),
            );
        }
        return body.child(note(text)).child(
            button(
                t,
                ("plugin-rescan", crate::dock::device_number(key)),
                tr("Scan again"),
            )
            .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.rescan_plugins(cx))),
        );
    };
    // In the editor button's row, so that a low dock shows it.
    let offer = view.offered.as_ref().map(|(id, name)| {
        let id = *id;
        button(
            t,
            ("plugin-offer", crate::dock::device_number(key)),
            format!("+ {}", elide(name, 20)),
        )
        .help(tr_format!(
            "Add “{name}”: a knob here for the control last moved in the editor",
            name = name
        ))
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.show_on_card(key, id, cx);
        }))
    });
    let mut body = body;
    if view.editor {
        let label = match (view.editor_open, view.editor_hidden) {
            (true, false) => tr("Close editor"),
            (true, true) => tr("Show editor"),
            _ => tr("Open editor"),
        };
        let editor = button(t, ("plugin-editor", crate::dock::device_number(key)), label).on_click(
            ws.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_plugin_editor(key, cx);
            }),
        );
        body = body.child(div().flex().gap(px(6.0)).child(editor).children(offer));
    }
    let labels = knob_labels(&view.params);
    let knobs = view
        .params
        .iter()
        .zip(labels)
        .enumerate()
        .map(|(index, (param, label))| {
            let span = (param.max - param.min).max(f64::EPSILON);
            let normalized = ((param.value - param.min) / span) as f32;
            let text = compact_value(&param.text);
            let start = param.clone();
            let default = param.default;
            let id = param.id;
            div()
                .id((
                    "plugin-param",
                    crate::dock::device_number(key) * 64 + index as u64,
                ))
                // Wider than the knob, so a value or name a little longer than it still
                // reads whole; four still fit a row.
                .w(px(PARAM_WIDTH))
                .flex()
                .justify_center()
                .child(widgets::knob(t, label, text, normalized, false))
                .help(tr_format!(
                    "{name}: {value}. Right-click for its automation, or to take it off the card",
                    name = param.name,
                    value = param.text
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if event.click_count >= 2 {
                            this.set_plugin_param(key, id, default, false, cx);
                        } else {
                            this.start_plugin_param_drag(key, &start, event.position.y);
                        }
                    }),
                )
                // Right-click: its automation lane, or off the card.
                .on_mouse_down(
                    MouseButton::Right,
                    ws.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let kind = crate::menu::MenuKind::CardParam(key, id);
                        this.open_menu_at(kind, event.position, window, cx);
                    }),
                )
        });
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(2.0))
            .max_w(px(4.0 * 64.0))
            .children(knobs),
    );
    // One line: a second does not fit under two rows of knobs. The help bar has the rest.
    let hidden = view.total > view.params.len();
    let shown = tr_format!(
        "{shown} of {total} shown",
        shown = view.params.len(),
        total = view.total
    );
    if hidden && view.editor {
        body = body.child(
            note(tr("Turn a knob in its window to add it.").to_owned()).help(tr_format!(
                "Parameters: {shown}; turn a knob in the plug-in's window to add it to this card",
                shown = shown
            )),
        );
    } else if hidden {
        body = body.child(note(format!("{shown}.")));
    } else if view.total == 0 {
        body = body.child(note(tr("No parameters to show here.").to_owned()));
    }
    // With every knob taken off there is none to right-click for this.
    if view.params.is_empty() && view.total > 0 {
        let id = ("plugin-usual-card", crate::dock::device_number(key));
        let first = button(t, id, tr("Show the first parameters")).on_click(ws.listener(
            move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.choose_card(key, None, cx);
            },
        ));
        body = body.child(div().flex().child(first));
    }
    body
}

/// Width of a plug-in parameter's knob cell on the card: four to a row.
const PARAM_WIDTH: f32 = 62.0;
/// The most characters of a value that fit a knob cell (10 px monospace).
const VALUE_CHARS: usize = 10;
/// The most characters of a name that fit a knob cell (9 px text).
const LABEL_CHARS: usize = 12;

/// Cuts `text` to at most `max` characters, ending in "…" when cut.
fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// A plug-in's value text ("250.00 ms", "0.00 % (off)") made to fit a knob: spaces
/// collapsed, then while too long, an aside in brackets dropped, trailing zeros of
/// decimals dropped ("250 ms"), the space before the unit dropped ("250ms"), and as a
/// last resort an ellipsis. Never cut mid-text without one.
fn compact_value(text: &str) -> String {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let fits = |text: &str| text.chars().count() <= VALUE_CHARS;
    if !fits(&text)
        && let Some(open) = text.find(" (").or_else(|| text.find(" ["))
        && open > 0
    {
        text.truncate(open);
    }
    if !fits(&text) {
        text = text
            .split(' ')
            .map(trim_decimal_zeros)
            .collect::<Vec<_>>()
            .join(" ");
    }
    if !fits(&text) {
        // "250 ms" → "250ms": only a number's gap before a unit ("ms", "%", "kHz"), so
        // words keep theirs ("1/16 dotted").
        let is_unit = |word: &str| {
            word.chars().count() <= 3 && !word.starts_with(|c: char| c.is_ascii_digit())
        };
        let mut joined = String::with_capacity(text.len());
        let mut words = text.split(' ').peekable();
        while let Some(word) = words.next() {
            joined.push_str(word);
            let unit_follows = words.peek().is_some_and(|next| is_unit(next));
            if words.peek().is_some()
                && !(unit_follows && word.ends_with(|c: char| c.is_ascii_digit() || c == '.'))
            {
                joined.push(' ');
            }
        }
        text = joined;
    }
    elide(&text, VALUE_CHARS)
}

/// "250.00" → "250", "0.50" → "0.5", "-3.10dB" → "-3.1dB"; other words unchanged.
fn trim_decimal_zeros(word: &str) -> String {
    let digits_end = word
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
        .map_or(word.len(), |(i, _)| i);
    let (number, unit) = word.split_at(digits_end);
    if number.matches('.').count() != 1 || !number.chars().any(|c| c.is_ascii_digit()) {
        return word.to_owned();
    }
    let number = number.trim_end_matches('0').trim_end_matches('.');
    let number = if number.is_empty() || number == "-" || number == "+" {
        "0"
    } else {
        number
    };
    format!("{number}{unit}")
}

/// The knobs' names, one per parameter, each fitting a knob cell and none shown twice:
/// a name two parameters share ("Delay Time", for left and right) is told apart by the
/// start of their groups' names when those differ ("Delay Time L", "Delay Time R"), else
/// numbered in the plug-in's order ("Delay Time 1", "Delay Time 2").
fn knob_labels(params: &[ParamView]) -> Vec<String> {
    let plain: Vec<String> = params
        .iter()
        .map(|param| param.name.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let mut labels: Vec<String> = plain.iter().map(|name| elide(name, LABEL_CHARS)).collect();
    // Shared names are found on what is shown, so names alike only once cut count too.
    let mut seen: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, label) in labels.iter().enumerate() {
        seen.entry(label.clone()).or_default().push(index);
    }
    for indices in seen.into_values().filter(|indices| indices.len() > 1) {
        let groups: Vec<&str> = indices.iter().map(|&i| params[i].module.trim()).collect();
        let distinct_groups = groups.iter().all(|group| !group.is_empty())
            && groups
                .iter()
                .enumerate()
                .all(|(a, group)| groups[a + 1..].iter().all(|other| other != group));
        let mut tags: Vec<String> = if distinct_groups {
            groups
                .iter()
                .map(|group| short_group(group, &groups))
                .collect()
        } else {
            Vec::new()
        };
        let unique = !tags.is_empty()
            && tags
                .iter()
                .enumerate()
                .all(|(a, tag)| tags[a + 1..].iter().all(|other| other != tag));
        if !unique {
            tags = (1..=indices.len()).map(|n| n.to_string()).collect();
        }
        for (&index, tag) in indices.iter().zip(tags) {
            let room = LABEL_CHARS.saturating_sub(tag.chars().count() + 1);
            labels[index] = format!("{} {tag}", elide(&plain[index], room));
        }
    }
    labels
}

/// The shortest start of `group`'s last word that no other group in `all` shares
/// ("Left" → "L" beside "Right"), or its whole last word, at most four characters.
fn short_group(group: &str, all: &[&str]) -> String {
    let last = |group: &str| -> String {
        group
            .rsplit(|c: char| c.is_whitespace() || c == '/' || c == ':')
            .find(|word| !word.is_empty())
            .unwrap_or(group)
            .to_owned()
    };
    let word = last(group);
    let others: Vec<String> = all
        .iter()
        .filter(|other| **other != group)
        .map(|other| last(other))
        .collect();
    let chars: Vec<char> = word.chars().collect();
    for len in 1..=chars.len().min(4) {
        let start: String = chars[..len].iter().collect();
        if others.iter().all(|other| !other.starts_with(&start)) {
            return start;
        }
    }
    chars.iter().take(4).collect()
}

fn button(
    t: &Theme,
    id: (&'static str, u64),
    label: impl Into<SharedString>,
) -> gpui::Stateful<Div> {
    let hover = t.elevated;
    div()
        .id(id)
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(theme::RADIUS)
        .bg(t.control)
        .border_1()
        .border_color(t.border)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(crate::theme::FONT_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text)
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_skips_bypass_and_display_settings() {
        for name in ["Bypass", "Current view", "FFT size", "Show mid/side"] {
            assert!(super::is_housekeeping(name), "{name}");
        }
        for name in ["Cutoff", "Dry/Wet", "Reviewed", "Output gain"] {
            assert!(!super::is_housekeeping(name), "{name}");
        }
    }

    fn param(name: &str, module: &str) -> ParamView {
        ParamView {
            id: 0,
            name: name.to_owned(),
            module: module.to_owned(),
            min: 0.0,
            max: 1.0,
            default: 0.0,
            value: 0.0,
            text: String::new(),
            stepped: false,
        }
    }

    #[test]
    fn values_fit_a_knob_whole_or_with_an_ellipsis() {
        assert_eq!(compact_value("250.00 ms"), "250.00 ms");
        assert_eq!(compact_value("1250.00 ms"), "1250.00 ms");
        assert_eq!(compact_value("12500.00 ms"), "12500 ms");
        assert_eq!(compact_value("0.00 % (off)"), "0.00 %");
        assert_eq!(compact_value("-12.50  dB"), "-12.50 dB");
        assert_eq!(compact_value("12345.60 Hz"), "12345.6 Hz");
        assert_eq!(compact_value("123456.70 Hz"), "123456.7Hz");
        assert_eq!(compact_value("Sawtooth wave"), "Sawtooth…");
        assert_eq!(compact_value("1/16 dotted"), "1/16 dott…");
        for text in [
            "250.00 ms",
            "0.00 % (",
            "a very long value text",
            "1.000000000 s",
        ] {
            assert!(compact_value(text).chars().count() <= VALUE_CHARS, "{text}");
        }
    }

    #[test]
    fn shared_names_are_told_apart() {
        let labels = knob_labels(&[
            param("Delay Time", ""),
            param("Feedback", ""),
            param("Delay Time", ""),
        ]);
        assert_eq!(labels, ["Delay Time 1", "Feedback", "Delay Time 2"]);
        let labels = knob_labels(&[
            param("Delay Time", "FX/Left"),
            param("Delay Time", "FX/Right"),
        ]);
        assert_eq!(labels, ["Delay Time L", "Delay Time R"]);
        // Groups that differ only before their last word are numbered.
        let labels = knob_labels(&[param("Level", "Osc 1/Mix"), param("Level", "Osc 2/Mix")]);
        assert_eq!(labels, ["Level 1", "Level 2"]);
        // Names alike only once cut are told apart too, and all fit.
        let labels = knob_labels(&[
            param("Oscillator Pitch A", ""),
            param("Oscillator Pitch B", ""),
        ]);
        assert_eq!(labels, ["Oscillato… 1", "Oscillato… 2"]);
        assert!(
            labels
                .iter()
                .all(|label| label.chars().count() <= LABEL_CHARS)
        );
    }
}
