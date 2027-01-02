//! Plugin scanning and hosting for Justice: CLAP, VST3 and VST2.
//!
//! [`scan`] finds plugins. A [`PluginHost`], on the UI thread, runs the plugins a project
//! uses: [`PluginHost::sync`] loads and retires them as devices come and go, and
//! [`PluginHost::slots`] gives the engine their audio side. The host's
//! [`PluginHost::tick`] must run on the UI thread about 60 times a second: plugins do their
//! main-thread work (timers, editor drawing, parameter changes) there.
//!
//! Each format is a module that starts an [`Instance`]; the host does the rest the same way
//! for all of them. The app runs each plugin in a helper process ([`remote`],
//! [`PluginHost::isolated`]): one that crashes or hangs silences its device instead of taking
//! Justice down. Tests run them in this process ([`PluginHost::new`]).

mod clap;
mod denormals;
pub mod editor;
mod handlers;
mod key;
pub mod manager;
mod processor;
pub mod remote;
pub mod scan;
mod vst2;
mod vst3;
pub mod window;

pub use justice_core::PluginFormat;
pub use scan::{
    PluginInfo, PluginKind, ScanReport, SearchPaths, cache_path, default_paths, find_bundles,
    load_cache, save_cache, scan, scan_bundle, scan_isolated, scan_report,
};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use justice_core::{EffectKind, Instrument, PluginDevice, Project, TrackId};
use justice_engine::{DeviceKey, PluginSlot, PluginSlots, Transport};
use justice_i18n::{msg, tr, tr_format};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// "Its state could not be saved", one whole text for each of `what`: "saved", "read",
/// "restored".
fn state_failed(what: &str) -> &'static str {
    match what {
        "saved" => tr("its state could not be saved"),
        "read" => tr("its state could not be read"),
        _ => tr("its state could not be restored"),
    }
}

/// A plug-in that stopped: `{name} crashed`, one whole text for each reason
/// [`remote`] records (English, compared there); `silent` adds that its device is silent.
pub(crate) fn stopped(name: &str, reason: &str, silent: bool) -> String {
    match (reason, silent) {
        ("stopped responding", false) => tr_format!("{plugin} stopped responding", plugin = name),
        ("stopped responding", true) => tr_format!(
            "{plugin} stopped responding; its device is silent until you reload it",
            plugin = name
        ),
        ("stopped", false) => tr_format!("{plugin} stopped", plugin = name),
        ("stopped", true) => tr_format!(
            "{plugin} stopped; its device is silent until you reload it",
            plugin = name
        ),
        ("loading", _) => tr_format!("{plugin} stopped while loading", plugin = name),
        (_, false) => tr_format!("{plugin} crashed", plugin = name),
        (_, true) => tr_format!(
            "{plugin} crashed; its device is silent until you reload it",
            plugin = name
        ),
    }
}

/// What can go wrong hosting a plugin.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The bundle could not be loaded.
    #[error("{}", tr_format!("could not load {plugin}", plugin = .0))]
    Load(String),
    /// No installed plugin has this id.
    #[error("{}", tr_format!("{plugin} is not installed", plugin = .0))]
    NotInstalled(String),
    /// The plugin failed to start.
    #[error("{0}")]
    Start(String),
    /// Its state could not be saved or restored.
    #[error("{}", state_failed(.0))]
    State(&'static str),
    /// Its editor could not open.
    #[error("{}", tr_format!("its editor could not open: {error}", error = .0))]
    Editor(String),
}

/// A plugin parameter, for a generic editor.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParamView {
    /// The plugin's id for it.
    pub id: u32,
    /// Its name.
    pub name: String,
    /// Its group ("Oscillator 1"), possibly empty.
    pub module: String,
    /// Lowest value.
    pub min: f64,
    /// Highest value.
    pub max: f64,
    /// Default value.
    pub default: f64,
    /// Current value.
    pub value: f64,
    /// The value as the plugin shows it ("440 Hz").
    pub text: String,
    /// Whether it takes whole numbers only.
    pub stepped: bool,
}

/// Whether `JUSTICE_PARAM_LOG` is set: the host then logs, to stderr, how parameter changes
/// reach Justice (for finding why a card does not follow a plug-in).
pub fn param_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JUSTICE_PARAM_LOG").is_some())
}

/// What a [`PluginHost::tick`] saw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    /// A plugin's parameters changed (its editor, or a rescan): refresh their display.
    pub params_changed: bool,
    /// A plugin's state changed: the project has unsaved changes.
    pub dirty: bool,
    /// Plugins were restarted: pass [`PluginHost::slots`] to the engine again.
    pub slots_changed: bool,
    /// An editor was closed.
    pub editor_closed: bool,
}

/// What one plugin's main-thread work saw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstanceTick {
    pub params_changed: bool,
    pub dirty: bool,
    pub editor_closed: bool,
    /// The plugin asked to be restarted (its ports or latency changed).
    pub restart: bool,
}

/// A running plugin, whatever its format. Lives on the UI thread; its audio side is
/// [`Instance::slot`].
pub(crate) trait Instance {
    /// The engine's handle on its audio side.
    fn slot(&self) -> PluginSlot;
    /// Its state, as the plugin saves it.
    fn save_state(&mut self) -> Option<Vec<u8>>;
    /// Its parameters that can be automated and are not hidden.
    fn params(&mut self) -> Vec<ParamView>;
    /// Whether Justice has to look at its values now and then to see changes it is not
    /// told of. A VST3 instance looks at its own state instead, in its helper.
    fn needs_value_poll(&self) -> bool {
        true
    }
    /// The values of only these parameters, for a cheap look at whether they moved.
    fn param_values(&mut self, ids: &[u32]) -> Vec<(u32, f64)> {
        self.params()
            .into_iter()
            .filter(|param| ids.contains(&param.id))
            .map(|param| (param.id, param.value))
            .collect()
    }
    /// Sets a parameter; the plugin takes it with its next block.
    fn set_param(&mut self, id: u32, value: f64);
    /// Whether it has an editor Justice can open.
    fn has_editor(&mut self) -> bool;
    /// Whether it has a sidechain input.
    fn has_sidechain(&self) -> bool {
        false
    }
    /// Tells it whether a track plays into its sidechain input (its latency may change).
    fn set_sidechain(&mut self, _on: bool) {}
    /// Whether its editor is open.
    fn is_editor_open(&self) -> bool;
    /// Opens its editor, or raises it when open.
    fn open_editor(&mut self, title: &str) -> Result<(), PluginError>;
    /// Closes its editor.
    fn close_editor(&mut self);
    /// Takes its open editor off the screen; `open_editor` shows it again.
    fn hide_editor(&mut self) {}
    /// Its main-thread work.
    fn tick(&mut self, now: Instant) -> InstanceTick;
    /// Stops it for good: closes its editor and silences its audio side.
    fn retire(&mut self);
    /// Why it stopped on its own (a helper process that crashed or hung), if it did.
    fn crashed(&self) -> Option<&str> {
        None
    }
    /// The state it last reported, for a reload after a crash.
    fn last_state(&self) -> Option<Vec<u8>> {
        None
    }
    /// How many frames late its output is.
    fn latency(&self) -> u32 {
        0
    }
    /// Asks the plugin for its latency again (some only know it once they have processed).
    fn refresh_latency(&mut self) {}
}

/// Plugin libraries, loaded once and kept while Justice runs (plugins expect their library
/// to outlive every instance, and some do not survive being unloaded).
#[derive(Default)]
pub(crate) struct Libraries {
    clap: HashMap<PathBuf, clack_host::prelude::PluginEntry>,
    vst3: HashMap<PathBuf, Arc<vst3::Module>>,
    vst2: HashMap<PathBuf, Arc<vst2::Library>>,
}

struct Loaded {
    plugin_id: String,
    name: String,
    vendor: String,
    path: PathBuf,
    format: PluginFormat,
    instance: Box<dyn Instance>,
    /// A track plays into its sidechain input.
    keyed: bool,
}

impl Loaded {
    fn set_keyed(&mut self, keyed: bool) {
        if self.keyed != keyed {
            self.keyed = keyed;
            self.instance.set_sidechain(keyed);
            self.instance.slot().set_latency(self.instance.latency());
        }
    }
}

/// Runs the plugins of a project. Lives on the UI thread.
pub struct PluginHost {
    catalog: Vec<PluginInfo>,
    libraries: Libraries,
    loaded: HashMap<DeviceKey, Loaded>,
    sample_rate: f64,
    errors: Vec<String>,
    /// Devices that failed to start, so they are not retried on every edit.
    failed: HashMap<(DeviceKey, String), String>,
    /// The last state of devices taken out of the project, by device and plugin: undoing
    /// the removal brings the plugin back as it was.
    kept: HashMap<(DeviceKey, String), Vec<u8>>,
    /// Devices whose helper crashed or hung, with the state it last reported; they stay
    /// silent until reloaded.
    crashed: HashMap<DeviceKey, (String, Option<Vec<u8>>)>,
    /// Devices whose editor is open but off the screen.
    hidden: std::collections::HashSet<DeviceKey>,
    isolation: Isolation,
    /// Safe mode: plugins stay in the project (with their state) but none is started.
    safe: bool,
    /// The plug-in manager's settings: plug-ins turned off or blocked are not started.
    settings: manager::PluginSettings,
}

/// The reason a plugin did not start in safe mode.
pub const SAFE_MODE: &str = msg("Safe mode: plug-ins are not loaded");

/// Where plugins run.
enum Isolation {
    /// In this process (tests, and when asked to).
    InProcess,
    /// Each in a helper process: `program plugin-host`.
    Helper {
        program: PathBuf,
        /// Live playback (blocks have a deadline) rather than an offline render.
        realtime: bool,
    },
}

impl PluginHost {
    /// A host running plugins at `sample_rate`.
    #[must_use]
    pub fn new(sample_rate: f64) -> Self {
        Self {
            catalog: Vec::new(),
            libraries: Libraries::default(),
            loaded: HashMap::new(),
            sample_rate,
            errors: Vec::new(),
            failed: HashMap::new(),
            kept: HashMap::new(),
            crashed: HashMap::new(),
            hidden: std::collections::HashSet::new(),
            safe: false,
            settings: manager::PluginSettings::default(),
            isolation: Isolation::InProcess,
        }
    }

    /// A host running each plugin in its own helper process, `program plugin-host` (which
    /// must call [`remote::serve`]): a plugin that crashes or hangs takes only its helper
    /// down. `realtime`: for live playback, where a late block is dropped; offline renders
    /// wait for every block.
    #[must_use]
    pub fn isolated(sample_rate: f64, program: PathBuf, realtime: bool) -> Self {
        let mut host = Self::new(sample_rate);
        host.isolation = Isolation::Helper { program, realtime };
        host
    }

    /// Whether the device's plugin crashed (and can be reloaded).
    #[must_use]
    pub fn is_crashed(&self, key: DeviceKey) -> bool {
        self.crashed.contains_key(&key)
    }

    /// Lets a crashed device start again, with the state its plugin last reported; the next
    /// [`PluginHost::sync`] starts it.
    pub fn reload(&mut self, key: DeviceKey) {
        if let Some((plugin_id, state)) = self.crashed.remove(&key) {
            self.failed.remove(&(key, plugin_id.clone()));
            if let Some(state) = state {
                self.kept.insert((key, plugin_id), state);
            }
        }
    }

    /// How many frames late the device's output is (its plugin's latency).
    #[must_use]
    pub fn latency(&self, key: DeviceKey) -> u32 {
        self.loaded
            .get(&key)
            .map_or(0, |loaded| loaded.instance.latency())
    }

    /// The plugins found by the last scan.
    #[must_use]
    pub fn catalog(&self) -> &[PluginInfo] {
        &self.catalog
    }

    /// Why the device at `key` running `plugin_id` did not start, if it failed.
    pub fn failure(&self, key: DeviceKey, plugin_id: &str) -> Option<&str> {
        self.failed
            .get(&(key, plugin_id.to_owned()))
            .map(String::as_str)
    }

    /// Safe mode: plugins are not started (a project whose plugin crashes can still open).
    /// Turning it off lets them start at the next [`Self::sync`].
    pub fn set_safe(&mut self, safe: bool) {
        self.safe = safe;
        if !safe {
            self.failed.retain(|_, reason| reason != SAFE_MODE);
        }
    }

    /// Takes the plug-in manager's settings: devices whose plug-in is now turned off or
    /// blocked stop at the next [`Self::sync`] (keeping their state), and those let back
    /// start.
    pub fn set_settings(&mut self, settings: manager::PluginSettings) {
        self.settings = settings;
        self.failed
            .retain(|_, reason| reason != manager::DISABLED && reason != manager::BLOCKED);
    }

    /// Whether plugins are held back (see [`Self::set_safe`]).
    #[must_use]
    pub const fn is_safe(&self) -> bool {
        self.safe
    }

    /// Sets the plugins found by a scan; devices that failed may be tried again.
    pub fn set_catalog(&mut self, catalog: Vec<PluginInfo>) {
        self.catalog = catalog;
        self.failed.clear();
    }

    /// The installed plugin with this id.
    #[must_use]
    pub fn info(&self, plugin_id: &str) -> Option<&PluginInfo> {
        self.catalog.iter().find(|info| info.id == plugin_id)
    }

    /// Uses `entry` for the CLAP bundle at `path` instead of loading it: for tests, with a
    /// plugin built into the test itself.
    #[doc(hidden)]
    pub fn insert_entry(&mut self, path: PathBuf, entry: clack_host::prelude::PluginEntry) {
        self.libraries.clap.insert(path, entry);
    }

    /// Problems since the last call ("Surge XT is not installed"), to show the user.
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    /// Whether the device's plugin is running.
    #[must_use]
    pub fn is_running(&self, key: DeviceKey) -> bool {
        self.loaded.contains_key(&key)
    }

    /// The engine's view of the running plugins.
    #[must_use]
    pub fn slots(&self) -> PluginSlots {
        self.loaded
            .iter()
            .map(|(key, loaded)| (*key, loaded.instance.slot()))
            .collect()
    }

    /// Starts the plugins the project has and that are not running, and stops the ones it
    /// no longer has. Returns whether the running set changed.
    pub fn sync(&mut self, project: &Project) -> bool {
        let devices = plugin_devices(project);
        let wanted: HashMap<DeviceKey, &PluginDevice> = devices
            .iter()
            .map(|(key, device)| (*key, *device))
            .collect();
        let stale: Vec<DeviceKey> = self
            .loaded
            .iter()
            .filter(|(key, loaded)| {
                wanted.get(key).is_none_or(|device| {
                    device.plugin_id != loaded.plugin_id
                        || self
                            .settings
                            .refusal(&device.plugin_id, device.format)
                            .is_some()
                })
            })
            .map(|(key, _)| *key)
            .collect();
        self.crashed.retain(|key, (plugin_id, _)| {
            wanted
                .get(key)
                .is_some_and(|device| device.plugin_id == *plugin_id)
        });
        // A crashed device that is now blocked or turned off says so instead of "crashed".
        let refused: Vec<DeviceKey> = self
            .crashed
            .keys()
            .filter(|key| {
                wanted.get(*key).is_some_and(|device| {
                    self.settings
                        .refusal(&device.plugin_id, device.format)
                        .is_some()
                })
            })
            .copied()
            .collect();
        for key in refused {
            self.reload(key);
        }
        let mut changed = !stale.is_empty();
        for key in stale {
            self.retire(key, true);
        }
        for (key, device) in devices {
            if self.loaded.contains_key(&key)
                || self.failed.contains_key(&(key, device.plugin_id.clone()))
            {
                continue;
            }
            let state = match self.kept.remove(&(key, device.plugin_id.clone())) {
                Some(state) => Some(state),
                None => match device.state.as_deref().map(|state| BASE64.decode(state)) {
                    Some(Ok(bytes)) => Some(bytes),
                    Some(Err(_)) => {
                        self.errors.push(format!(
                            "{}: {}",
                            device.name,
                            PluginError::State("read")
                        ));
                        None
                    }
                    None => None,
                },
            };
            if let Some(reason) = self.settings.refusal(&device.plugin_id, device.format) {
                // Turned off or blocked: not started, its state kept for when it is let back.
                if let Some(state) = state {
                    self.kept.insert((key, device.plugin_id.clone()), state);
                }
                self.failed
                    .insert((key, device.plugin_id.clone()), reason.to_owned());
                continue;
            }
            if self.safe {
                // Not started; its saved state stays in the project untouched.
                if let Some(state) = state {
                    self.kept.insert((key, device.plugin_id.clone()), state);
                }
                self.failed
                    .insert((key, device.plugin_id.clone()), SAFE_MODE.to_owned());
                continue;
            }
            match self.start(device, state.as_deref()) {
                Ok(loaded) => {
                    self.loaded.insert(key, loaded);
                    changed = true;
                }
                Err(error) => {
                    self.errors.push(format!("{}: {error}", device.name));
                    self.failed
                        .insert((key, device.plugin_id.clone()), error.to_string());
                }
            }
        }
        for (key, device) in plugin_devices(project) {
            if let Some(loaded) = self.loaded.get_mut(&key) {
                let source = device.sidechain.filter(|_| key.1.is_some());
                loaded.set_keyed(source.is_some_and(|id| project.track(id).is_some()));
            }
        }
        changed
    }

    /// Runs at a new sample rate: every plugin restarts with its current state.
    pub fn set_sample_rate(&mut self, sample_rate: f64) -> bool {
        if (sample_rate - self.sample_rate).abs() < f64::EPSILON {
            return false;
        }
        self.sample_rate = sample_rate;
        let keys: Vec<DeviceKey> = self.loaded.keys().copied().collect();
        for key in &keys {
            self.restart(*key);
        }
        !keys.is_empty()
    }

    fn restart(&mut self, key: DeviceKey) {
        let Some(loaded) = self.loaded.get_mut(&key) else {
            return;
        };
        let state = loaded.instance.save_state();
        let device = PluginDevice::new(loaded.plugin_id.clone(), loaded.name.clone());
        let keyed = loaded.keyed;
        self.retire(key, false);
        match self.start(&device, state.as_deref()) {
            Ok(mut loaded) => {
                loaded.set_keyed(keyed);
                self.loaded.insert(key, loaded);
            }
            Err(error) => self.errors.push(format!("{}: {error}", device.name)),
        }
    }

    fn start(
        &mut self,
        device: &PluginDevice,
        state: Option<&[u8]>,
    ) -> Result<Loaded, PluginError> {
        let info = self
            .info(&device.plugin_id)
            .cloned()
            .ok_or_else(|| PluginError::NotInstalled(device.name.clone()))?;
        // The same plugin from another library (its VST3 and its VST2, say) is a second copy
        // of its code in the process; many plugins share hidden state between copies and
        // crash. One format per plugin at a time, unless each runs in its own helper.
        let shared_process = matches!(self.isolation, Isolation::InProcess);
        if let Some(other) = self.loaded.values().find(|loaded| {
            shared_process
                && loaded.path != info.path
                && loaded.name.eq_ignore_ascii_case(&info.name)
                && loaded.vendor.eq_ignore_ascii_case(&info.vendor)
        }) {
            return Err(PluginError::Start(tr_format!(
                "{plugin} is already open as {format}: use {format} here too",
                plugin = info.name,
                format = other.format.label()
            )));
        }
        let rate = self.sample_rate;
        let instance: Box<dyn Instance> = match &self.isolation {
            Isolation::InProcess => start_local(&mut self.libraries, &info, rate, state)?,
            Isolation::Helper { program, realtime } => Box::new(remote::RemoteInstance::start(
                program, &info, rate, state, *realtime,
            )?),
        };
        // The engine reads it when the project is sent: it must be there from the start.
        instance.slot().set_latency(instance.latency());
        Ok(Loaded {
            plugin_id: info.id,
            name: info.name,
            vendor: info.vendor,
            path: info.path,
            format: info.format,
            instance,
            keyed: false,
        })
    }

    /// Stops a plugin. `keep`: remember its state, in case the device comes back (undo).
    fn retire(&mut self, key: DeviceKey, keep: bool) {
        let Some(mut loaded) = self.loaded.remove(&key) else {
            return;
        };
        if keep && let Some(state) = loaded.instance.save_state() {
            self.kept.insert((key, loaded.plugin_id.clone()), state);
        }
        loaded.instance.retire();
    }

    /// Stops every plugin.
    pub fn clear(&mut self) {
        let keys: Vec<DeviceKey> = self.loaded.keys().copied().collect();
        for key in keys {
            self.retire(key, false);
        }
        self.kept.clear();
        self.failed.clear();
        self.crashed.clear();
    }

    /// The device's state, base64, as the plugin saves it now.
    pub fn state(&mut self, key: DeviceKey) -> Option<String> {
        let bytes = match self.loaded.get_mut(&key) {
            Some(loaded) => loaded.instance.save_state()?,
            // A crashed device keeps what its plugin last reported.
            None => self.crashed.get(&key)?.1.clone()?,
        };
        Some(BASE64.encode(bytes))
    }

    /// Writes every running plugin's state into the project's devices, for saving.
    pub fn store_states(&mut self, project: &mut Project) {
        for track in &mut project.tracks {
            let id = track.id;
            let track = Arc::make_mut(track);
            if let Some(Instrument::Plugin(device)) = &mut track.instrument
                && let Some(state) = self.state((id, None))
            {
                device.state = Some(state);
            }
            for effect in &mut track.effects {
                if let EffectKind::Plugin(device) = &mut effect.kind
                    && let Some(state) = self.state((id, Some(effect.id)))
                {
                    device.state = Some(state);
                }
            }
        }
        for effect in &mut project.master.effects {
            if let EffectKind::Plugin(device) = &mut effect.kind
                && let Some(state) = self.state((TrackId::MASTER, Some(effect.id)))
            {
                device.state = Some(state);
            }
        }
    }

    /// The device's parameters that can be automated and are not hidden.
    pub fn params(&mut self, key: DeviceKey) -> Vec<ParamView> {
        self.loaded
            .get_mut(&key)
            .map(|loaded| loaded.instance.params())
            .unwrap_or_default()
    }

    /// Whether the device's values need looking at now and then (see `param_values`).
    #[must_use]
    pub fn needs_value_poll(&self, key: DeviceKey) -> bool {
        self.loaded
            .get(&key)
            .is_some_and(|loaded| loaded.instance.needs_value_poll())
    }

    /// The values of only these parameters of the device: a plug-in may change them
    /// without telling the host (Vital's presets), so a card looks at its own now and then.
    pub fn param_values(&mut self, key: DeviceKey, ids: &[u32]) -> Vec<(u32, f64)> {
        self.loaded
            .get_mut(&key)
            .map(|loaded| loaded.instance.param_values(ids))
            .unwrap_or_default()
    }

    /// Sets a parameter; the plugin takes it with its next block.
    pub fn set_param(&mut self, key: DeviceKey, id: u32, value: f64) {
        if let Some(loaded) = self.loaded.get_mut(&key) {
            loaded.instance.set_param(id, value);
        }
    }

    /// Whether the device's plugin has a sidechain input.
    #[must_use]
    pub fn has_sidechain(&self, key: DeviceKey) -> bool {
        self.loaded
            .get(&key)
            .is_some_and(|loaded| loaded.instance.has_sidechain())
    }

    /// Whether the device's plugin has an editor Justice can open.
    pub fn has_editor(&mut self, key: DeviceKey) -> bool {
        self.loaded
            .get_mut(&key)
            .is_some_and(|loaded| loaded.instance.has_editor())
    }

    /// Whether the device's editor is open.
    #[must_use]
    pub fn is_editor_open(&self, key: DeviceKey) -> bool {
        self.loaded
            .get(&key)
            .is_some_and(|loaded| loaded.instance.is_editor_open())
    }

    /// Whether the device's editor is open but hidden.
    #[must_use]
    pub fn is_editor_hidden(&self, key: DeviceKey) -> bool {
        self.hidden.contains(&key) && self.is_editor_open(key)
    }

    /// Takes every open editor off the screen, and says which were showing.
    pub fn hide_editors(&mut self) -> Vec<DeviceKey> {
        let mut hidden = Vec::new();
        for (&key, loaded) in &mut self.loaded {
            if loaded.instance.is_editor_open() && !self.hidden.contains(&key) {
                loaded.instance.hide_editor();
                hidden.push(key);
            }
        }
        self.hidden.extend(hidden.iter().copied());
        hidden
    }

    /// Opens the device's editor, or shows and raises it when open.
    pub fn open_editor(&mut self, key: DeviceKey, title: &str) -> Result<(), PluginError> {
        self.hidden.remove(&key);
        self.loaded
            .get_mut(&key)
            .ok_or_else(|| PluginError::Editor(tr("the plug-in is not running").to_owned()))?
            .instance
            .open_editor(title)
    }

    /// Closes the device's editor.
    pub fn close_editor(&mut self, key: DeviceKey) {
        self.hidden.remove(&key);
        if let Some(loaded) = self.loaded.get_mut(&key) {
            loaded.instance.close_editor();
        }
    }

    /// Lets every plugin settle before an export: each processes a block of silence, then
    /// says its latency (some plugins only work it out once they run).
    pub fn settle(&mut self) {
        for loaded in self.loaded.values_mut() {
            let slot = loaded.instance.slot();
            let (mut left, mut right) = ([0.0_f32; 64], [0.0_f32; 64]);
            slot.process(&Transport::default(), &[], [&mut left, &mut right]);
            loaded.instance.refresh_latency();
            slot.set_latency(loaded.instance.latency());
        }
    }

    /// Does the plugins' main-thread work. Call about 60 times a second on the UI thread.
    pub fn tick(&mut self) -> Tick {
        let mut tick = Tick::default();
        let now = Instant::now();
        let mut restart = Vec::new();
        let mut lost = Vec::new();
        for (key, loaded) in &mut self.loaded {
            let seen = loaded.instance.tick(now);
            // A new latency moves the other tracks: the project goes to the engine again.
            let latency = loaded.instance.latency();
            let slot = loaded.instance.slot();
            if slot.latency() != latency {
                slot.set_latency(latency);
                tick.slots_changed = true;
            }
            tick.params_changed |= seen.params_changed;
            tick.dirty |= seen.dirty;
            tick.editor_closed |= seen.editor_closed;
            if seen.restart {
                restart.push(*key);
            }
            if loaded.instance.crashed().is_some() {
                lost.push(*key);
            }
        }
        for key in lost {
            let Some(mut loaded) = self.loaded.remove(&key) else {
                continue;
            };
            let reason = loaded.instance.crashed().unwrap_or("crashed").to_owned();
            let state = loaded.instance.last_state();
            loaded.instance.retire();
            self.errors.push(stopped(&loaded.name, &reason, true));
            self.failed.insert(
                (key, loaded.plugin_id.clone()),
                stopped(&loaded.name, &reason, false),
            );
            self.crashed.insert(key, (loaded.plugin_id, state));
            tick.slots_changed = true;
            tick.editor_closed = true;
        }
        for key in restart {
            self.restart(key);
            tick.slots_changed = true;
        }
        tick
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Starts a plugin in this process, loading its library once.
pub(crate) fn start_local(
    libraries: &mut Libraries,
    info: &PluginInfo,
    rate: f64,
    state: Option<&[u8]>,
) -> Result<Box<dyn Instance>, PluginError> {
    Ok(match info.format {
        PluginFormat::Clap => {
            let entry = match libraries.clap.get(&info.path) {
                Some(entry) => entry.clone(),
                None => {
                    let entry = clap::load_entry(&info.path)?;
                    libraries.clap.insert(info.path.clone(), entry.clone());
                    entry
                }
            };
            Box::new(clap::ClapInstance::start(&entry, info, rate, state)?)
        }
        PluginFormat::Vst3 => {
            let module = match libraries.vst3.get(&info.path) {
                Some(module) => Arc::clone(module),
                None => {
                    let module = Arc::new(vst3::Module::load(&info.path)?);
                    libraries
                        .vst3
                        .insert(info.path.clone(), Arc::clone(&module));
                    module
                }
            };
            Box::new(vst3::Vst3Instance::start(&module, info, rate, state)?)
        }
        PluginFormat::Vst2 => {
            let library = match libraries.vst2.get(&info.path) {
                Some(library) => Arc::clone(library),
                None => {
                    let library = Arc::new(vst2::Library::load(&info.path)?);
                    libraries
                        .vst2
                        .insert(info.path.clone(), Arc::clone(&library));
                    library
                }
            };
            Box::new(vst2::Vst2Instance::start(&library, info, rate, state)?)
        }
    })
}

/// Every plugin device in a project.
fn plugin_devices(project: &Project) -> Vec<(DeviceKey, &PluginDevice)> {
    let mut devices = Vec::new();
    // A frozen track plays its recording: its plug-ins need not run.
    for track in project.tracks.iter().filter(|track| track.frozen.is_none()) {
        let id: TrackId = track.id;
        if let Some(Instrument::Plugin(device)) = &track.instrument {
            devices.push(((id, None), device));
        }
        for effect in &track.effects {
            if let EffectKind::Plugin(device) = &effect.kind {
                devices.push(((id, Some(effect.id)), device));
            }
        }
    }
    for effect in &project.master.effects {
        if let EffectKind::Plugin(device) = &effect.kind {
            devices.push(((TrackId::MASTER, Some(effect.id)), device));
        }
    }
    devices
}

/// A file descriptor [`ready_fds`] found ready.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReadyFd {
    pub fd: i32,
    pub read: bool,
    pub write: bool,
    pub error: bool,
}

/// Of `fds` (descriptor, wants read, wants write), the ones ready now. Never blocks.
pub(crate) fn ready_fds(fds: &[(i32, bool, bool)]) -> Vec<ReadyFd> {
    if fds.is_empty() {
        return Vec::new();
    }
    let mut polled: Vec<libc::pollfd> = fds
        .iter()
        .map(|(fd, read, write)| libc::pollfd {
            fd: *fd,
            events: (if *read { libc::POLLIN } else { 0 })
                | (if *write { libc::POLLOUT } else { 0 }),
            revents: 0,
        })
        .collect();
    // SAFETY: `polled` is a valid, exclusively borrowed array of `polled.len()` pollfds, and a
    // zero timeout never blocks.
    #[allow(unsafe_code)]
    let ready = unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, 0) };
    if ready <= 0 {
        return Vec::new();
    }
    polled
        .iter()
        .filter(|fd| fd.revents != 0)
        .map(|fd| ReadyFd {
            fd: fd.fd,
            read: fd.revents & libc::POLLIN != 0,
            write: fd.revents & libc::POLLOUT != 0,
            error: fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0,
        })
        .collect()
}

/// A path's file name, for messages.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// A host with the plugins `project` uses started, for rendering it offline: each in a
/// helper process (`exe` with the `plugin-host` command), unless
/// `JUSTICE_PLUGINS_IN_PROCESS` is set. `catalog` is the installed plugins if known, else
/// the saved scan (scanning again when a plugin is missing from it). Plugins that could
/// not start are in [`PluginHost::take_errors`]: they are silent.
pub fn render_host(
    project: &Project,
    exe: std::path::PathBuf,
    realtime: bool,
    catalog: Option<Vec<PluginInfo>>,
) -> PluginHost {
    let rate = project.sample_rate.as_f64();
    let mut host = if std::env::var_os("JUSTICE_PLUGINS_IN_PROCESS").is_some() {
        PluginHost::new(rate)
    } else {
        PluginHost::isolated(rate, exe, realtime)
    };
    if plugin_devices(project).is_empty() {
        return host;
    }
    let known = catalog.is_some();
    host.set_catalog(catalog.unwrap_or_else(|| load_cache().unwrap_or_default()));
    host.sync(project);
    if !known && !host.take_errors().is_empty() {
        host.set_catalog(scan(&default_paths()).0);
        host.sync(project);
    }
    // Latencies some plug-ins only know once they run, for the compensation.
    host.settle();
    host
}
/// A control's move as a MIDI message on the first channel.
fn midi_message(control: justice_core::controls::Control, value: f32) -> [u8; 3] {
    use justice_core::controls::Control;
    match control {
        Control::PitchBend => {
            let bend = (f32::from(0x2000_i16) * (value.clamp(-1.0, 1.0) + 1.0)).round();
            let bend = (bend as u16).min(0x3fff);
            [0xe0, (bend & 0x7f) as u8, (bend >> 7) as u8]
        }
        Control::Cc(number) => {
            let value = (value.clamp(0.0, 1.0) * 127.0).round() as u8;
            [0xb0, number & 0x7f, value]
        }
    }
}

#[cfg(test)]
mod control_tests {
    use justice_core::controls::Control;

    #[test]
    fn controls_are_midi_messages() {
        let message = super::midi_message;
        assert_eq!(message(Control::PitchBend, 0.0), [0xe0, 0, 64]);
        assert_eq!(message(Control::PitchBend, 1.0), [0xe0, 127, 127]);
        assert_eq!(message(Control::PitchBend, -1.0), [0xe0, 0, 0]);
        assert_eq!(message(Control::SUSTAIN, 1.0), [0xb0, 64, 127]);
    }
}
