//! VST3 plugins, on the `vst3` crate's bindings to Steinberg's SDK (MIT since 3.8).
//!
//! A `.vst3` bundle holds a library (`Contents/x86_64-linux/<name>.so`) whose factory makes
//! the plugin's classes. A plugin is a component (the audio side) and an edit controller
//! (parameters and editor), sometimes one object, sometimes two that Justice connects.
//! The audio side runs on the audio thread, everything else on the UI thread.
//!
//! The VST3 API is raw COM, so this module is `unsafe` throughout; every call follows the
//! SDK's rules for which thread may call what, and when.
#![allow(unsafe_code)]

mod host;

use crate::window::{EditorEvent, X11Window};
use crate::{Instance, InstanceTick, ParamView, PluginError, PluginInfo, PluginKind};
use host::{
    ComponentHandler, Edits, EventList, HostApplication, MemoryStream, ParamChanges, PlugFrame,
    read_string128,
};
use justice_core::PluginFormat;
use justice_core::controls::Control;
use justice_engine::{INTERNAL_BLOCK_FRAMES, PluginEvent, PluginProcessor, PluginSlot, Transport};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use vst3::Steinberg::Vst::BusDirections_::{kInput, kOutput};
use vst3::Steinberg::Vst::Event_::EventTypes_::{kNoteOffEvent, kNoteOnEvent};
use vst3::Steinberg::Vst::MediaTypes_::{kAudio, kEvent};
use vst3::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{kCanAutomate, kIsHidden, kIsReadOnly};
use vst3::Steinberg::Vst::ProcessModes_::kRealtime;
use vst3::Steinberg::Vst::RestartFlags_::{
    kIoChanged, kLatencyChanged, kParamTitlesChanged, kParamValuesChanged, kReloadComponent,
};
use vst3::Steinberg::Vst::SymbolicSampleSizes_::kSample32;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, Event, Event__type0, IAudioProcessor,
    IAudioProcessorTrait, IComponent, IComponentHandler, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IEventList, IMidiMapping,
    IMidiMappingTrait, IParameterChanges, NoteOffEvent, NoteOnEvent, ParameterInfo, ProcessData,
    ProcessSetup, SpeakerArr, SpeakerArrangement, String128,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IPlugFrame, IPlugView, IPlugViewTrait, IPluginBaseTrait, IPluginFactory,
    IPluginFactory2, IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2,
    PFactoryInfo, TUID, ViewRect, kPlatformTypeX11EmbedWindowID, kResultOk, kResultTrue,
};
use vst3::{ComPtr, ComWrapper, Interface};

/// A loaded `.vst3` library and its factory. Kept while Justice runs.
pub(crate) struct Module {
    factory: ComPtr<IPluginFactory>,
    library: Option<libloading::os::unix::Library>,
}

type EntryFn = unsafe extern "C" fn(*mut c_void) -> bool;
type ExitFn = unsafe extern "C" fn() -> bool;
type FactoryFn = unsafe extern "C" fn() -> *mut IPluginFactory;

/// The library inside a bundle: `Contents/x86_64-linux/<name>.so`, or the file itself for
/// an old single-file plugin.
fn binary(bundle: &Path) -> PathBuf {
    if bundle.is_file() {
        return bundle.to_path_buf();
    }
    let arch = format!("{}-linux", std::env::consts::ARCH);
    let folder = bundle.join("Contents").join(arch);
    let stem = bundle
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let named = folder.join(format!("{stem}.so"));
    if named.is_file() {
        return named;
    }
    // A bundle renamed after it was built: its one library.
    std::fs::read_dir(&folder)
        .ok()
        .and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|ext| ext == "so"))
        })
        .unwrap_or(named)
}

impl Module {
    /// Loads the bundle at `bundle` (runs its code: see `scan`).
    pub(crate) fn load(bundle: &Path) -> Result<Self, PluginError> {
        let path = binary(bundle);
        let error = |what: &str| PluginError::Load(format!("{}: {what}", crate::file_name(bundle)));
        // SAFETY: loading a plugin library runs its code; that is what hosting it is.
        let library = unsafe {
            libloading::os::unix::Library::open(
                Some(&path),
                libloading::os::unix::RTLD_NOW | libloading::os::unix::RTLD_LOCAL,
            )
        }
        .map_err(|e| error(&e.to_string()))?;
        // SAFETY: the SDK's Linux entry points, with their documented signatures.
        unsafe {
            if let Ok(entry) = library.get::<EntryFn>(b"ModuleEntry\0") {
                // The library's own handle, as the SDK passes it.
                let handle = library.into_raw();
                let library = libloading::os::unix::Library::from_raw(handle);
                if !entry(handle) {
                    return Err(error("its ModuleEntry failed"));
                }
                return Self::with_factory(library, &error);
            }
            Self::with_factory(library, &error)
        }
    }

    /// # Safety
    /// `library` is a VST3 library whose `ModuleEntry`, if any, has run.
    unsafe fn with_factory(
        library: libloading::os::unix::Library,
        error: &dyn Fn(&str) -> PluginError,
    ) -> Result<Self, PluginError> {
        // SAFETY: the documented signature of the factory function.
        let factory = unsafe {
            let get = library
                .get::<FactoryFn>(b"GetPluginFactory\0")
                .map_err(|_| error("no GetPluginFactory: not a VST3 plugin"))?;
            ComPtr::from_raw(get())
        }
        .ok_or_else(|| error("no factory"))?;
        Ok(Self {
            factory,
            library: Some(library),
        })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // The factory before the library; `ModuleExit` last, as the SDK says.
        let library = self.library.take();
        // SAFETY: nothing of the library is used after this.
        unsafe {
            if let Some(library) = &library
                && let Ok(exit) = library.get::<ExitFn>(b"ModuleExit\0")
            {
                // The factory is released by its ComPtr when `self` drops, after this; the
                // SDK releases its own reference in ModuleExit.
                exit();
            }
        }
        // Leak the library rather than unload it: many plugins do not survive being
        // unloaded (threads, atexit handlers). The process ends soon after anyway.
        std::mem::forget(library);
    }
}

fn c_text(bytes: &[std::ffi::c_char]) -> String {
    let bytes: Vec<u8> = bytes.iter().map(|b| *b as u8).collect();
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

/// A class id as the plugin id Justice keeps: `vst3:` and 32 hex digits.
fn plugin_id(cid: &TUID) -> String {
    let mut id = String::from("vst3:");
    for byte in cid {
        id.push_str(&format!("{:02X}", *byte as u8));
    }
    id
}

fn class_id(id: &str) -> Option<TUID> {
    let hex = id.strip_prefix("vst3:")?;
    if hex.len() != 32 {
        return None;
    }
    let mut cid: TUID = [0; 16];
    for (index, byte) in cid.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()? as std::ffi::c_char;
    }
    Some(cid)
}

const AUDIO_MODULE: &str = "Audio Module Class";

/// The plugins in a `.vst3` bundle (loads it).
pub(crate) fn scan(bundle: &Path) -> Result<Vec<PluginInfo>, PluginError> {
    let module = Module::load(bundle)?;
    let factory = &module.factory;
    let mut vendor = String::new();
    // SAFETY: the factory's own methods, with out structs it fills.
    unsafe {
        let mut info: PFactoryInfo = std::mem::zeroed();
        if factory.getFactoryInfo(&mut info) == kResultOk {
            vendor = c_text(&info.vendor);
        }
    }
    let factory2 = factory.cast::<IPluginFactory2>();
    let mut found = Vec::new();
    // SAFETY: as above.
    let count = unsafe { factory.countClasses() };
    for index in 0..count {
        let (cid, category, name, sub, class_vendor, version) = match &factory2 {
            Some(factory2) => {
                // SAFETY: as above.
                let mut info: PClassInfo2 = unsafe { std::mem::zeroed() };
                if unsafe { factory2.getClassInfo2(index, &mut info) } != kResultOk {
                    continue;
                }
                (
                    info.cid,
                    c_text(&info.category),
                    c_text(&info.name),
                    c_text(&info.subCategories),
                    c_text(&info.vendor),
                    c_text(&info.version),
                )
            }
            None => {
                // SAFETY: as above.
                let mut info: PClassInfo = unsafe { std::mem::zeroed() };
                if unsafe { factory.getClassInfo(index, &mut info) } != kResultOk {
                    continue;
                }
                (
                    info.cid,
                    c_text(&info.category),
                    c_text(&info.name),
                    String::new(),
                    String::new(),
                    String::new(),
                )
            }
        };
        if category != AUDIO_MODULE {
            continue;
        }
        let features: Vec<String> = sub
            .split('|')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        let has = |tag: &str| features.iter().any(|feature| feature == tag);
        let kind = if has("Instrument") {
            PluginKind::Instrument
        } else if has("Fx") || features.is_empty() {
            PluginKind::Effect
        } else {
            continue;
        };
        found.push(PluginInfo {
            id: plugin_id(&cid),
            name,
            vendor: if class_vendor.is_empty() {
                vendor.clone()
            } else {
                class_vendor
            },
            version,
            path: bundle.to_path_buf(),
            format: PluginFormat::Vst3,
            kind,
            features,
        });
    }
    Ok(found)
}

/// Creates an instance of `cid` with interface `I`.
fn create<I: Interface>(factory: &ComPtr<IPluginFactory>, cid: &TUID) -> Option<ComPtr<I>> {
    let mut object: *mut c_void = std::ptr::null_mut();
    let iid = I::IID;
    // SAFETY: the factory's createInstance, asking for `I`; the object comes with one
    // reference, which the ComPtr takes.
    unsafe {
        if factory.createInstance(cid.as_ptr(), iid.as_ptr().cast(), &mut object) != kResultOk {
            return None;
        }
        ComPtr::from_raw(object.cast::<I>())
    }
}

const STATE_MAGIC: &[u8; 4] = b"JV3S";

/// Joins a component's and a controller's states into one: magic, the component's length,
/// the component's bytes, the controller's bytes.
fn join_state(component: &[u8], controller: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + component.len() + controller.len());
    bytes.extend_from_slice(STATE_MAGIC);
    bytes.extend_from_slice(&(component.len() as u32).to_le_bytes());
    bytes.extend_from_slice(component);
    bytes.extend_from_slice(controller);
    bytes
}

fn split_state(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = bytes.strip_prefix(STATE_MAGIC)?;
    let length = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let rest = &rest[4..];
    (rest.len() >= length).then(|| rest.split_at(length))
}

fn stream_ptr(stream: &ComWrapper<MemoryStream>) -> *mut IBStream {
    stream
        .as_com_ref::<IBStream>()
        .map_or(std::ptr::null_mut(), |stream| stream.as_ptr())
}

/// The number of channels in an arrangement.
fn channels(arrangement: SpeakerArrangement) -> usize {
    arrangement.count_ones() as usize
}

/// A running VST3 plugin.
pub(crate) struct Vst3Instance {
    _module: Arc<Module>,
    _host: ComWrapper<HostApplication>,
    component: ComPtr<IComponent>,
    controller: Option<ComPtr<IEditController>>,
    /// Whether the controller is its own object (initialized and connected by Justice).
    separate: bool,
    _handler: ComWrapper<ComponentHandler>,
    edits: Arc<Edits>,
    slot: PluginSlot,
    params_in: rtrb::Producer<(u32, f64)>,
    params_out: rtrb::Consumer<(u32, f64)>,
    editor: Option<Vst3Editor>,
    /// While the editor is open: when the component's state was last looked at, and a
    /// hash of it, to hand it to the controller when it changed (see [`STATE_LOOK`]).
    state_looked: Option<(Instant, u64)>,
    /// When the editor or Justice last set a parameter: no round-trip while one may still be on its way
    /// to the component.
    edited_at: Option<Instant>,
    /// The last look was while the window was in use: one more follows after it is not.
    looked_in_use: bool,
    /// Its latency, read when it starts (a new one restarts it).
    latency: u32,
    /// It has a second input bus; Justice turns it on only while a track plays into it.
    has_sidechain: bool,
    /// With the param log on: the last value Justice set (id, normalized, when, the state's
    /// hash then, looks done), to log whether the component's state took it.
    probe: Option<(u32, f64, Instant, u64, usize)>,
}

/// With the param log on, the component's state is looked at this long after Justice set a
/// value.
const PROBES: [std::time::Duration; 3] = [
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(600),
    std::time::Duration::from_millis(1_500),
];

impl Vst3Instance {
    /// Starts the plugin `info` from `module` at `sample_rate`, with `state` if given.
    pub(crate) fn start(
        module: &Arc<Module>,
        info: &PluginInfo,
        sample_rate: f64,
        state: Option<&[u8]>,
    ) -> Result<Self, PluginError> {
        let fail = |what: &str| PluginError::Start(format!("{}: {what}", info.name));
        let cid = class_id(&info.id).ok_or_else(|| fail("bad id"))?;
        let host = ComWrapper::new(HostApplication);
        let context = host
            .as_com_ref::<FUnknown>()
            .map_or(std::ptr::null_mut(), |host| host.as_ptr());
        let component: ComPtr<IComponent> =
            create(&module.factory, &cid).ok_or_else(|| fail("the plugin did not start"))?;
        // SAFETY: the SDK's start sequence, on the UI thread: initialize, then everything
        // else; `context` lives as long as the instance (it is kept in `_host`).
        unsafe {
            if component.initialize(context) != kResultOk {
                return Err(fail("the plugin did not initialize"));
            }
        }
        let (controller, separate) = match component.cast::<IEditController>() {
            Some(controller) => (Some(controller), false),
            None => {
                // SAFETY: as above.
                let controller = unsafe {
                    let mut controller_id: TUID = [0; 16];
                    if component.getControllerClassId(&mut controller_id) == kResultOk {
                        create::<IEditController>(&module.factory, &controller_id)
                    } else {
                        None
                    }
                };
                // SAFETY: as above.
                let controller = controller
                    .filter(|controller| unsafe { controller.initialize(context) } == kResultOk);
                let separate = controller.is_some();
                (controller, separate)
            }
        };
        if separate && let Some(controller) = &controller {
            connect(&component, controller, true);
        }
        let edits = Arc::new(Edits::default());
        let handler = ComWrapper::new(ComponentHandler {
            edits: Arc::clone(&edits),
        });
        if let Some(controller) = &controller
            && let Some(handler) = handler.as_com_ref::<IComponentHandler>()
        {
            // SAFETY: as above; `handler` lives as long as the instance.
            unsafe { controller.setComponentHandler(handler.as_ptr()) };
        }

        let mut instance = Self {
            _module: Arc::clone(module),
            _host: host,
            component,
            controller,
            separate,
            _handler: handler,
            edits,
            slot: PluginSlot::silent(),
            params_in: rtrb::RingBuffer::new(1).0,
            params_out: rtrb::RingBuffer::new(1).1,
            editor: None,
            state_looked: None,
            edited_at: None,
            looked_in_use: true,
            probe: None,
            latency: 0,
            has_sidechain: false,
        };
        let processor = instance
            .component
            .cast::<IAudioProcessor>()
            .ok_or_else(|| fail("no audio processor"))?;
        let (inputs, outputs) = instance.set_up_buses(&processor, info.kind);
        instance.has_sidechain = inputs.get(1).is_some_and(|channels| *channels > 0);
        // SAFETY: as above.
        unsafe {
            let mut setup = ProcessSetup {
                processMode: kRealtime as i32,
                symbolicSampleSize: kSample32 as i32,
                maxSamplesPerBlock: INTERNAL_BLOCK_FRAMES as i32,
                sampleRate: sample_rate,
            };
            if processor.setupProcessing(&mut setup) != kResultOk {
                return Err(fail("it does not run at this sample rate"));
            }
        }
        // Only now: LSP's plug-ins divide by the sample rate while they take their state.
        match state {
            Some(state) => instance.restore(state)?,
            // The controller starts from the component's state.
            None => {
                if let Some(bytes) = instance.component_state() {
                    instance.controller_takes(&bytes);
                }
            }
        }
        // SAFETY: as above.
        unsafe {
            if instance.component.setActive(1) != kResultOk {
                return Err(fail("it would not start processing"));
            }
            processor.setProcessing(1);
            instance.latency = processor.getLatencySamples();
        }
        let (params_in, params_in_rx) = rtrb::RingBuffer::new(1_024);
        let (params_out_tx, params_out) = rtrb::RingBuffer::new(4_096);
        instance.params_in = params_in;
        instance.params_out = params_out;
        instance.slot = PluginSlot::new(Box::new(Vst3Processor::new(
            processor,
            &inputs,
            &outputs,
            params_in_rx,
            params_out_tx,
            instance.controller.as_ref().map(wheels).unwrap_or_default(),
        )));
        Ok(instance)
    }

    /// Asks for stereo main buses, activates the main buses and the note input, and returns
    /// every audio bus's channel count (inputs, outputs).
    fn set_up_buses(
        &self,
        processor: &ComPtr<IAudioProcessor>,
        kind: PluginKind,
    ) -> (Vec<usize>, Vec<usize>) {
        let component = &self.component;
        // SAFETY: the SDK's bus calls, on the UI thread, before activation.
        unsafe {
            let count_in = component.getBusCount(kAudio as i32, kInput as i32).max(0);
            let count_out = component.getBusCount(kAudio as i32, kOutput as i32).max(0);
            let current = |direction: i32, count: i32| -> Vec<SpeakerArrangement> {
                (0..count)
                    .map(|index| {
                        let mut arrangement: SpeakerArrangement = 0;
                        processor.getBusArrangement(direction, index, &mut arrangement);
                        arrangement
                    })
                    .collect()
            };
            let mut ins = current(kInput as i32, count_in);
            let mut outs = current(kOutput as i32, count_out);
            if let Some(main) = ins.first_mut() {
                *main = SpeakerArr::kStereo;
            }
            if let Some(main) = outs.first_mut() {
                *main = SpeakerArr::kStereo;
            }
            // A plugin that refuses stereo keeps its own arrangement.
            processor.setBusArrangements(ins.as_mut_ptr(), count_in, outs.as_mut_ptr(), count_out);
            let ins = current(kInput as i32, count_in);
            let outs = current(kOutput as i32, count_out);
            for index in 0..count_in {
                component.activateBus(kAudio as i32, kInput as i32, index, u8::from(index == 0));
            }
            for index in 0..count_out {
                component.activateBus(kAudio as i32, kOutput as i32, index, u8::from(index == 0));
            }
            if kind == PluginKind::Instrument
                || component.getBusCount(kEvent as i32, kInput as i32) > 0
            {
                component.activateBus(kEvent as i32, kInput as i32, 0, 1);
            }
            (
                ins.into_iter().map(channels).collect(),
                outs.into_iter().map(channels).collect(),
            )
        }
    }

    fn component_state(&self) -> Option<Vec<u8>> {
        let stream = MemoryStream::new(Vec::new());
        // SAFETY: the SDK's state call, on the UI thread.
        (unsafe { self.component.getState(stream_ptr(&stream)) } == kResultOk)
            .then(|| stream.bytes())
    }

    /// Gives the controller the component's state (it shows what the component holds).
    fn controller_takes(&self, component: &[u8]) {
        if let Some(controller) = &self.controller {
            let stream = MemoryStream::new(component.to_vec());
            // SAFETY: as above.
            unsafe { controller.setComponentState(stream_ptr(&stream)) };
        }
    }

    fn restore(&self, state: &[u8]) -> Result<(), PluginError> {
        let (component, controller) = split_state(state).ok_or(PluginError::State("read"))?;
        let stream = MemoryStream::new(component.to_vec());
        // SAFETY: as above.
        if unsafe { self.component.setState(stream_ptr(&stream)) } != kResultOk {
            return Err(PluginError::State("restored"));
        }
        self.controller_takes(component);
        if !controller.is_empty()
            && let Some(edit) = &self.controller
        {
            let stream = MemoryStream::new(controller.to_vec());
            // SAFETY: as above.
            unsafe { edit.setState(stream_ptr(&stream)) };
        }
        Ok(())
    }
}

/// Connects (or disconnects) a component and its separate controller, so they can talk.
fn connect(component: &ComPtr<IComponent>, controller: &ComPtr<IEditController>, on: bool) {
    let (Some(a), Some(b)) = (
        component.cast::<IConnectionPoint>(),
        controller.cast::<IConnectionPoint>(),
    ) else {
        return;
    };
    // SAFETY: both points are live; the SDK connects each to the other.
    unsafe {
        if on {
            a.connect(b.as_ptr());
            b.connect(a.as_ptr());
        } else {
            a.disconnect(b.as_ptr());
            b.disconnect(a.as_ptr());
        }
    }
}

/// How often an open editor's plug-in has its state looked at. Some plug-ins (Vital) load
/// a preset in their window without telling the host anything: their controller keeps
/// the old values. When the component's state changed, the controller is given it, which
/// makes it read the new values (and say so with `restartComponent`).
const STATE_LOOK: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether a look at the state, with `hash`, hands it to the controller: only when it
/// differs from the last look. The first look only notes it.
fn round_trip(last: Option<u64>, hash: u64) -> bool {
    last.is_some_and(|was| was != hash)
}

/// A hash of a state, to tell whether it changed.
fn state_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

impl Vst3Instance {
    /// The probed parameter: (id, value Justice set, the controller's value now).
    fn watched_value(&self) -> Option<(u32, f64, f64)> {
        let (id, set, ..) = self.probe?;
        let controller = self.controller.as_ref()?;
        // SAFETY: on the UI thread.
        Some((id, set, unsafe { controller.getParamNormalized(id) }))
    }

    /// With the param log on: whether the component's state changed since Justice's last
    /// value, [`PROBES`] after it.
    fn probe_state(&mut self, now: Instant) {
        let Some((id, set, at, hash, done)) = self.probe else {
            return;
        };
        let Some(&due) = PROBES.get(done) else {
            self.probe = None;
            return;
        };
        if now.duration_since(at) < due {
            return;
        }
        self.probe = Some((id, set, at, hash, done + 1));
        let changed = self
            .component_state()
            .is_some_and(|state| state_hash(&state) != hash);
        eprintln!(
            "param-log vst3: {:?} after setting param {id} to {set:.4}: component state {}, controller {:.4}, {} still queued for the audio side",
            due,
            if changed { "changed" } else { "UNCHANGED" },
            self.watched_value().map_or(f64::NAN, |(_, _, now)| now),
            self.params_in.buffer().capacity() - self.params_in.slots(),
        );
    }

    /// While the editor is open, hands the component's state to the controller when it
    /// changed. Returns whether it did.
    fn sync_controller(&mut self, now: Instant) -> bool {
        let Some(editor) = &self.editor else {
            self.state_looked = None;
            return false;
        };
        if self.controller.is_none() {
            return false;
        }
        // Only while the user works in the window, and once more after it lost the focus:
        // a look costs a few ms of the helper's main thread (Vital: 6 ms, at most 22).
        let in_use = editor.window.in_use();
        if !in_use && !self.looked_in_use {
            return false;
        }
        if self
            .state_looked
            .is_some_and(|(at, _)| now.duration_since(at) < STATE_LOOK)
        {
            return false;
        }
        // A knob being turned in the editor: its newest value may not have reached the
        // component yet, so its state could be older than the controller. Look again
        // later, keeping the old hash so a change made meanwhile is still found.
        if self
            .edited_at
            .is_some_and(|at| now.duration_since(at) < STATE_LOOK)
        {
            if let Some((at, _)) = &mut self.state_looked {
                *at = now;
            }
            return false;
        }
        let started = Instant::now();
        let Some(state) = self.component_state() else {
            return false;
        };
        let hash = state_hash(&state);
        let decision = round_trip(self.state_looked.map(|(_, was)| was), hash);
        self.state_looked = Some((now, hash));
        self.looked_in_use = in_use;
        let changed = decision;
        if changed {
            let watched = self.watched_value();
            // The component's own state, read just now: never older than what it plays.
            // The controller only takes it in (setComponentState changes nothing in the
            // component, so the next look finds the same hash: no second round).
            self.controller_takes(&state);
            if let Some((id, set, before)) = watched {
                eprintln!(
                    "param-log vst3: round-trip; param {id} set to {set:.4}: controller held {before:.4}, now {:.4}",
                    self.watched_value().map_or(f64::NAN, |(_, _, now)| now)
                );
            }
        }
        if crate::param_log() {
            eprintln!(
                "param-log vst3: state looked at, {} bytes, changed {changed}, {:?}",
                state.len(),
                started.elapsed()
            );
        }
        changed
    }

    /// Sends the editor's queued edits to the audio side, and the audio side's queued
    /// values to the controller, in the order they came.
    fn flush_edits(&mut self, tick: &mut InstanceTick) {
        let values = self
            .edits
            .values
            .lock()
            .map(|mut values| std::mem::take(&mut *values))
            .unwrap_or_default();
        if crate::param_log() && !values.is_empty() {
            eprintln!("param-log vst3: {} performEdit", values.len());
        }
        if !values.is_empty() {
            self.edited_at = Some(Instant::now());
        }
        for (id, value) in values {
            let _ = self.params_in.push((id, value));
            tick.params_changed = true;
        }
        let log = crate::param_log() && self.params_out.slots() < 4_096;
        let (mut outputs, mut ids, mut differ) =
            (0usize, std::collections::BTreeSet::new(), 0usize);
        let mut sample = None;
        while let Ok((id, value)) = self.params_out.pop() {
            if log {
                outputs += 1;
                ids.insert(id);
                if let Some(controller) = &self.controller {
                    // SAFETY: on the UI thread.
                    let held = unsafe { controller.getParamNormalized(id) };
                    if (held - value).abs() > 1e-9 {
                        differ += 1;
                        sample.get_or_insert((id, held, value));
                    }
                }
            }
            if let Some(controller) = &self.controller {
                // SAFETY: on the UI thread.
                unsafe { controller.setParamNormalized(id, value) };
            }
            tick.params_changed = true;
            tick.dirty = true;
        }
        if log {
            eprintln!(
                "param-log vst3: {outputs} output changes, {} ids, {differ} differ from the controller (first: {sample:?})",
                ids.len()
            );
        }
    }
}

impl Instance for Vst3Instance {
    fn slot(&self) -> PluginSlot {
        self.slot.clone()
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        let component = self.component_state()?;
        let controller = self
            .controller
            .as_ref()
            .and_then(|controller| {
                let stream = MemoryStream::new(Vec::new());
                // SAFETY: the SDK's state call, on the UI thread.
                (unsafe { controller.getState(stream_ptr(&stream)) } == kResultOk)
                    .then(|| stream.bytes())
            })
            .unwrap_or_default();
        Some(join_state(&component, &controller))
    }

    fn needs_value_poll(&self) -> bool {
        // It looks at its own state and tells of a change (`sync_controller`).
        false
    }

    fn param_values(&mut self, ids: &[u32]) -> Vec<(u32, f64)> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        // SAFETY: the controller's value call, on the UI thread.
        ids.iter()
            .map(|&id| (id, unsafe { controller.getParamNormalized(id) }))
            .collect()
    }

    fn params(&mut self) -> Vec<ParamView> {
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        let mut params = Vec::new();
        // SAFETY: the controller's parameter calls, on the UI thread, with out structs.
        unsafe {
            for index in 0..controller.getParameterCount() {
                let mut info: ParameterInfo = std::mem::zeroed();
                if controller.getParameterInfo(index, &mut info) != kResultOk {
                    continue;
                }
                let flags = info.flags;
                if flags & kCanAutomate == 0 || flags & (kIsHidden | kIsReadOnly) != 0 {
                    continue;
                }
                let value = controller.getParamNormalized(info.id);
                let mut text: String128 = [0; 128];
                let shown =
                    if controller.getParamStringByValue(info.id, value, &mut text) == kResultOk {
                        let mut shown = read_string128(&text);
                        let units = read_string128(&info.units);
                        if !units.is_empty() && !shown.ends_with(&units) {
                            shown = format!("{shown} {units}");
                        }
                        shown
                    } else {
                        format!("{value:.2}")
                    };
                params.push(ParamView {
                    id: info.id,
                    name: read_string128(&info.title),
                    module: String::new(),
                    min: 0.0,
                    max: 1.0,
                    default: info.defaultNormalizedValue,
                    value,
                    text: shown,
                    stepped: info.stepCount > 0,
                });
            }
        }
        params
    }

    fn set_param(&mut self, id: u32, value: f64) {
        // Edits from the editor and values from the audio side still queued are older than
        // this one: apply them first, so they cannot undo it on the next tick (an undo
        // would then show in the card but not in the plug-in's window).
        let mut tick = InstanceTick::default();
        self.flush_edits(&mut tick);
        if tick.dirty {
            self.edits.dirty.store(true, Ordering::Relaxed);
        }
        if let Some(controller) = &self.controller {
            // SAFETY: on the UI thread.
            unsafe { controller.setParamNormalized(id, value) };
        }
        if crate::param_log() {
            let hash = self.component_state().map_or(0, |state| state_hash(&state));
            eprintln!("param-log vst3: Justice sets param {id} to {value:.4}");
            self.probe = Some((id, value, Instant::now(), hash, 0));
        }
        let _ = self.params_in.push((id, value));
        // On its way to the component, as an edit in the editor is: its state may still be
        // older than this.
        self.edited_at = Some(Instant::now());
    }

    fn has_sidechain(&self) -> bool {
        self.has_sidechain
    }

    fn set_sidechain(&mut self, on: bool) {
        let Some(processor) = self
            .component
            .cast::<IAudioProcessor>()
            .filter(|_| self.has_sidechain)
        else {
            return;
        };
        let component = &self.component;
        // With the slot locked no block runs: a bus changes only while the plug-in is stopped.
        let latency = self.slot.with(|_| {
            // SAFETY: the SDK's calls in its order, on the UI thread, with processing stopped.
            unsafe {
                processor.setProcessing(0);
                component.setActive(0);
                component.activateBus(kAudio as i32, kInput as i32, 1, u8::from(on));
                component.setActive(1);
                processor.setProcessing(1);
                processor.getLatencySamples()
            }
        });
        self.latency = latency.unwrap_or(self.latency);
    }

    fn has_editor(&mut self) -> bool {
        // Asking means creating a view; the answer does not change, so ask once.
        if self.editor.is_some() {
            return true;
        }
        let Some(controller) = &self.controller else {
            return false;
        };
        // SAFETY: on the UI thread; the view is released right away.
        unsafe {
            let view = ComPtr::from_raw(controller.createView(c"editor".as_ptr()));
            view.is_some_and(|view| {
                view.isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID) == kResultTrue
            })
        }
    }

    fn is_editor_open(&self) -> bool {
        self.editor.is_some()
    }

    fn open_editor(&mut self, title: &str) -> Result<(), PluginError> {
        if let Some(editor) = &self.editor {
            editor.window.raise();
            return Ok(());
        }
        let controller = self
            .controller
            .as_ref()
            .ok_or_else(|| PluginError::Editor("the plugin has no editor".into()))?;
        self.editor = Some(Vst3Editor::open(controller, title)?);
        Ok(())
    }

    fn close_editor(&mut self) {
        if let Some(editor) = self.editor.take() {
            editor.close();
        }
    }

    fn hide_editor(&mut self) {
        if let Some(editor) = &self.editor {
            editor.window.hide();
        }
    }

    fn tick(&mut self, now: Instant) -> InstanceTick {
        let mut tick = InstanceTick::default();
        if let Some(editor) = &mut self.editor {
            editor.frame.run(now);
            match editor.window.poll() {
                EditorEvent::Closed => {
                    self.close_editor();
                    tick.editor_closed = true;
                }
                EditorEvent::Resized(width, height) => editor.user_resized(width, height),
                EditorEvent::None => {}
            }
        }
        if let Some(editor) = &mut self.editor
            && let Some((width, height)) = editor.frame.resize.take()
        {
            editor.plugin_resized(width, height);
        }
        self.flush_edits(&mut tick);
        if crate::param_log() {
            self.probe_state(now);
        }
        if self.sync_controller(now) {
            tick.params_changed = true;
            tick.dirty = true;
        }
        tick.dirty |= self.edits.dirty.swap(false, Ordering::Relaxed);
        let restart = self.edits.restart.swap(0, Ordering::Relaxed);
        if crate::param_log() && restart != 0 {
            eprintln!("param-log vst3: restartComponent {restart:#x}");
        }
        if restart & (kParamValuesChanged | kParamTitlesChanged) != 0 {
            tick.params_changed = true;
        }
        tick.restart = restart & (kReloadComponent | kIoChanged | kLatencyChanged) != 0;
        tick
    }

    fn retire(&mut self) {
        self.close_editor();
        self.slot.with(|processor| processor.retire());
        // SAFETY: the SDK's stop sequence, on the UI thread, once the audio side is done.
        unsafe {
            self.component.setActive(0);
            if let Some(controller) = &self.controller {
                controller.setComponentHandler(std::ptr::null_mut());
                if self.separate {
                    connect(&self.component, controller, false);
                    controller.terminate();
                }
            }
            self.controller = None;
            self.component.terminate();
        }
    }
}

/// A VST3 plugin's editor, embedded in a window of Justice's.
struct Vst3Editor {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<PlugFrame>,
    window: X11Window,
    can_resize: bool,
}

impl Vst3Editor {
    fn open(controller: &ComPtr<IEditController>, title: &str) -> Result<Self, PluginError> {
        let error = |what: &str| PluginError::Editor(what.to_owned());
        // SAFETY: the SDK's editor sequence, on the UI thread: create the view, give it a
        // frame, size the window, attach. The frame and window outlive the view's use of
        // them (`close` detaches first).
        unsafe {
            let view = ComPtr::from_raw(controller.createView(c"editor".as_ptr()))
                .ok_or_else(|| error("the plugin has no editor"))?;
            if view.isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID) != kResultTrue {
                return Err(error("its editor does not run on X11"));
            }
            let frame = PlugFrame::new();
            if let Some(frame) = frame.as_com_ref::<IPlugFrame>() {
                view.setFrame(frame.as_ptr());
            }
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
            };
            view.getSize(&mut rect);
            let can_resize = view.canResize() == kResultTrue;
            let (width, height) = (
                (rect.right - rect.left).max(1) as u32,
                (rect.bottom - rect.top).max(1) as u32,
            );
            let window = match X11Window::open(title, width, height, can_resize) {
                Ok(window) => window,
                Err(error) => {
                    view.setFrame(std::ptr::null_mut());
                    return Err(error);
                }
            };
            let parent = window.id() as usize as *mut c_void;
            if view.attached(parent, kPlatformTypeX11EmbedWindowID) != kResultOk {
                view.setFrame(std::ptr::null_mut());
                return Err(error("its editor would not open"));
            }
            Ok(Self {
                view,
                frame,
                window,
                can_resize,
            })
        }
    }

    fn user_resized(&mut self, width: u32, height: u32) {
        // SAFETY: on the UI thread, with the view attached.
        unsafe {
            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            if !self.can_resize {
                self.view.getSize(&mut rect);
            } else {
                self.view.checkSizeConstraint(&mut rect);
                self.view.onSize(&mut rect);
            }
            let settled = (
                (rect.right - rect.left).max(1) as u32,
                (rect.bottom - rect.top).max(1) as u32,
            );
            if settled != (width, height) {
                self.window.set_size(settled.0, settled.1);
            }
        }
    }

    fn plugin_resized(&mut self, width: i32, height: i32) {
        self.window
            .set_size(width.max(1) as u32, height.max(1) as u32);
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        // SAFETY: as above.
        unsafe { self.view.onSize(&mut rect) };
    }

    fn close(self) {
        // SAFETY: detach before the frame and window go.
        unsafe {
            self.view.removed();
            self.view.setFrame(std::ptr::null_mut());
        }
        self.frame.clear();
        drop(self.view);
        drop(self.window);
    }
}

/// The audio side of a running VST3 plugin.
struct Vst3Processor {
    processor: Option<ComPtr<IAudioProcessor>>,
    /// Per bus: its channels, [`INTERNAL_BLOCK_FRAMES`] each, back to back.
    inputs: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    /// Per bus: pointers to its channels (refilled each block).
    input_pointers: Vec<Vec<*mut f32>>,
    output_pointers: Vec<Vec<*mut f32>>,
    input_buses: Vec<AudioBusBuffers>,
    output_buses: Vec<AudioBusBuffers>,
    events: ComWrapper<EventList>,
    changes_in: ComWrapper<ParamChanges>,
    changes_out: ComWrapper<ParamChanges>,
    params_in: rtrb::Consumer<(u32, f64)>,
    params_out: rtrb::Producer<(u32, f64)>,
    /// The parameter each controller moves, by its number.
    wheels: Vec<Option<u32>>,
    held: [bool; 128],
    /// The sound of the second input bus: the sidechain.
    key: crate::key::Key,
}

// SAFETY: the raw pointers point into the processor's own buffers and are rebuilt before
// every block; the plugin's audio processor is called only from the thread that holds the
// slot's lock, as the SDK allows.
unsafe impl Send for Vst3Processor {}

impl Vst3Processor {
    fn new(
        processor: ComPtr<IAudioProcessor>,
        inputs: &[usize],
        outputs: &[usize],
        params_in: rtrb::Consumer<(u32, f64)>,
        params_out: rtrb::Producer<(u32, f64)>,
        wheels: Vec<Option<u32>>,
    ) -> Self {
        let buffers = |counts: &[usize]| -> Vec<Vec<f32>> {
            counts
                .iter()
                .map(|count| vec![0.0; count * INTERNAL_BLOCK_FRAMES])
                .collect()
        };
        let pointers = |counts: &[usize]| -> Vec<Vec<*mut f32>> {
            counts
                .iter()
                .map(|count| vec![std::ptr::null_mut(); *count])
                .collect()
        };
        let buses = |counts: &[usize]| -> Vec<AudioBusBuffers> {
            counts
                .iter()
                .map(|count| AudioBusBuffers {
                    numChannels: *count as i32,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: std::ptr::null_mut(),
                    },
                })
                .collect()
        };
        Self {
            processor: Some(processor),
            inputs: buffers(inputs),
            outputs: buffers(outputs),
            input_pointers: pointers(inputs),
            output_pointers: pointers(outputs),
            input_buses: buses(inputs),
            output_buses: buses(outputs),
            events: EventList::new(),
            changes_in: ParamChanges::new(),
            changes_out: ParamChanges::new(),
            params_in,
            params_out,
            wheels,
            held: [false; 128],
            key: crate::key::Key::new(),
        }
    }

    fn note(&mut self, frame: u32, pitch: u8, velocity: Option<u8>) {
        let events = self.events.events();
        if events.len() == events.capacity() {
            return;
        }
        let pitch = pitch & 0x7f;
        let event = match velocity {
            Some(velocity) => {
                self.held[usize::from(pitch)] = true;
                Event {
                    busIndex: 0,
                    sampleOffset: frame as i32,
                    ppqPosition: 0.0,
                    flags: 0,
                    r#type: kNoteOnEvent as u16,
                    __field0: Event__type0 {
                        noteOn: NoteOnEvent {
                            channel: 0,
                            pitch: i16::from(pitch),
                            tuning: 0.0,
                            velocity: f32::from(velocity) / 127.0,
                            length: 0,
                            noteId: -1,
                        },
                    },
                }
            }
            None => {
                self.held[usize::from(pitch)] = false;
                Event {
                    busIndex: 0,
                    sampleOffset: frame as i32,
                    ppqPosition: 0.0,
                    flags: 0,
                    r#type: kNoteOffEvent as u16,
                    __field0: Event__type0 {
                        noteOff: NoteOffEvent {
                            channel: 0,
                            pitch: i16::from(pitch),
                            velocity: 0.0,
                            noteId: -1,
                            tuning: 0.0,
                        },
                    },
                }
            }
        };
        events.push(event);
    }
}

fn bus_pointers(
    buffers: &mut [Vec<f32>],
    pointers: &mut [Vec<*mut f32>],
    buses: &mut [AudioBusBuffers],
) {
    for ((buffer, pointers), bus) in buffers.iter_mut().zip(pointers.iter_mut()).zip(buses) {
        for (index, pointer) in pointers.iter_mut().enumerate() {
            *pointer = buffer[index * INTERNAL_BLOCK_FRAMES..].as_mut_ptr();
        }
        bus.silenceFlags = 0;
        bus.__field0.channelBuffers32 = pointers.as_mut_ptr();
    }
}

/// The pitch wheel's number among VST3's controllers.
const PITCH_WHEEL: usize = 129;

/// The parameter each controller moves, by its number, as the plugin has them.
fn wheels(controller: &ComPtr<IEditController>) -> Vec<Option<u32>> {
    let Some(mapping) = controller.cast::<IMidiMapping>() else {
        return Vec::new();
    };
    (0..=PITCH_WHEEL as i16)
        .map(|number| {
            let mut id = 0;
            // SAFETY: a call on the main thread, with an out pointer to a local.
            #[allow(unsafe_code)]
            let found = unsafe { mapping.getMidiControllerAssignment(0, 0, number, &mut id) };
            (found == kResultOk).then_some(id)
        })
        .collect()
}

/// The VST3 process context for `transport`.
fn process_context(transport: &Transport) -> vst3::Steinberg::Vst::ProcessContext {
    use vst3::Steinberg::Vst::ProcessContext_::StatesAndFlags_::{
        kBarPositionValid, kCycleActive, kCycleValid, kPlaying, kProjectTimeMusicValid,
        kTempoValid, kTimeSigValid,
    };
    // SAFETY: a plain C struct; all zeros is a valid (empty) context.
    #[allow(unsafe_code)]
    let mut context: vst3::Steinberg::Vst::ProcessContext = unsafe { std::mem::zeroed() };
    let mut state =
        kTempoValid | kTimeSigValid | kProjectTimeMusicValid | kBarPositionValid | kCycleValid;
    if transport.is_playing() {
        state |= kPlaying;
    }
    if transport.is_looping() {
        state |= kCycleActive;
    }
    context.state = state;
    context.sampleRate = transport.sample_rate;
    context.projectTimeSamples = transport.frame;
    context.continousTimeSamples = transport.frame;
    context.projectTimeMusic = transport.beats();
    context.barPositionMusic = transport.bar_start();
    context.cycleStartMusic = transport.beats_at(transport.loop_start);
    context.cycleEndMusic = transport.beats_at(transport.loop_end);
    context.tempo = transport.tempo;
    context.timeSigNumerator = transport.numerator as i32;
    context.timeSigDenominator = transport.denominator as i32;
    context
}

impl PluginProcessor for Vst3Processor {
    fn key(&mut self, sound: [&[f32]; 2]) {
        self.key.set(sound);
    }

    fn process(&mut self, transport: &Transport, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        let _no_denormals = crate::denormals::NoDenormals::new();
        let [left, right] = io;
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        if self.processor.is_none() || frames == 0 {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        self.events.events().clear();
        for event in events {
            match *event {
                PluginEvent::NoteOn {
                    frame,
                    pitch,
                    velocity,
                } => self.note(frame, pitch, Some(velocity)),
                PluginEvent::NoteOff { frame, pitch } => self.note(frame, pitch, None),
                PluginEvent::AllNotesOff => {
                    for pitch in 0..128_u8 {
                        if self.held[usize::from(pitch)] {
                            self.note(0, pitch, None);
                        }
                    }
                }
                PluginEvent::Param { .. } | PluginEvent::Control { .. } => {}
            }
        }
        self.changes_in.clear();
        while let Ok((id, value)) = self.params_in.pop() {
            self.changes_in.add(id, value);
        }
        // Automation, at its frame (VST3 values are normalized already).
        for event in events {
            if let PluginEvent::Param { frame, id, value } = *event {
                self.changes_in
                    .add_at(id, frame as i32, value.clamp(0.0, 1.0));
            }
        }
        // The wheels and pedals are parameters to a VST3, those it says they are.
        for event in events {
            if let PluginEvent::Control {
                frame,
                control,
                value,
            } = *event
            {
                let (number, value) = match control {
                    Control::PitchBend => (PITCH_WHEEL, (value + 1.0) * 0.5),
                    Control::Cc(number) => (usize::from(number), value),
                };
                if let Some(id) = self.wheels.get(number).copied().flatten() {
                    let value = f64::from(value.clamp(0.0, 1.0));
                    self.changes_in.add_at(id, frame as i32, value);
                }
            }
        }
        self.changes_out.clear();

        for buffer in self.inputs.iter_mut().chain(self.outputs.iter_mut()) {
            buffer.fill(0.0);
        }
        if let Some(side) = self.inputs.get_mut(1) {
            self.key.write(side, frames);
        }
        // The main input gets the track's signal; inputs after the sidechain are silent.
        if let Some(main) = self.inputs.first_mut() {
            match main.len() / INTERNAL_BLOCK_FRAMES {
                0 => {}
                1 => {
                    for (out, (l, r)) in main.iter_mut().zip(left.iter().zip(right.iter())) {
                        *out = 0.5 * (l + r);
                    }
                }
                _ => {
                    main[..frames].copy_from_slice(&left[..frames]);
                    main[INTERNAL_BLOCK_FRAMES..INTERNAL_BLOCK_FRAMES + frames]
                        .copy_from_slice(&right[..frames]);
                }
            }
        }
        bus_pointers(
            &mut self.inputs,
            &mut self.input_pointers,
            &mut self.input_buses,
        );
        bus_pointers(
            &mut self.outputs,
            &mut self.output_pointers,
            &mut self.output_buses,
        );
        let mut context = process_context(transport);
        let mut data = ProcessData {
            processMode: kRealtime as i32,
            symbolicSampleSize: kSample32 as i32,
            numSamples: frames as i32,
            numInputs: self.input_buses.len() as i32,
            numOutputs: self.output_buses.len() as i32,
            inputs: self.input_buses.as_mut_ptr(),
            outputs: self.output_buses.as_mut_ptr(),
            inputParameterChanges: self
                .changes_in
                .as_com_ref::<IParameterChanges>()
                .map_or(std::ptr::null_mut(), |c| c.as_ptr()),
            outputParameterChanges: self
                .changes_out
                .as_com_ref::<IParameterChanges>()
                .map_or(std::ptr::null_mut(), |c| c.as_ptr()),
            inputEvents: self
                .events
                .as_com_ref::<IEventList>()
                .map_or(std::ptr::null_mut(), |e| e.as_ptr()),
            outputEvents: std::ptr::null_mut(),
            processContext: &mut context,
        };
        let processed = match &self.processor {
            // SAFETY: every pointer in `data` points into `self`, alive for the call.
            Some(processor) => (unsafe { processor.process(&mut data) }) == kResultOk,
            None => false,
        };
        match (processed, self.outputs.first()) {
            (true, Some(main)) if main.len() >= 2 * INTERNAL_BLOCK_FRAMES => {
                left[..frames].copy_from_slice(&main[..frames]);
                right[..frames]
                    .copy_from_slice(&main[INTERNAL_BLOCK_FRAMES..INTERNAL_BLOCK_FRAMES + frames]);
            }
            (true, Some(main)) if main.len() >= INTERNAL_BLOCK_FRAMES => {
                left[..frames].copy_from_slice(&main[..frames]);
                right[..frames].copy_from_slice(&main[..frames]);
            }
            _ => {
                left.fill(0.0);
                right.fill(0.0);
            }
        }
        for (id, value) in self.changes_out.last_values() {
            let _ = self.params_out.push((id, value));
        }
    }

    fn retire(&mut self) {
        if let Some(processor) = self.processor.take() {
            // SAFETY: from the host's side with the slot locked: no block is running.
            unsafe { processor.setProcessing(0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_goes_to_the_controller_only_when_it_changed() {
        let a = state_hash(b"preset a");
        let b = state_hash(b"preset b");
        assert!(!round_trip(None, a), "the first look only notes it");
        assert!(!round_trip(Some(a), a), "unchanged: no round, so no loop");
        assert!(round_trip(Some(a), b));
    }

    #[test]
    fn class_ids_round_trip_and_states_split_where_they_were_joined() {
        let cid: TUID = std::array::from_fn(|i| (i as u8).wrapping_mul(17) as std::ffi::c_char);
        let id = plugin_id(&cid);
        assert_eq!(id.len(), 5 + 32);
        assert_eq!(class_id(&id), Some(cid));
        assert_eq!(class_id("vst3:12"), None);

        let joined = join_state(b"component", b"controller");
        assert_eq!(
            split_state(&joined),
            Some((&b"component"[..], &b"controller"[..]))
        );
        assert_eq!(split_state(b"garbage"), None);
    }
}
