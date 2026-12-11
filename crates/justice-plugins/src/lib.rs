//! CLAP plugin scanning and hosting for Justice.
//!
//! [`scan`] finds plugins. A [`PluginHost`], on the UI thread, runs the plugins a project
//! uses: [`PluginHost::sync`] loads and retires them as devices come and go, and
//! [`PluginHost::slots`] gives the engine their audio side. The host's
//! [`PluginHost::tick`] must run on the UI thread about 60 times a second: plugins do their
//! main-thread work (timers, editor drawing, parameter changes) there.
//!
//! Plugins run in the Justice process: one that crashes takes Justice with it (ADR-0006).

pub mod editor;
mod handlers;
mod processor;
pub mod scan;

pub use scan::{
    PluginInfo, PluginKind, ScanReport, cache_path, default_paths, find_bundles, load_cache,
    save_cache, scan, scan_bundle, scan_isolated, scan_report,
};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfoBuffer, PluginAudioPorts};
use clack_extensions::note_ports::{NoteDialects, NotePortInfoBuffer, PluginNotePorts};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
use clack_extensions::posix_fd::FdFlags;
use clack_extensions::state::PluginState;
use clack_host::prelude::*;
use editor::{Editor, EditorEvent};
use handlers::{JusticeHost, MainThread, Shared, Signals};
use justice_core::{EffectKind, Instrument, PluginDevice, Project, TrackId};
use justice_engine::{DeviceKey, INTERNAL_BLOCK_FRAMES, PluginSlot, PluginSlots};
use processor::{ClapProcessor, NotePort, PortLayout};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// What can go wrong hosting a plugin.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The bundle could not be loaded.
    #[error("could not load {0}")]
    Load(String),
    /// No installed plugin has this id.
    #[error("{0} is not installed")]
    NotInstalled(String),
    /// The plugin failed to start.
    #[error("{0}")]
    Start(String),
    /// Its state could not be saved or restored.
    #[error("its state could not be {0}")]
    State(&'static str),
    /// Its editor could not open.
    #[error("its editor could not open: {0}")]
    Editor(String),
}

/// Loads a bundle's entry.
pub(crate) fn load_entry(path: &Path) -> Result<PluginEntry, PluginError> {
    // SAFETY: loading a plugin library runs its code; that is what hosting a plugin is. The
    // entry is kept for as long as any of its instances.
    #[allow(unsafe_code)]
    let entry = unsafe { PluginEntry::load(path) };
    entry.map_err(|error| PluginError::Load(format!("{}: {error}", path.display())))
}

/// A plugin parameter, for a generic editor.
#[derive(Clone, Debug, PartialEq)]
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

struct Loaded {
    plugin_id: String,
    name: String,
    instance: PluginInstance<JusticeHost>,
    signals: Arc<Signals>,
    slot: PluginSlot,
    params_in: rtrb::Producer<(u32, f64)>,
    params_out: rtrb::Consumer<(u32, f64)>,
    editor: Option<Editor>,
}

/// Runs the plugins of a project. Lives on the UI thread.
pub struct PluginHost {
    catalog: Vec<PluginInfo>,
    entries: HashMap<PathBuf, PluginEntry>,
    loaded: HashMap<DeviceKey, Loaded>,
    sample_rate: f64,
    errors: Vec<String>,
    /// Devices that failed to start, so they are not retried on every edit.
    failed: HashSet<(DeviceKey, String)>,
    /// The last state of devices taken out of the project, by device and plugin: undoing
    /// the removal brings the plugin back as it was.
    kept: HashMap<(DeviceKey, String), String>,
}

impl PluginHost {
    /// A host running plugins at `sample_rate`.
    #[must_use]
    pub fn new(sample_rate: f64) -> Self {
        Self {
            catalog: Vec::new(),
            entries: HashMap::new(),
            loaded: HashMap::new(),
            sample_rate,
            errors: Vec::new(),
            failed: HashSet::new(),
            kept: HashMap::new(),
        }
    }

    /// The plugins found by the last scan.
    #[must_use]
    pub fn catalog(&self) -> &[PluginInfo] {
        &self.catalog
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

    /// Uses `entry` for the bundle at `path` instead of loading it: for tests, with a plugin
    /// built into the test itself.
    #[doc(hidden)]
    pub fn insert_entry(&mut self, path: PathBuf, entry: PluginEntry) {
        self.entries.insert(path, entry);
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
            .map(|(key, loaded)| (*key, loaded.slot.clone()))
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
                wanted
                    .get(key)
                    .is_none_or(|device| device.plugin_id != loaded.plugin_id)
            })
            .map(|(key, _)| *key)
            .collect();
        let mut changed = !stale.is_empty();
        for key in stale {
            self.retire(key, true);
        }
        for (key, device) in devices {
            if self.loaded.contains_key(&key)
                || self.failed.contains(&(key, device.plugin_id.clone()))
            {
                continue;
            }
            let state = self
                .kept
                .remove(&(key, device.plugin_id.clone()))
                .or_else(|| device.state.clone());
            match self.start(device, state.as_deref()) {
                Ok(loaded) => {
                    self.loaded.insert(key, loaded);
                    changed = true;
                }
                Err(error) => {
                    self.errors.push(format!("{}: {error}", device.name));
                    self.failed.insert((key, device.plugin_id.clone()));
                }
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
        let state = save_state(&mut loaded.instance);
        let device = PluginDevice::new(loaded.plugin_id.clone(), loaded.name.clone());
        self.retire(key, false);
        match self.start(&device, state.as_deref()) {
            Ok(loaded) => {
                self.loaded.insert(key, loaded);
            }
            Err(error) => self.errors.push(format!("{}: {error}", device.name)),
        }
    }

    fn entry(&mut self, path: &Path) -> Result<PluginEntry, PluginError> {
        if let Some(entry) = self.entries.get(path) {
            return Ok(entry.clone());
        }
        let entry = load_entry(path)?;
        self.entries.insert(path.to_path_buf(), entry.clone());
        Ok(entry)
    }

    fn start(&mut self, device: &PluginDevice, state: Option<&str>) -> Result<Loaded, PluginError> {
        let info = self
            .info(&device.plugin_id)
            .cloned()
            .ok_or_else(|| PluginError::NotInstalled(device.name.clone()))?;
        let entry = self.entry(&info.path)?;
        let id = CString::new(info.id.clone()).map_err(|_| PluginError::Start("bad id".into()))?;
        let host = HostInfo::new(
            "Justice",
            "Justice contributors",
            "https://github.com/DiTulloMarco/justice",
            env!("CARGO_PKG_VERSION"),
        )
        .map_err(|error| PluginError::Start(error.to_string()))?;
        let signals = Arc::new(Signals::default());
        let shared_signals = Arc::clone(&signals);
        let name = info.name.clone();
        let mut instance = PluginInstance::<JusticeHost>::new(
            move |_| Shared {
                signals: shared_signals,
                name,
            },
            |shared| MainThread::new(shared),
            &entry,
            &id,
            &host,
        )
        .map_err(|error| PluginError::Start(error.to_string()))?;

        if let Some(state) = state {
            let bytes = BASE64
                .decode(state)
                .map_err(|_| PluginError::State("read"))?;
            let handle = instance.plugin_handle();
            let ext = handle
                .get_extension::<PluginState>()
                .ok_or(PluginError::State("restored"))?;
            ext.load(&handle, &mut bytes.as_slice())
                .map_err(|_| PluginError::State("restored"))?;
        }

        let (inputs, outputs, note_port) = {
            let mut handle = instance.plugin_handle();
            (
                port_layout(&mut handle, true),
                port_layout(&mut handle, false),
                note_port(&mut handle),
            )
        };
        let stopped = instance
            .activate(
                |_, _| (),
                PluginAudioConfiguration {
                    sample_rate: self.sample_rate,
                    min_frames_count: 1,
                    max_frames_count: INTERNAL_BLOCK_FRAMES as u32,
                },
            )
            .map_err(|error| PluginError::Start(error.to_string()))?;
        let (params_in, params_in_rx) = rtrb::RingBuffer::new(1_024);
        let (params_out_tx, params_out) = rtrb::RingBuffer::new(4_096);
        let processor = ClapProcessor::new(
            stopped,
            inputs,
            outputs,
            note_port,
            params_in_rx,
            params_out_tx,
        );
        Ok(Loaded {
            plugin_id: info.id,
            name: info.name,
            instance,
            signals,
            slot: PluginSlot::new(Box::new(processor)),
            params_in,
            params_out,
            editor: None,
        })
    }

    /// Stops a plugin. `keep`: remember its state, in case the device comes back (undo).
    fn retire(&mut self, key: DeviceKey, keep: bool) {
        let Some(mut loaded) = self.loaded.remove(&key) else {
            return;
        };
        if let Some(editor) = loaded.editor.take() {
            editor.close(&mut loaded.instance.plugin_handle());
        }
        if keep && let Some(state) = save_state(&mut loaded.instance) {
            self.kept.insert((key, loaded.plugin_id.clone()), state);
        }
        loaded.slot.with(|processor| processor.retire());
        // The audio side is gone: the instance can stop. (Dropping it destroys it.)
        let _ = loaded.instance.try_deactivate();
    }

    /// Stops every plugin.
    pub fn clear(&mut self) {
        let keys: Vec<DeviceKey> = self.loaded.keys().copied().collect();
        for key in keys {
            self.retire(key, false);
        }
        self.kept.clear();
        self.failed.clear();
    }

    /// The device's state, base64, as the plugin saves it now.
    pub fn state(&mut self, key: DeviceKey) -> Option<String> {
        save_state(&mut self.loaded.get_mut(&key)?.instance)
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
    }

    /// The device's parameters that can be automated and are not hidden.
    pub fn params(&mut self, key: DeviceKey) -> Vec<ParamView> {
        let Some(loaded) = self.loaded.get_mut(&key) else {
            return Vec::new();
        };
        let handle = loaded.instance.plugin_handle();
        let Some(ext) = handle.get_extension::<PluginParams>() else {
            return Vec::new();
        };
        let mut buffer = ParamInfoBuffer::new();
        let mut text = [0_u8; 128];
        let mut params = Vec::new();
        for index in 0..ext.count(&handle) {
            let Some(info) = ext.get_info(&handle, index, &mut buffer) else {
                continue;
            };
            if info.flags.contains(ParamInfoFlags::IS_HIDDEN)
                || !info.flags.contains(ParamInfoFlags::IS_AUTOMATABLE)
            {
                continue;
            }
            let (id, flags) = (info.id, info.flags);
            let name = String::from_utf8_lossy(info.name).trim().to_owned();
            let module = String::from_utf8_lossy(info.module).trim().to_owned();
            let (min, max, default) = (info.min_value, info.max_value, info.default_value);
            let value = ext.get_value(&handle, id).unwrap_or(default);
            let shown = ext
                .value_to_text(&handle, id, value, &mut text)
                .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
                .unwrap_or_else(|_| format!("{value:.2}"));
            params.push(ParamView {
                id: id.get(),
                name,
                module,
                min,
                max,
                default,
                value,
                text: shown,
                stepped: flags.contains(ParamInfoFlags::IS_STEPPED),
            });
        }
        params
    }

    /// Sets a parameter; the plugin takes it with its next block.
    pub fn set_param(&mut self, key: DeviceKey, id: u32, value: f64) {
        if let Some(loaded) = self.loaded.get_mut(&key) {
            let _ = loaded.params_in.push((id, value));
        }
    }

    /// Whether the device's plugin has an editor Justice can open.
    pub fn has_editor(&mut self, key: DeviceKey) -> bool {
        let Some(loaded) = self.loaded.get_mut(&key) else {
            return false;
        };
        let Some(gui) = loaded.instance.access_handler(|h| h.gui_ext.get()) else {
            return false;
        };
        Editor::is_supported(&gui, &mut loaded.instance.plugin_handle())
    }

    /// Whether the device's editor is open.
    #[must_use]
    pub fn is_editor_open(&self, key: DeviceKey) -> bool {
        self.loaded
            .get(&key)
            .is_some_and(|loaded| loaded.editor.is_some())
    }

    /// Opens the device's editor, or raises it when open.
    pub fn open_editor(&mut self, key: DeviceKey, title: &str) -> Result<(), PluginError> {
        let loaded = self
            .loaded
            .get_mut(&key)
            .ok_or_else(|| PluginError::Editor("the plugin is not running".into()))?;
        if let Some(editor) = &loaded.editor {
            editor.raise(&mut loaded.instance.plugin_handle());
            return Ok(());
        }
        let gui = loaded
            .instance
            .access_handler(|h| h.gui_ext.get())
            .ok_or_else(|| PluginError::Editor("the plugin has no editor".into()))?;
        let editor = Editor::open(gui, &mut loaded.instance.plugin_handle(), title)?;
        loaded.editor = Some(editor);
        Ok(())
    }

    /// Closes the device's editor.
    pub fn close_editor(&mut self, key: DeviceKey) {
        if let Some(loaded) = self.loaded.get_mut(&key)
            && let Some(editor) = loaded.editor.take()
        {
            editor.close(&mut loaded.instance.plugin_handle());
        }
    }

    /// Does the plugins' main-thread work. Call about 60 times a second on the UI thread.
    pub fn tick(&mut self) -> Tick {
        let mut tick = Tick::default();
        let now = Instant::now();
        let mut restart = Vec::new();
        for (key, loaded) in &mut self.loaded {
            let signals = Arc::clone(&loaded.signals);
            if Signals::take(&signals.callback) {
                loaded.instance.call_on_main_thread_callback();
            }
            let (timer_ext, fd_ext) = loaded
                .instance
                .access_handler(|h| (h.timer_ext.get(), h.fd_ext.get()));
            if let Some(timer_ext) = timer_ext {
                let due = loaded.instance.access_handler(|h| h.due_timers(now));
                for id in due {
                    timer_ext.on_timer(&loaded.instance.plugin_handle(), id);
                }
            }
            if let Some(fd_ext) = fd_ext {
                let fds = loaded.instance.access_handler(|h| h.fds.borrow().clone());
                for (fd, flags) in ready_fds(&fds) {
                    fd_ext.on_fd(&loaded.instance.plugin_handle(), fd, flags);
                }
            }

            if let Some(editor) = &mut loaded.editor {
                match editor.poll() {
                    EditorEvent::Closed => {
                        if let Some(editor) = loaded.editor.take() {
                            editor.close(&mut loaded.instance.plugin_handle());
                        }
                        tick.editor_closed = true;
                    }
                    EditorEvent::Resized(width, height) => {
                        editor.user_resized(&mut loaded.instance.plugin_handle(), width, height);
                    }
                    EditorEvent::None => {}
                }
            }
            let resize = signals.gui_resize.lock().ok().and_then(|mut r| r.take());
            if let (Some(size), Some(editor)) = (resize, &mut loaded.editor) {
                editor.plugin_resized(size);
            }
            if Signals::take(&signals.gui_closed)
                && let Some(editor) = loaded.editor.take()
            {
                editor.close(&mut loaded.instance.plugin_handle());
                tick.editor_closed = true;
            }
            Signals::take(&signals.gui_show);

            while loaded.params_out.pop().is_ok() {
                tick.params_changed = true;
                tick.dirty = true;
            }
            if Signals::take(&signals.params_changed) {
                tick.params_changed = true;
            }
            if Signals::take(&signals.dirty) {
                tick.dirty = true;
            }
            if Signals::take(&signals.restart) {
                restart.push(*key);
            }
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

/// Every plugin device in a project.
fn plugin_devices(project: &Project) -> Vec<(DeviceKey, &PluginDevice)> {
    let mut devices = Vec::new();
    for track in &project.tracks {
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
    devices
}

fn save_state(instance: &mut PluginInstance<JusticeHost>) -> Option<String> {
    let handle = instance.plugin_handle();
    let ext = handle.get_extension::<PluginState>()?;
    let mut bytes = Vec::new();
    ext.save(&handle, &mut bytes).ok()?;
    Some(BASE64.encode(bytes))
}

fn port_layout(handle: &mut PluginMainThreadHandle<'_>, is_input: bool) -> PortLayout {
    let Some(ext) = handle.get_extension::<PluginAudioPorts>() else {
        // A plugin without the extension: assume stereo out, no input.
        return if is_input {
            PortLayout::default()
        } else {
            PortLayout {
                channels: vec![2],
                main: Some(0),
            }
        };
    };
    let mut buffer = AudioPortInfoBuffer::new();
    let mut layout = PortLayout::default();
    for index in 0..ext.count(handle, is_input) {
        let Some(info) = ext.get(handle, index, is_input, &mut buffer) else {
            continue;
        };
        if info.flags.contains(AudioPortFlags::IS_MAIN) && layout.main.is_none() {
            layout.main = Some(layout.channels.len());
        }
        layout.channels.push(info.channel_count);
    }
    if layout.main.is_none() && !layout.channels.is_empty() {
        layout.main = Some(0);
    }
    layout
}

fn note_port(handle: &mut PluginMainThreadHandle<'_>) -> Option<NotePort> {
    let ext = handle.get_extension::<PluginNotePorts>()?;
    let mut buffer = NotePortInfoBuffer::new();
    for index in 0..ext.count(handle, true).min(u32::from(u16::MAX)) {
        let Some(info) = ext.get(handle, index, true, &mut buffer) else {
            continue;
        };
        if info.supported_dialects.intersects(NoteDialects::CLAP) {
            return Some(NotePort {
                index: index as u16,
                midi: false,
            });
        }
        if info.supported_dialects.intersects(NoteDialects::MIDI) {
            return Some(NotePort {
                index: index as u16,
                midi: true,
            });
        }
    }
    None
}

/// The registered descriptors that are ready now, with what they are ready for.
fn ready_fds(fds: &[(std::os::fd::RawFd, FdFlags)]) -> Vec<(std::os::fd::RawFd, FdFlags)> {
    if fds.is_empty() {
        return Vec::new();
    }
    let mut polled: Vec<libc::pollfd> = fds
        .iter()
        .map(|(fd, flags)| libc::pollfd {
            fd: *fd,
            events: (if flags.contains(FdFlags::READ) {
                libc::POLLIN
            } else {
                0
            }) | (if flags.contains(FdFlags::WRITE) {
                libc::POLLOUT
            } else {
                0
            }),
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
        .map(|fd| {
            let mut flags = FdFlags::empty();
            if fd.revents & libc::POLLIN != 0 {
                flags |= FdFlags::READ;
            }
            if fd.revents & libc::POLLOUT != 0 {
                flags |= FdFlags::WRITE;
            }
            if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                flags |= FdFlags::ERROR;
            }
            (fd.fd, flags)
        })
        .collect()
}
