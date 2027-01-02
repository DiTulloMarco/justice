//! CLAP plugins: loading and running one ([`ClapInstance`]), on `clack-host`.

use crate::editor::Editor;
use crate::handlers::{JusticeHost, MainThread, Shared, Signals};
use crate::processor::{ClapProcessor, NotePort, PortLayout};
use crate::window::EditorEvent;
use crate::{Instance, InstanceTick, ParamView, PluginError, PluginInfo};
use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfoBuffer, PluginAudioPorts};
use clack_extensions::note_ports::{NoteDialects, NotePortInfoBuffer, PluginNotePorts};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
use clack_extensions::posix_fd::FdFlags;
use clack_extensions::state::PluginState;
use clack_host::prelude::*;
use justice_engine::{INTERNAL_BLOCK_FRAMES, PluginSlot};
use std::ffi::CString;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Loads a bundle's entry.
pub(crate) fn load_entry(path: &Path) -> Result<PluginEntry, PluginError> {
    // SAFETY: loading a plugin library runs its code; that is what hosting a plugin is. The
    // entry is kept for as long as any of its instances.
    #[allow(unsafe_code)]
    let entry = unsafe { PluginEntry::load(path) };
    entry.map_err(|error| PluginError::Load(format!("{}: {error}", path.display())))
}

/// A running CLAP plugin.
pub(crate) struct ClapInstance {
    instance: PluginInstance<JusticeHost>,
    signals: Arc<Signals>,
    slot: PluginSlot,
    params_in: rtrb::Producer<(u32, f64)>,
    params_out: rtrb::Consumer<(u32, f64)>,
    editor: Option<Editor>,
    /// Its latency, read when it starts and on every tick.
    latency: u32,
    has_sidechain: bool,
}

impl ClapInstance {
    /// Starts the plugin `info` from `entry` at `sample_rate`, with `state` if given.
    pub(crate) fn start(
        entry: &PluginEntry,
        info: &PluginInfo,
        sample_rate: f64,
        state: Option<&[u8]>,
    ) -> Result<Self, PluginError> {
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
            entry,
            &id,
            &host,
        )
        .map_err(|error| PluginError::Start(error.to_string()))?;

        if let Some(bytes) = state {
            let handle = instance.plugin_handle();
            let ext = handle
                .get_extension::<PluginState>()
                .ok_or(PluginError::State("restored"))?;
            ext.load(&handle, &mut &bytes[..])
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
        let has_sidechain = inputs.sidechain().is_some();
        let stopped = instance
            .activate(
                |_, _| (),
                PluginAudioConfiguration {
                    sample_rate,
                    min_frames_count: 1,
                    max_frames_count: INTERNAL_BLOCK_FRAMES as u32,
                },
            )
            .map_err(|error| PluginError::Start(error.to_string()))?;
        let latency = read_latency(&mut instance);
        let (params_in, params_in_rx) = rtrb::RingBuffer::new(1_024);
        let (params_out_tx, params_out) = rtrb::RingBuffer::new(4_096);
        let ranges = param_ranges(&mut instance);
        let processor = ClapProcessor::new(
            stopped,
            inputs,
            outputs,
            note_port,
            params_in_rx,
            params_out_tx,
            ranges,
        );
        Ok(Self {
            instance,
            signals,
            slot: PluginSlot::new(Box::new(processor)),
            params_in,
            params_out,
            editor: None,
            latency,
            has_sidechain,
        })
    }
}

/// The plugin's latency in frames (0 when it reports none).
/// Each parameter's id and range, by id: automation arrives normalized and CLAP wants the
/// plain value (read on the main thread, for the audio thread).
fn param_ranges(instance: &mut PluginInstance<JusticeHost>) -> Vec<(u32, f64, f64)> {
    let handle = instance.plugin_handle();
    let Some(ext) = handle.get_extension::<PluginParams>() else {
        return Vec::new();
    };
    let mut buffer = ParamInfoBuffer::new();
    let mut ranges = Vec::new();
    for index in 0..ext.count(&handle) {
        if let Some(info) = ext.get_info(&handle, index, &mut buffer) {
            ranges.push((info.id.get(), info.min_value, info.max_value));
        }
    }
    ranges.sort_by_key(|(id, _, _)| *id);
    ranges
}

fn read_latency(instance: &mut PluginInstance<JusticeHost>) -> u32 {
    let handle = instance.plugin_handle();
    handle
        .get_extension::<clack_extensions::latency::PluginLatency>()
        .map_or(0, |ext| ext.get(&handle))
}

impl Instance for ClapInstance {
    fn slot(&self) -> PluginSlot {
        self.slot.clone()
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn refresh_latency(&mut self) {
        self.latency = read_latency(&mut self.instance);
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        let handle = self.instance.plugin_handle();
        let ext = handle.get_extension::<PluginState>()?;
        let mut bytes = Vec::new();
        ext.save(&handle, &mut bytes).ok()?;
        Some(bytes)
    }

    fn params(&mut self) -> Vec<ParamView> {
        let handle = self.instance.plugin_handle();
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

    fn set_param(&mut self, id: u32, value: f64) {
        let _ = self.params_in.push((id, value));
    }

    fn has_sidechain(&self) -> bool {
        self.has_sidechain
    }

    fn has_editor(&mut self) -> bool {
        let Some(gui) = self.instance.access_handler(|h| h.gui_ext.get()) else {
            return false;
        };
        Editor::is_supported(&gui, &mut self.instance.plugin_handle())
    }

    fn is_editor_open(&self) -> bool {
        self.editor.is_some()
    }

    fn open_editor(&mut self, title: &str) -> Result<(), PluginError> {
        if let Some(editor) = &self.editor {
            editor.raise(&mut self.instance.plugin_handle());
            return Ok(());
        }
        let gui = self
            .instance
            .access_handler(|h| h.gui_ext.get())
            .ok_or_else(|| PluginError::Editor("the plugin has no editor".into()))?;
        let editor = Editor::open(gui, &mut self.instance.plugin_handle(), title)?;
        self.editor = Some(editor);
        Ok(())
    }

    fn close_editor(&mut self) {
        if let Some(editor) = self.editor.take() {
            editor.close(&mut self.instance.plugin_handle());
        }
    }

    fn hide_editor(&mut self) {
        if let Some(editor) = &self.editor {
            editor.hide(&mut self.instance.plugin_handle());
        }
    }

    fn tick(&mut self, now: Instant) -> InstanceTick {
        let mut tick = InstanceTick::default();
        self.latency = read_latency(&mut self.instance);
        let signals = Arc::clone(&self.signals);
        if Signals::take(&signals.callback) {
            self.instance.call_on_main_thread_callback();
        }
        let (timer_ext, fd_ext) = self
            .instance
            .access_handler(|h| (h.timer_ext.get(), h.fd_ext.get()));
        if let Some(timer_ext) = timer_ext {
            let due = self.instance.access_handler(|h| h.due_timers(now));
            for id in due {
                timer_ext.on_timer(&self.instance.plugin_handle(), id);
            }
        }
        if let Some(fd_ext) = fd_ext {
            let fds = self.instance.access_handler(|h| h.fds.borrow().clone());
            let watched: Vec<(i32, bool, bool)> = fds
                .iter()
                .map(|(fd, flags)| {
                    (
                        *fd,
                        flags.contains(FdFlags::READ),
                        flags.contains(FdFlags::WRITE),
                    )
                })
                .collect();
            for ready in crate::ready_fds(&watched) {
                let mut flags = FdFlags::empty();
                if ready.read {
                    flags |= FdFlags::READ;
                }
                if ready.write {
                    flags |= FdFlags::WRITE;
                }
                if ready.error {
                    flags |= FdFlags::ERROR;
                }
                fd_ext.on_fd(&self.instance.plugin_handle(), ready.fd, flags);
            }
        }

        if let Some(editor) = &mut self.editor {
            match editor.poll() {
                EditorEvent::Closed => {
                    self.close_editor();
                    tick.editor_closed = true;
                }
                EditorEvent::Resized(width, height) => {
                    editor.user_resized(&mut self.instance.plugin_handle(), width, height);
                }
                EditorEvent::None => {}
            }
        }
        let resize = signals.gui_resize.lock().ok().and_then(|mut r| r.take());
        if let (Some(size), Some(editor)) = (resize, &mut self.editor) {
            editor.plugin_resized(size);
        }
        if Signals::take(&signals.gui_closed) && self.editor.is_some() {
            self.close_editor();
            tick.editor_closed = true;
        }
        Signals::take(&signals.gui_show);

        while self.params_out.pop().is_ok() {
            tick.params_changed = true;
            tick.dirty = true;
        }
        if Signals::take(&signals.params_changed) {
            tick.params_changed = true;
        }
        if Signals::take(&signals.dirty) {
            tick.dirty = true;
        }
        tick.restart = Signals::take(&signals.restart);
        tick
    }

    fn retire(&mut self) {
        self.close_editor();
        self.slot.with(|processor| processor.retire());
        // The audio side is gone: the instance can stop. (Dropping it destroys it.)
        let _ = self.instance.try_deactivate();
    }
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
                wheels: info.supported_dialects.intersects(NoteDialects::MIDI),
            });
        }
        if info.supported_dialects.intersects(NoteDialects::MIDI) {
            return Some(NotePort {
                index: index as u16,
                midi: true,
                wheels: true,
            });
        }
    }
    None
}
