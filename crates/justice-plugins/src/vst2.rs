//! VST2 plugins, on the `vst` crate (a clean-room VST 2.4 implementation, MIT).
//!
//! VST2 is deprecated and Steinberg no longer licenses its SDK, but many Linux plugins still
//! ship it. A plugin is one `.so` with a `VSTPluginMain` entry. The `vst` crate's host
//! callbacks cannot tell instances apart, so each instance gets its own loader (the library
//! itself is loaded once; see [`Library`]).
#![allow(unsafe_code)]
// The `vst` crate marks itself deprecated (unmaintained); it is still the only clean-room
// VST2 host for Rust, and VST2 itself is frozen.
#![allow(deprecated)]

use crate::window::{EditorEvent, X11Window};
use crate::{Instance, InstanceTick, ParamView, PluginError, PluginInfo, PluginKind};
use justice_core::PluginFormat;
use justice_engine::{INTERNAL_BLOCK_FRAMES, PluginEvent, PluginProcessor, PluginSlot};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use vst::api::Supported;
use vst::buffer::SendEventBuffer;
use vst::event::MidiEvent;
use vst::host::{Host, HostBuffer, PluginInstance, PluginLoader};
use vst::plugin::{CanDo, Category, Plugin, PluginParameters};

/// Most audio channels on either side.
const MAX_CHANNELS: usize = 32;

/// What a plugin told its host since the last tick.
#[derive(Default)]
struct Vst2Host {
    params_changed: AtomicBool,
    dirty: AtomicBool,
}

impl Host for Vst2Host {
    fn automate(&self, _index: i32, _value: f32) {
        // The plugin's editor moved a parameter: it already holds the new value.
        self.params_changed.store(true, Ordering::Relaxed);
        self.dirty.store(true, Ordering::Relaxed);
    }

    fn get_plugin_id(&self) -> i32 {
        0
    }

    fn get_info(&self) -> (isize, String, String) {
        (2400, "Justice".to_owned(), "Justice".to_owned())
    }

    fn get_block_size(&self) -> isize {
        INTERNAL_BLOCK_FRAMES as isize
    }

    fn update_display(&self) {
        self.params_changed.store(true, Ordering::Relaxed);
    }
}

fn load(path: &Path, host: Arc<Mutex<Vst2Host>>) -> Result<PluginLoader<Vst2Host>, PluginError> {
    PluginLoader::load(path, host)
        .map_err(|error| PluginError::Load(format!("{}: {error}", crate::file_name(path))))
}

/// A VST2 library, kept loaded while Justice runs (some plugins do not survive unloading).
pub(crate) struct Library {
    _loader: PluginLoader<Vst2Host>,
}

impl Library {
    pub(crate) fn load(path: &Path) -> Result<Self, PluginError> {
        Ok(Self {
            _loader: load(path, Arc::new(Mutex::new(Vst2Host::default())))?,
        })
    }
}

/// The plugin id Justice keeps: `vst2:` and the plugin's unique id, or its file name when
/// it has none.
fn plugin_id(unique_id: i32, path: &Path) -> String {
    if unique_id == 0 {
        format!("vst2:{}", crate::file_name(path))
    } else {
        format!("vst2:{:08X}", unique_id as u32)
    }
}

/// The plugin in a VST2 library (loads it and starts it once, to ask).
pub(crate) fn scan(path: &Path) -> Result<Vec<PluginInfo>, PluginError> {
    let mut loader = match PluginLoader::load(path, Arc::new(Mutex::new(Vst2Host::default()))) {
        Ok(loader) => loader,
        // A library that is no plugin (plugins ship helpers next to them): not an error.
        Err(vst::host::PluginLoadError::NotAPlugin) => return Ok(Vec::new()),
        Err(error) => {
            return Err(PluginError::Load(format!(
                "{}: {error}",
                crate::file_name(path)
            )));
        }
    };
    let instance = loader
        .instance()
        .map_err(|error| PluginError::Load(format!("{}: {error}", crate::file_name(path))))?;
    let info = instance.get_info();
    let kind = match info.category {
        Category::Synth | Category::Generator => PluginKind::Instrument,
        // Shells hold other plugins, which need their own loading: not yet.
        Category::Shell | Category::OfflineProcess => return Ok(Vec::new()),
        _ if info.inputs == 0 && info.outputs > 0 => PluginKind::Instrument,
        _ => PluginKind::Effect,
    };
    let category = format!("{:?}", info.category);
    Ok(vec![PluginInfo {
        id: plugin_id(info.unique_id, path),
        name: if info.name.trim().is_empty() {
            crate::file_name(path).trim_end_matches(".so").to_owned()
        } else {
            info.name.trim().to_owned()
        },
        vendor: info.vendor.trim().to_owned(),
        version: info.version.to_string(),
        path: path.to_path_buf(),
        format: PluginFormat::Vst2,
        kind,
        features: vec![category],
    }])
}

const PARAMS_MAGIC: &[u8; 4] = b"JV2P";

/// A running VST2 plugin.
pub(crate) struct Vst2Instance {
    _loader: PluginLoader<Vst2Host>,
    host: Arc<Mutex<Vst2Host>>,
    params: Arc<dyn PluginParameters>,
    parameters: i32,
    chunks: bool,
    editor: Option<Box<dyn vst::editor::Editor>>,
    window: Option<X11Window>,
    slot: PluginSlot,
}

impl Vst2Instance {
    /// Starts the plugin `info` at `sample_rate`, with `state` if given. `_library` keeps the
    /// library loaded.
    pub(crate) fn start(
        _library: &Arc<Library>,
        info: &PluginInfo,
        sample_rate: f64,
        state: Option<&[u8]>,
    ) -> Result<Self, PluginError> {
        let host = Arc::new(Mutex::new(Vst2Host::default()));
        let mut loader = load(&info.path, Arc::clone(&host))?;
        let mut instance = loader
            .instance()
            .map_err(|error| PluginError::Start(format!("{}: {error}", info.name)))?;
        let plugin = instance.get_info();
        if plugin.inputs as usize > MAX_CHANNELS || plugin.outputs as usize > MAX_CHANNELS {
            return Err(PluginError::Start(format!(
                "{}: more than {MAX_CHANNELS} channels",
                info.name
            )));
        }
        instance.init();
        instance.set_sample_rate(sample_rate as f32);
        instance.set_block_size(INTERNAL_BLOCK_FRAMES as i64);
        let params = instance.get_parameter_object();
        let editor = instance.get_editor();
        let mut this = Self {
            _loader: loader,
            host,
            params,
            parameters: plugin.parameters.max(0),
            chunks: plugin.preset_chunks,
            editor,
            window: None,
            slot: PluginSlot::silent(),
        };
        if let Some(state) = state {
            this.restore(state);
        }
        let wants_notes = matches!(
            instance.can_do(CanDo::ReceiveMidiEvent),
            Supported::Yes | Supported::Custom(_)
        ) || info.kind == PluginKind::Instrument;
        instance.resume();
        instance.start_process();
        this.slot = PluginSlot::new(Box::new(Vst2Processor::new(
            instance,
            plugin.inputs as usize,
            plugin.outputs as usize,
            wants_notes,
        )));
        Ok(this)
    }

    fn restore(&self, state: &[u8]) {
        if let Some(values) = state.strip_prefix(PARAMS_MAGIC) {
            for (index, value) in values.chunks_exact(4).enumerate() {
                if let Ok(bytes) = value.try_into() {
                    self.params
                        .set_parameter(index as i32, f32::from_le_bytes(bytes));
                }
            }
        } else if self.chunks {
            self.params.load_bank_data(state);
        }
    }
}

impl Instance for Vst2Instance {
    fn slot(&self) -> PluginSlot {
        self.slot.clone()
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        if self.chunks {
            let data = self.params.get_bank_data();
            if !data.is_empty() {
                return Some(data);
            }
        }
        // No chunks: every parameter's value.
        let mut bytes = PARAMS_MAGIC.to_vec();
        for index in 0..self.parameters {
            bytes.extend_from_slice(&self.params.get_parameter(index).to_le_bytes());
        }
        Some(bytes)
    }

    fn params(&mut self) -> Vec<ParamView> {
        (0..self.parameters)
            .map(|index| {
                let value = f64::from(self.params.get_parameter(index));
                let text = self.params.get_parameter_text(index);
                let label = self.params.get_parameter_label(index);
                let text = match (text.trim(), label.trim()) {
                    ("", _) => format!("{value:.2}"),
                    (text, "") => text.to_owned(),
                    (text, label) => format!("{text} {label}"),
                };
                ParamView {
                    id: index as u32,
                    name: self.params.get_parameter_name(index).trim().to_owned(),
                    module: String::new(),
                    min: 0.0,
                    max: 1.0,
                    default: value,
                    value,
                    text,
                    stepped: false,
                }
            })
            .collect()
    }

    fn set_param(&mut self, id: u32, value: f64) {
        // VST2 takes parameters from any thread.
        self.params.set_parameter(id as i32, value as f32);
    }

    fn has_editor(&mut self) -> bool {
        self.editor.is_some()
    }

    fn is_editor_open(&self) -> bool {
        self.window.is_some()
    }

    fn open_editor(&mut self, title: &str) -> Result<(), PluginError> {
        if let Some(window) = &self.window {
            window.raise();
            return Ok(());
        }
        let editor = self
            .editor
            .as_mut()
            .ok_or_else(|| PluginError::Editor("the plugin has no editor".into()))?;
        let (width, height) = editor.size();
        let (width, height) = if width > 0 && height > 0 {
            (width as u32, height as u32)
        } else {
            (800, 600)
        };
        let mut window = X11Window::open(title, width, height, false)?;
        if !editor.open(window.id() as usize as *mut std::ffi::c_void) {
            return Err(PluginError::Editor("its editor would not open".into()));
        }
        // Some plugins know their size only once open.
        let (now_width, now_height) = editor.size();
        if now_width > 0
            && now_height > 0
            && (now_width as u32, now_height as u32) != (width, height)
        {
            window.set_size(now_width as u32, now_height as u32);
        }
        self.window = Some(window);
        Ok(())
    }

    fn close_editor(&mut self) {
        if let Some(window) = self.window.take() {
            if let Some(editor) = &mut self.editor {
                editor.close();
            }
            drop(window);
        }
    }

    fn tick(&mut self, _now: Instant) -> InstanceTick {
        let mut tick = InstanceTick::default();
        if self.window.is_some() {
            if let Some(editor) = &mut self.editor {
                editor.idle();
            }
            let event = self
                .window
                .as_mut()
                .map_or(EditorEvent::None, X11Window::poll);
            if event == EditorEvent::Closed {
                self.close_editor();
                tick.editor_closed = true;
            }
        }
        if let Ok(host) = self.host.lock() {
            tick.params_changed = host.params_changed.swap(false, Ordering::Relaxed);
            tick.dirty = host.dirty.swap(false, Ordering::Relaxed);
        }
        tick
    }

    fn retire(&mut self) {
        self.close_editor();
        // The plugin closes here, on the UI thread, not wherever the slot is dropped last.
        self.slot.with(|processor| processor.retire());
    }
}

/// The audio side of a running VST2 plugin.
struct Vst2Processor {
    instance: Option<PluginInstance>,
    buffer: HostBuffer<f32>,
    inputs: Vec<f32>,
    outputs: Vec<f32>,
    input_count: usize,
    output_count: usize,
    events: SendEventBuffer,
    pending: Vec<MidiEvent>,
    wants_notes: bool,
    held: [bool; 128],
}

// SAFETY: the host buffer's raw pointers are set from the processor's own buffers inside
// `process` and not used outside it; the plugin is run only by the thread holding the slot's
// lock.
unsafe impl Send for Vst2Processor {}

impl Vst2Processor {
    fn new(instance: PluginInstance, inputs: usize, outputs: usize, wants_notes: bool) -> Self {
        Self {
            instance: Some(instance),
            buffer: HostBuffer::new(inputs, outputs),
            inputs: vec![0.0; inputs * INTERNAL_BLOCK_FRAMES],
            outputs: vec![0.0; outputs * INTERNAL_BLOCK_FRAMES],
            input_count: inputs,
            output_count: outputs,
            events: SendEventBuffer::new(1_024),
            pending: Vec::with_capacity(1_024),
            wants_notes,
            held: [false; 128],
        }
    }

    fn midi(&mut self, frame: u32, data: [u8; 3]) {
        if self.pending.len() < self.pending.capacity() {
            self.pending.push(MidiEvent {
                data,
                delta_frames: frame as i32,
                live: true,
                note_length: None,
                note_offset: None,
                detune: 0,
                note_off_velocity: 0,
            });
        }
    }
}

impl PluginProcessor for Vst2Processor {
    fn process(&mut self, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        let [left, right] = io;
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        if self.instance.is_none() || frames == 0 {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        self.pending.clear();
        if self.wants_notes {
            for event in events {
                match *event {
                    PluginEvent::NoteOn {
                        frame,
                        pitch,
                        velocity,
                    } => {
                        self.held[usize::from(pitch & 0x7f)] = true;
                        self.midi(frame, [0x90, pitch & 0x7f, velocity & 0x7f]);
                    }
                    PluginEvent::NoteOff { frame, pitch } => {
                        self.held[usize::from(pitch & 0x7f)] = false;
                        self.midi(frame, [0x80, pitch & 0x7f, 0]);
                    }
                    PluginEvent::AllNotesOff => {
                        for pitch in 0..128_u8 {
                            if std::mem::take(&mut self.held[usize::from(pitch)]) {
                                self.midi(0, [0x80, pitch, 0]);
                            }
                        }
                    }
                }
            }
        }
        let Some(instance) = self.instance.as_mut() else {
            return;
        };
        if !self.pending.is_empty() {
            self.events.store_events(self.pending.iter().copied());
            instance.process_events(self.events.events());
        }

        self.inputs.fill(0.0);
        self.outputs.fill(0.0);
        match self.input_count {
            0 => {}
            1 => {
                for (out, (l, r)) in self.inputs.iter_mut().zip(left.iter().zip(right.iter())) {
                    *out = 0.5 * (l + r);
                }
            }
            _ => {
                self.inputs[..frames].copy_from_slice(&left[..frames]);
                self.inputs[INTERNAL_BLOCK_FRAMES..INTERNAL_BLOCK_FRAMES + frames]
                    .copy_from_slice(&right[..frames]);
            }
        }
        {
            let mut ins: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
            for (slot, channel) in ins
                .iter_mut()
                .zip(self.inputs.chunks_exact(INTERNAL_BLOCK_FRAMES))
            {
                *slot = &channel[..frames];
            }
            let mut outs: [&mut [f32]; MAX_CHANNELS] = Default::default();
            for (slot, channel) in outs
                .iter_mut()
                .zip(self.outputs.chunks_exact_mut(INTERNAL_BLOCK_FRAMES))
            {
                *slot = &mut channel[..frames];
            }
            let mut audio = self
                .buffer
                .bind(&ins[..self.input_count], &mut outs[..self.output_count]);
            instance.process(&mut audio);
        }
        match self.output_count {
            0 => {
                left.fill(0.0);
                right.fill(0.0);
            }
            1 => {
                left[..frames].copy_from_slice(&self.outputs[..frames]);
                right[..frames].copy_from_slice(&self.outputs[..frames]);
            }
            _ => {
                left[..frames].copy_from_slice(&self.outputs[..frames]);
                right[..frames].copy_from_slice(
                    &self.outputs[INTERNAL_BLOCK_FRAMES..INTERNAL_BLOCK_FRAMES + frames],
                );
            }
        }
    }

    fn retire(&mut self) {
        // Called on the UI thread with the slot locked: the plugin stops and closes here.
        if let Some(mut instance) = self.instance.take() {
            instance.stop_process();
            instance.suspend();
            drop(instance);
        }
    }
}
