//! VST2 plugins, through the VST 2.4 C interface directly.
//!
//! VST2 is deprecated and Steinberg no longer licenses its SDK, but many Linux plugins still
//! ship it. A plugin is one `.so` with a `VSTPluginMain` (or `main`) entry that returns an
//! `AEffect`; everything else goes through that struct's function pointers. The struct and
//! event layouts come from the `vst` crate (MIT, a clean-room implementation of the ABI);
//! the host side is Justice's own, because the crate's host neither sends editor idle calls
//! (plugins built on JUCE run their timers and repaints from them) nor tells instances apart
//! in its callbacks.
//!
//! Each instance's host state hangs off `AEffect::user`, the field VST2 reserves for the
//! host, so callbacks find it without a lock, from any thread.
#![allow(unsafe_code)]

use crate::window::{EditorEvent, X11Window};
use crate::{Instance, InstanceTick, ParamView, PluginError, PluginInfo, PluginKind};
use justice_core::PluginFormat;
use justice_engine::{INTERNAL_BLOCK_FRAMES, PluginEvent, PluginProcessor, PluginSlot, Transport};
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;
use vst::api::{AEffect, consts::VST_MAGIC};
use vst::buffer::SendEventBuffer;
use vst::event::MidiEvent;

/// Most audio channels on either side.
const MAX_CHANNELS: usize = 32;

/// The VST version Justice reports.
const HOST_VERSION: isize = 2400;

/// `effFlags*`.
mod flags {
    pub const HAS_EDITOR: i32 = 1;
    pub const PROGRAM_CHUNKS: i32 = 1 << 5;
    pub const IS_SYNTH: i32 = 1 << 8;
}

/// Opcodes the host sends (`effOpen`, ...).
mod op {
    pub const OPEN: i32 = 0;
    pub const CLOSE: i32 = 1;
    pub const GET_PARAM_LABEL: i32 = 6;
    pub const GET_PARAM_DISPLAY: i32 = 7;
    pub const GET_PARAM_NAME: i32 = 8;
    pub const SET_SAMPLE_RATE: i32 = 10;
    pub const SET_BLOCK_SIZE: i32 = 11;
    pub const MAINS_CHANGED: i32 = 12;
    pub const EDIT_GET_RECT: i32 = 13;
    pub const EDIT_OPEN: i32 = 14;
    pub const EDIT_CLOSE: i32 = 15;
    pub const EDIT_IDLE: i32 = 19;
    pub const GET_CHUNK: i32 = 23;
    pub const SET_CHUNK: i32 = 24;
    pub const PROCESS_EVENTS: i32 = 25;
    pub const GET_PLUG_CATEGORY: i32 = 35;
    pub const GET_EFFECT_NAME: i32 = 45;
    pub const GET_VENDOR_STRING: i32 = 47;
    pub const GET_PRODUCT_STRING: i32 = 48;
    pub const GET_VENDOR_VERSION: i32 = 49;
    pub const SHELL_GET_NEXT_PLUGIN: i32 = 70;
    pub const START_PROCESS: i32 = 71;
    pub const STOP_PROCESS: i32 = 72;
}

/// Opcodes plugins send to the host (`audioMaster*`).
mod master {
    pub const AUTOMATE: i32 = 0;
    pub const VERSION: i32 = 1;
    pub const CURRENT_ID: i32 = 2;
    pub const IDLE: i32 = 3;
    pub const SIZE_WINDOW: i32 = 15;
    pub const GET_SAMPLE_RATE: i32 = 16;
    pub const GET_BLOCK_SIZE: i32 = 17;
    pub const GET_CURRENT_PROCESS_LEVEL: i32 = 23;
    pub const GET_VENDOR_STRING: i32 = 32;
    pub const GET_PRODUCT_STRING: i32 = 33;
    pub const GET_VENDOR_VERSION: i32 = 34;
    pub const CAN_DO: i32 = 37;
    pub const GET_LANGUAGE: i32 = 38;
    pub const UPDATE_DISPLAY: i32 = 42;
    pub const BEGIN_EDIT: i32 = 43;
    pub const END_EDIT: i32 = 44;
    pub const GET_TIME: i32 = 7;
}

/// `VstTimeInfo`: what `audioMasterGetTime` answers.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TimeInfo {
    sample_pos: f64,
    sample_rate: f64,
    nano_seconds: f64,
    ppq_pos: f64,
    tempo: f64,
    bar_start_pos: f64,
    cycle_start_pos: f64,
    cycle_end_pos: f64,
    time_sig_numerator: i32,
    time_sig_denominator: i32,
    smpte_offset: i32,
    smpte_frame_rate: i32,
    samples_to_next_clock: i32,
    flags: i32,
}

/// `VstTimeInfoFlags`.
mod time_flags {
    pub const TRANSPORT_CHANGED: i32 = 1;
    pub const PLAYING: i32 = 2;
    pub const CYCLE_ACTIVE: i32 = 4;
    pub const PPQ_POS_VALID: i32 = 512;
    pub const TEMPO_VALID: i32 = 1024;
    pub const BARS_VALID: i32 = 2048;
    pub const CYCLE_POS_VALID: i32 = 4096;
    pub const TIME_SIG_VALID: i32 = 8192;
}

thread_local! {
    /// The plugin a shell library should start, while its entry point runs on this thread:
    /// what `audioMasterCurrentId` answers (0: the library's own, or its shell).
    static LOADING_ID: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };

    /// The answer to the last `audioMasterGetTime` on this thread: the plugin reads it
    /// through the pointer it gets, during the call it asked from.
    static TIME_INFO: std::cell::UnsafeCell<TimeInfo> =
        const { std::cell::UnsafeCell::new(TimeInfo {
            sample_pos: 0.0,
            sample_rate: 0.0,
            nano_seconds: 0.0,
            ppq_pos: 0.0,
            tempo: 0.0,
            bar_start_pos: 0.0,
            cycle_start_pos: 0.0,
            cycle_end_pos: 0.0,
            time_sig_numerator: 0,
            time_sig_denominator: 0,
            smpte_offset: 0,
            smpte_frame_rate: 0,
            samples_to_next_clock: 0,
            flags: 0,
        }) };
}

/// Where the song is, as an instance's processor last set it: atomics, so a plugin asking
/// from any thread reads it without a lock.
#[derive(Default)]
struct SharedTransport {
    frame: AtomicI64,
    sample_rate: AtomicU64,
    tempo: AtomicU64,
    /// `numerator << 32 | denominator`.
    signature: AtomicU64,
    /// Bit 0 playing, bit 1 looping, bit 2 changed since the last block, bit 3 a song
    /// with tempo or signature changes.
    state: AtomicU32,
    loop_start: AtomicI64,
    loop_end: AtomicI64,
    /// With changes: the bar, the anchor and the beats the tempo map gave (as bits).
    bar_index: AtomicI64,
    anchor_frame: AtomicI64,
    anchor_beats: AtomicU64,
    bar_start_beats: AtomicU64,
    loop_start_beats: AtomicU64,
    loop_end_beats: AtomicU64,
}

impl SharedTransport {
    fn store(&self, transport: &Transport) {
        let was = self.state.load(Ordering::Relaxed);
        let mut state = transport.playing.min(1)
            | transport.looping.min(1) << 1
            | u32::from(transport.steady == 0) << 3;
        if (was ^ state) & 1 != 0 {
            state |= 4;
        }
        self.frame.store(transport.frame, Ordering::Relaxed);
        self.sample_rate
            .store(transport.sample_rate.to_bits(), Ordering::Relaxed);
        self.tempo
            .store(transport.tempo.to_bits(), Ordering::Relaxed);
        self.signature.store(
            u64::from(transport.numerator) << 32 | u64::from(transport.denominator),
            Ordering::Relaxed,
        );
        self.loop_start
            .store(transport.loop_start, Ordering::Relaxed);
        self.loop_end.store(transport.loop_end, Ordering::Relaxed);
        self.bar_index.store(transport.bar_index, Ordering::Relaxed);
        self.anchor_frame
            .store(transport.anchor_frame, Ordering::Relaxed);
        for (to, value) in [
            (&self.anchor_beats, transport.anchor_beats),
            (&self.bar_start_beats, transport.bar_start_beats),
            (&self.loop_start_beats, transport.loop_start_beats),
            (&self.loop_end_beats, transport.loop_end_beats),
        ] {
            to.store(value.to_bits(), Ordering::Relaxed);
        }
        self.state.store(state, Ordering::Relaxed);
    }

    fn load(&self) -> (Transport, bool) {
        let signature = self.signature.load(Ordering::Relaxed);
        let state = self.state.load(Ordering::Relaxed);
        let sample_rate = f64::from_bits(self.sample_rate.load(Ordering::Relaxed));
        let tempo = f64::from_bits(self.tempo.load(Ordering::Relaxed));
        let defaults = Transport::default();
        (
            Transport {
                frame: self.frame.load(Ordering::Relaxed),
                sample_rate: if sample_rate > 0.0 {
                    sample_rate
                } else {
                    defaults.sample_rate
                },
                tempo: if tempo > 0.0 { tempo } else { defaults.tempo },
                numerator: ((signature >> 32) as u32).max(1),
                denominator: (signature as u32).max(1),
                playing: state & 1,
                looping: state >> 1 & 1,
                loop_start: self.loop_start.load(Ordering::Relaxed),
                loop_end: self.loop_end.load(Ordering::Relaxed),
                steady: u32::from(state & 8 == 0),
                bar_index: self.bar_index.load(Ordering::Relaxed),
                anchor_frame: self.anchor_frame.load(Ordering::Relaxed),
                anchor_beats: f64::from_bits(self.anchor_beats.load(Ordering::Relaxed)),
                bar_start_beats: f64::from_bits(self.bar_start_beats.load(Ordering::Relaxed)),
                loop_start_beats: f64::from_bits(self.loop_start_beats.load(Ordering::Relaxed)),
                loop_end_beats: f64::from_bits(self.loop_end_beats.load(Ordering::Relaxed)),
            },
            state & 4 != 0,
        )
    }

    /// The `VstTimeInfo` for it.
    fn time_info(&self) -> TimeInfo {
        let (transport, changed) = self.load();
        let mut flags = time_flags::PPQ_POS_VALID
            | time_flags::TEMPO_VALID
            | time_flags::BARS_VALID
            | time_flags::TIME_SIG_VALID
            | time_flags::CYCLE_POS_VALID;
        if transport.is_playing() {
            flags |= time_flags::PLAYING;
        }
        if transport.is_looping() {
            flags |= time_flags::CYCLE_ACTIVE;
        }
        if changed {
            flags |= time_flags::TRANSPORT_CHANGED;
        }
        TimeInfo {
            sample_pos: transport.frame as f64,
            sample_rate: transport.sample_rate,
            ppq_pos: transport.beats(),
            tempo: transport.tempo,
            bar_start_pos: transport.bar_start(),
            cycle_start_pos: transport.beats_at(transport.loop_start),
            cycle_end_pos: transport.beats_at(transport.loop_end),
            time_sig_numerator: transport.numerator as i32,
            time_sig_denominator: transport.denominator as i32,
            flags,
            ..TimeInfo::default()
        }
    }
}

/// `VstPlugCategory`.
const CATEGORY_SYNTH: isize = 2;
const CATEGORY_OFFLINE: isize = 9;
const CATEGORY_SHELL: isize = 10;
const CATEGORY_GENERATOR: isize = 11;

type Main = unsafe extern "C" fn(
    callback: extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize,
) -> *mut AEffect;

/// `ERect`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    top: i16,
    left: i16,
    bottom: i16,
    right: i16,
}

/// What one instance's plugin told its host, read by the UI tick.
#[derive(Default)]
struct Shared {
    params_changed: AtomicBool,
    dirty: AtomicBool,
    /// The editor size the plugin asked for, as `width << 32 | height`; 0 when none.
    resize: AtomicU64,
    sample_rate: AtomicU64,
    transport: SharedTransport,
}

/// The host callback every instance gets.
extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    _index: i32,
    value: isize,
    ptr: *mut c_void,
    _opt: f32,
) -> isize {
    // SAFETY: `user` is null or an `Arc<Shared>` Justice put there; it is cleared before the
    // Arc is dropped, after the plugin is closed.
    let shared = (!effect.is_null())
        .then(|| unsafe { (*effect).user as *const Shared })
        .filter(|shared| !shared.is_null())
        .map(|shared| unsafe { &*shared });
    match opcode {
        master::VERSION => HOST_VERSION,
        // While a shell's entry point runs: which of its plugins to start.
        master::CURRENT_ID => LOADING_ID.with(std::cell::Cell::get) as isize,
        master::IDLE => 0,
        master::AUTOMATE | master::END_EDIT => {
            if let Some(shared) = shared {
                shared.params_changed.store(true, Ordering::Relaxed);
                shared.dirty.store(true, Ordering::Relaxed);
            }
            0
        }
        master::BEGIN_EDIT => 0,
        master::UPDATE_DISPLAY => {
            if let Some(shared) = shared {
                shared.params_changed.store(true, Ordering::Relaxed);
            }
            1
        }
        master::SIZE_WINDOW => {
            let (width, height) = (_index.max(1) as u64, value.max(1) as u64);
            if let Some(shared) = shared {
                shared.resize.store(width << 32 | height, Ordering::Relaxed);
            }
            1
        }
        master::GET_SAMPLE_RATE => shared.map_or(48_000, |shared| {
            f64::from_bits(shared.sample_rate.load(Ordering::Relaxed)) as isize
        }),
        master::GET_BLOCK_SIZE => INTERNAL_BLOCK_FRAMES as isize,
        master::GET_TIME => {
            let Some(shared) = shared else {
                return 0;
            };
            let info = shared.transport.time_info();
            TIME_INFO.with(|cell| {
                // SAFETY: this thread's own cell; the plugin reads it only until its next
                // call on this thread, as VST2 hosts promise.
                #[allow(unsafe_code)]
                unsafe {
                    *cell.get() = info;
                }
                cell.get() as isize
            })
        }
        // Realtime (2): the only level Justice processes at.
        master::GET_CURRENT_PROCESS_LEVEL => 2,
        master::GET_VENDOR_STRING | master::GET_PRODUCT_STRING => {
            write_string(ptr, "Justice", 64);
            1
        }
        master::GET_VENDOR_VERSION => 1,
        // English.
        master::GET_LANGUAGE => 1,
        master::CAN_DO => {
            if ptr.is_null() {
                return 0;
            }
            // SAFETY: canDo strings are NUL-terminated.
            let what = unsafe { CStr::from_ptr(ptr as *const c_char) };
            match what.to_bytes() {
                b"sendVstEvents" | b"sendVstMidiEvent" | b"sizeWindow" | b"supplyIdle"
                | b"shellCategory" => 1,
                _ => 0,
            }
        }
        _ => 0,
    }
}

/// Writes `text` NUL-terminated into a plugin's buffer of at least `capacity` bytes.
fn write_string(ptr: *mut c_void, text: &str, capacity: usize) {
    if ptr.is_null() || capacity == 0 {
        return;
    }
    let bytes = &text.as_bytes()[..text.len().min(capacity - 1)];
    // SAFETY: the caller's buffer holds `capacity` bytes, per the VST2 opcode's contract.
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        *(ptr as *mut u8).add(bytes.len()) = 0;
    }
}

/// A loaded VST2 library, kept loaded while Justice runs (some plugins do not survive
/// unloading).
pub(crate) struct Library {
    main: Main,
    _library: libloading::Library,
}

impl Library {
    pub(crate) fn load(path: &Path) -> Result<Self, PluginError> {
        Self::open(path)?.ok_or_else(|| {
            PluginError::Load(format!("{}: not a VST2 plugin", crate::file_name(path)))
        })
    }

    /// The library, or `None` when it is no VST2 plugin.
    fn open(path: &Path) -> Result<Option<Self>, PluginError> {
        let error = |error: libloading::Error| {
            PluginError::Load(format!("{}: {error}", crate::file_name(path)))
        };
        // SAFETY: loading a plugin library runs its initialisers: the one trust step every
        // host takes with a plugin the user installed.
        let library = unsafe { libloading::Library::new(path) }.map_err(error)?;
        // SAFETY: the VST2 entry point has this signature.
        let main = unsafe {
            library
                .get::<Main>(b"VSTPluginMain\0")
                .or_else(|_| library.get::<Main>(b"main\0"))
                .map(|symbol| *symbol)
        };
        Ok(main.ok().map(|main| Self {
            main,
            _library: library,
        }))
    }

    /// A new instance of the plugin (opened, not yet started): of the library's own, or
    /// with `id` (its unique id) of one a shell library holds.
    fn instantiate(&self, name: &str, id: i32) -> Result<Effect, PluginError> {
        // A shell asks the host which plugin to start while its entry point runs.
        LOADING_ID.with(|loading| loading.set(id));
        // SAFETY: the entry point, given the host callback.
        let effect = unsafe { (self.main)(host_callback) };
        LOADING_ID.with(|loading| loading.set(0));
        // SAFETY: non-null `effect` points to the plugin's AEffect.
        if effect.is_null() || unsafe { (*effect).magic } != VST_MAGIC {
            return Err(PluginError::Start(format!("{name} did not start")));
        }
        let shared = Arc::new(Shared::default());
        // SAFETY: `user` belongs to the host; it keeps one strong count of `shared`, given
        // back in `Effect::drop`.
        unsafe { (*effect).user = Arc::into_raw(Arc::clone(&shared)) as *mut c_void };
        let effect = Effect { effect, shared };
        effect.dispatch(op::OPEN, 0, 0, ptr::null_mut(), 0.0);
        Ok(effect)
    }
}

/// One plugin instance's AEffect. Closed when dropped.
struct Effect {
    effect: *mut AEffect,
    shared: Arc<Shared>,
}

// SAFETY: VST2 plugins are called from the UI and audio threads, as every host does; Justice
// keeps processing on the audio thread and everything else on the UI thread.
unsafe impl Send for Effect {}
unsafe impl Sync for Effect {}

impl Effect {
    fn dispatch(&self, opcode: i32, index: i32, value: isize, ptr: *mut c_void, opt: f32) -> isize {
        // SAFETY: the plugin's dispatcher, on its own live AEffect.
        unsafe { ((*self.effect).dispatcher)(self.effect, opcode, index, value, ptr, opt) }
    }

    fn get(&self) -> &AEffect {
        // SAFETY: the AEffect lives until `Close`, in `drop`.
        unsafe { &*self.effect }
    }

    fn string(&self, opcode: i32, index: i32) -> String {
        // Plugins often write past the 8 to 64 bytes the spec allows.
        let mut buffer = [0_u8; 512];
        self.dispatch(opcode, index, 0, buffer.as_mut_ptr().cast(), 0.0);
        let end = buffer.iter().position(|&byte| byte == 0).unwrap_or(0);
        String::from_utf8_lossy(&buffer[..end]).trim().to_owned()
    }

    fn param(&self, index: i32) -> f32 {
        (self.get().getParameter)(self.effect, index)
    }

    fn set_param(&self, index: i32, value: f32) {
        // VST2 takes parameters from any thread.
        (self.get().setParameter)(self.effect, index, value)
    }

    fn chunk(&self) -> Option<Vec<u8>> {
        let mut data: *mut c_void = ptr::null_mut();
        let size = self.dispatch(op::GET_CHUNK, 0, 0, (&raw mut data).cast(), 0.0);
        if size <= 0 || data.is_null() {
            return None;
        }
        // SAFETY: the plugin returned `size` bytes at `data`, valid until its next call.
        Some(unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) }.to_vec())
    }

    fn set_chunk(&self, data: &[u8]) {
        self.dispatch(
            op::SET_CHUNK,
            0,
            data.len() as isize,
            data.as_ptr() as *mut c_void,
            0.0,
        );
    }
}

impl Drop for Effect {
    fn drop(&mut self) {
        self.dispatch(op::CLOSE, 0, 0, ptr::null_mut(), 0.0);
        // The AEffect is gone after Close; give back the strong count `user` held.
        // SAFETY: `into_raw` in `instantiate`, given back once.
        unsafe { drop(Arc::from_raw(Arc::as_ptr(&self.shared))) };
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

/// A feature tag for a VST2 category, so the browser can group the plugin by type.
fn category_tag(category: isize, kind: PluginKind) -> Option<&'static str> {
    match category {
        CATEGORY_SYNTH => Some("synth"),
        3 => Some("analyzer"),
        4 => Some("mastering"),
        5 | 7 => Some("spatial"),
        6 => Some("reverb"),
        CATEGORY_GENERATOR => Some("generator"),
        _ if kind == PluginKind::Instrument => Some("synth"),
        _ => None,
    }
}

/// Most plugins read from one shell library.
const MAX_SHELL_PLUGINS: usize = 1_024;

/// The plugins in a VST2 library (loads it and starts each once, to ask): its own, or for
/// a shell library (one file holding several, as some vendors ship them) each it holds.
pub(crate) fn scan(path: &Path) -> Result<Vec<PluginInfo>, PluginError> {
    // A library that is no plugin (plugins ship helpers next to them): not an error.
    let Some(library) = Library::open(path)? else {
        return Ok(Vec::new());
    };
    let file = crate::file_name(path);
    let effect = library.instantiate(&file, 0)?;
    let category = effect.dispatch(op::GET_PLUG_CATEGORY, 0, 0, ptr::null_mut(), 0.0);
    if category != CATEGORY_SHELL {
        return Ok(describe(&effect, category, path, &file)
            .into_iter()
            .collect());
    }
    // A shell: it lists its plugins by unique id and name, until an id of 0.
    let mut held = Vec::new();
    while held.len() < MAX_SHELL_PLUGINS {
        let mut name = [0_u8; 256];
        let id = effect.dispatch(
            op::SHELL_GET_NEXT_PLUGIN,
            0,
            0,
            name.as_mut_ptr().cast(),
            0.0,
        ) as i32;
        if id == 0 {
            break;
        }
        let end = name.iter().position(|&byte| byte == 0).unwrap_or(0);
        held.push((id, String::from_utf8_lossy(&name[..end]).trim().to_owned()));
    }
    drop(effect);
    let mut found = Vec::new();
    for (id, listed) in held {
        // One that does not start is left out; the others are still listed.
        let Ok(inner) = library.instantiate(&listed, id) else {
            continue;
        };
        let category = inner.dispatch(op::GET_PLUG_CATEGORY, 0, 0, ptr::null_mut(), 0.0);
        if inner.get().uniqueId != id || category == CATEGORY_SHELL {
            continue;
        }
        if let Some(mut info) = describe(&inner, category, path, &file) {
            if !listed.is_empty() {
                info.name = listed;
            }
            found.push(info);
        }
    }
    Ok(found)
}

/// What a started plugin says of itself; `None` for an offline one.
fn describe(effect: &Effect, category: isize, path: &Path, file: &str) -> Option<PluginInfo> {
    let plugin = effect.get();
    let kind = match category {
        CATEGORY_SYNTH | CATEGORY_GENERATOR => PluginKind::Instrument,
        CATEGORY_SHELL | CATEGORY_OFFLINE => return None,
        _ if plugin.flags & flags::IS_SYNTH != 0 => PluginKind::Instrument,
        _ if plugin.numInputs == 0 && plugin.numOutputs > 0 => PluginKind::Instrument,
        _ => PluginKind::Effect,
    };
    let mut name = effect.string(op::GET_EFFECT_NAME, 0);
    if name.is_empty() {
        name = effect.string(op::GET_PRODUCT_STRING, 0);
    }
    if name.is_empty() {
        name = file.trim_end_matches(".so").to_owned();
    }
    let version = effect.dispatch(op::GET_VENDOR_VERSION, 0, 0, ptr::null_mut(), 0.0);
    Some(PluginInfo {
        id: plugin_id(plugin.uniqueId, path),
        name,
        vendor: effect.string(op::GET_VENDOR_STRING, 0),
        version: vst2_version(version),
        path: path.to_path_buf(),
        format: PluginFormat::Vst2,
        kind,
        features: std::iter::once(if kind == PluginKind::Instrument {
            "instrument"
        } else {
            "effect"
        })
        .chain(category_tag(category, kind))
        .map(str::to_owned)
        .collect(),
    })
}

/// The unique id in a VST2 plugin's catalog id (`vst2:` and eight hex digits); 0 for one
/// known by its file name.
fn unique_id(id: &str) -> i32 {
    id.strip_prefix("vst2:")
        .filter(|hex| hex.len() == 8)
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .map_or(0, |id| id as i32)
}

const PARAMS_MAGIC: &[u8; 4] = b"JV2P";

/// A running VST2 plugin.
pub(crate) struct Vst2Instance {
    effect: Arc<Effect>,
    _library: Arc<Library>,
    parameters: i32,
    chunks: bool,
    has_editor: bool,
    /// It has inputs after the first two.
    has_sidechain: bool,
    window: Option<X11Window>,
    slot: PluginSlot,
}

impl Vst2Instance {
    /// Starts the plugin `info` at `sample_rate`, with `state` if given.
    pub(crate) fn start(
        library: &Arc<Library>,
        info: &PluginInfo,
        sample_rate: f64,
        state: Option<&[u8]>,
    ) -> Result<Self, PluginError> {
        // A plugin from a shell library is started by its unique id.
        let effect = Arc::new(library.instantiate(&info.name, unique_id(&info.id))?);
        effect
            .shared
            .sample_rate
            .store(sample_rate.to_bits(), Ordering::Relaxed);
        let plugin = effect.get();
        let (inputs, outputs) = (plugin.numInputs.max(0), plugin.numOutputs.max(0));
        if inputs as usize > MAX_CHANNELS || outputs as usize > MAX_CHANNELS {
            return Err(PluginError::Start(format!(
                "{}: more than {MAX_CHANNELS} channels",
                info.name
            )));
        }
        let this = Self {
            parameters: plugin.numParams.max(0),
            chunks: plugin.flags & flags::PROGRAM_CHUNKS != 0,
            has_editor: plugin.flags & flags::HAS_EDITOR != 0,
            has_sidechain: inputs > 2,
            effect: Arc::clone(&effect),
            _library: Arc::clone(library),
            window: None,
            slot: PluginSlot::silent(),
        };
        effect.dispatch(
            op::SET_SAMPLE_RATE,
            0,
            0,
            ptr::null_mut(),
            sample_rate as f32,
        );
        effect.dispatch(
            op::SET_BLOCK_SIZE,
            0,
            INTERNAL_BLOCK_FRAMES as isize,
            ptr::null_mut(),
            0.0,
        );
        if let Some(state) = state {
            this.restore(state);
        }
        effect.dispatch(op::MAINS_CHANGED, 0, 1, ptr::null_mut(), 0.0);
        effect.dispatch(op::START_PROCESS, 0, 0, ptr::null_mut(), 0.0);
        let processor = Vst2Processor::new(effect, inputs as usize, outputs as usize);
        Ok(Self {
            slot: PluginSlot::new(Box::new(processor)),
            ..this
        })
    }

    fn restore(&self, state: &[u8]) {
        if let Some(values) = state.strip_prefix(PARAMS_MAGIC) {
            for (index, value) in values.chunks_exact(4).enumerate() {
                if let Ok(bytes) = value.try_into() {
                    self.effect
                        .set_param(index as i32, f32::from_le_bytes(bytes));
                }
            }
        } else if self.chunks {
            self.effect.set_chunk(state);
        }
    }

    fn editor_size(&self) -> Option<(u32, u32)> {
        let mut rect: *mut Rect = ptr::null_mut();
        self.effect
            .dispatch(op::EDIT_GET_RECT, 0, 0, (&raw mut rect).cast(), 0.0);
        if rect.is_null() {
            return None;
        }
        // SAFETY: the plugin returned a pointer to its own ERect.
        let rect = unsafe { *rect };
        let (width, height) = (
            i32::from(rect.right) - i32::from(rect.left),
            i32::from(rect.bottom) - i32::from(rect.top),
        );
        (width > 0 && height > 0).then_some((width as u32, height as u32))
    }
}

impl Instance for Vst2Instance {
    fn slot(&self) -> PluginSlot {
        self.slot.clone()
    }

    fn latency(&self) -> u32 {
        // A plugin changes it and asks for a restart (`audioMasterIOChanged`); reading the
        // field each time sees it either way.
        u32::try_from(self.effect.get().initialDelay).unwrap_or(0)
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        if self.chunks
            && let Some(data) = self.effect.chunk()
        {
            return Some(data);
        }
        // No chunks: every parameter's value.
        let mut bytes = PARAMS_MAGIC.to_vec();
        for index in 0..self.parameters {
            bytes.extend_from_slice(&self.effect.param(index).to_le_bytes());
        }
        Some(bytes)
    }

    fn params(&mut self) -> Vec<ParamView> {
        (0..self.parameters)
            .map(|index| {
                let value = f64::from(self.effect.param(index));
                let text = self.effect.string(op::GET_PARAM_DISPLAY, index);
                let label = self.effect.string(op::GET_PARAM_LABEL, index);
                let text = match (text.as_str(), label.as_str()) {
                    ("", _) => format!("{value:.2}"),
                    (text, "") => text.to_owned(),
                    (text, label) => format!("{text} {label}"),
                };
                ParamView {
                    id: index as u32,
                    name: self.effect.string(op::GET_PARAM_NAME, index),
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

    fn param_values(&mut self, ids: &[u32]) -> Vec<(u32, f64)> {
        ids.iter()
            .filter(|&&id| (id as usize) < self.parameters as usize)
            .map(|&id| (id, f64::from(self.effect.param(id as i32))))
            .collect()
    }

    fn set_param(&mut self, id: u32, value: f64) {
        self.effect.set_param(id as i32, value as f32);
    }

    fn has_sidechain(&self) -> bool {
        self.has_sidechain
    }

    fn has_editor(&mut self) -> bool {
        self.has_editor
    }

    fn is_editor_open(&self) -> bool {
        self.window.is_some()
    }

    fn open_editor(&mut self, title: &str) -> Result<(), PluginError> {
        if let Some(window) = &self.window {
            window.raise();
            return Ok(());
        }
        if !self.has_editor {
            return Err(PluginError::Editor("the plugin has no editor".into()));
        }
        let (width, height) = self.editor_size().unwrap_or((800, 600));
        let mut window = X11Window::open(title, width, height, false)?;
        self.effect.shared.resize.store(0, Ordering::Relaxed);
        self.effect.dispatch(
            op::EDIT_OPEN,
            0,
            0,
            window.id() as usize as *mut c_void,
            0.0,
        );
        // Some plugins know their size only once open.
        if let Some(size) = self.editor_size()
            && size != (width, height)
        {
            window.set_size(size.0, size.1);
        }
        self.window = Some(window);
        Ok(())
    }

    fn hide_editor(&mut self) {
        if let Some(window) = &self.window {
            window.hide();
        }
    }

    fn close_editor(&mut self) {
        if let Some(window) = self.window.take() {
            self.effect
                .dispatch(op::EDIT_CLOSE, 0, 0, ptr::null_mut(), 0.0);
            drop(window);
        }
    }

    fn tick(&mut self, _now: Instant) -> InstanceTick {
        let mut tick = InstanceTick::default();
        if self.window.is_some() {
            // The editor's own timers and repaints (JUCE's message loop) run from this.
            self.effect
                .dispatch(op::EDIT_IDLE, 0, 0, ptr::null_mut(), 0.0);
            let resize = self.effect.shared.resize.swap(0, Ordering::Relaxed);
            let window = self.window.as_mut().expect("checked above");
            if resize != 0 {
                window.set_size((resize >> 32) as u32, resize as u32);
            }
            if window.poll() == EditorEvent::Closed {
                self.close_editor();
                tick.editor_closed = true;
            }
        }
        let shared = &self.effect.shared;
        tick.params_changed = shared.params_changed.swap(false, Ordering::Relaxed);
        tick.dirty = shared.dirty.swap(false, Ordering::Relaxed);
        tick
    }

    fn retire(&mut self) {
        self.close_editor();
        // Processing stops here, on the UI thread; the plugin closes when the last `Effect`
        // reference goes, which is this instance's.
        self.slot.with(|processor| processor.retire());
    }
}

/// The audio side of a running VST2 plugin.
struct Vst2Processor {
    effect: Option<Arc<Effect>>,
    inputs: Vec<f32>,
    outputs: Vec<f32>,
    input_count: usize,
    output_count: usize,
    events: SendEventBuffer,
    pending: Vec<MidiEvent>,
    held: [bool; 128],
    /// The sound of the inputs after the first two: the sidechain.
    key: crate::key::Key,
}

impl Vst2Processor {
    fn new(effect: Arc<Effect>, inputs: usize, outputs: usize) -> Self {
        Self {
            effect: Some(effect),
            inputs: vec![0.0; inputs * INTERNAL_BLOCK_FRAMES],
            outputs: vec![0.0; outputs * INTERNAL_BLOCK_FRAMES],
            input_count: inputs,
            output_count: outputs,
            events: SendEventBuffer::new(1_024),
            pending: Vec::with_capacity(1_024),
            held: [false; 128],
            key: crate::key::Key::new(),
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
    fn key(&mut self, sound: [&[f32]; 2]) {
        self.key.set(sound);
    }

    fn process(&mut self, transport: &Transport, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        let _no_denormals = crate::denormals::NoDenormals::new();
        let [left, right] = io;
        let frames = left.len().min(right.len()).min(INTERNAL_BLOCK_FRAMES);
        if let Some(effect) = &self.effect {
            effect.shared.transport.store(transport);
        }
        if self.effect.is_none() || frames == 0 {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        self.pending.clear();
        for event in events {
            match *event {
                PluginEvent::NoteOn {
                    frame,
                    pitch,
                    velocity,
                } => {
                    self.held[usize::from(pitch & 0x7f)] = true;
                    self.midi(frame, [0x90, pitch & 0x7f, velocity.clamp(1, 127)]);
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
                PluginEvent::Param { .. } => {}
                PluginEvent::Control {
                    frame,
                    control,
                    value,
                } => self.midi(frame, crate::midi_message(control, value)),
            }
        }
        let Some(effect) = self.effect.as_ref() else {
            return;
        };
        // Automation: VST2 has no timed parameter changes, so they apply at the block's
        // start (values are normalized already).
        for event in events {
            if let PluginEvent::Param { id, value, .. } = *event {
                effect.set_param(id as i32, value.clamp(0.0, 1.0) as f32);
            }
        }
        if !self.pending.is_empty() {
            self.events.store_events(self.pending.iter().copied());
            effect.dispatch(
                op::PROCESS_EVENTS,
                0,
                0,
                (self.events.events() as *const vst::api::Events)
                    .cast_mut()
                    .cast(),
                0.0,
            );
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
        if let Some(side) = self.inputs.get_mut(2 * INTERNAL_BLOCK_FRAMES..) {
            self.key.write(side, frames);
        }
        let mut ins = [ptr::null::<f32>(); MAX_CHANNELS];
        for (slot, channel) in ins
            .iter_mut()
            .zip(self.inputs.chunks_exact(INTERNAL_BLOCK_FRAMES))
        {
            *slot = channel.as_ptr();
        }
        let mut outs = [ptr::null_mut::<f32>(); MAX_CHANNELS];
        for (slot, channel) in outs
            .iter_mut()
            .zip(self.outputs.chunks_exact_mut(INTERNAL_BLOCK_FRAMES))
        {
            *slot = channel.as_mut_ptr();
        }
        // One pointer per channel, each to `frames` samples the processor owns.
        (effect.get().processReplacing)(
            effect.effect,
            ins.as_ptr(),
            outs.as_mut_ptr(),
            frames as i32,
        );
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
        // Called on the UI thread with the slot locked: processing stops here.
        if let Some(effect) = self.effect.take() {
            effect.dispatch(op::STOP_PROCESS, 0, 0, ptr::null_mut(), 0.0);
            effect.dispatch(op::MAINS_CHANGED, 0, 0, ptr::null_mut(), 0.0);
        }
    }
}

/// A VST2 vendor version as people write it: plug-ins report it as a plain number, mostly
/// 0xMMmmpp (1.0.7 = 0x10007 = 65543), older ones as 1234 for 1.2.3.4.
fn vst2_version(raw: isize) -> String {
    match raw {
        ..=0 => String::new(),
        1..=9999 => {
            let digits: Vec<String> = raw.to_string().chars().map(String::from).collect();
            digits.join(".")
        }
        _ => format!("{}.{}.{}", raw >> 16, (raw >> 8) & 0xFF, raw & 0xFF),
    }
}

#[cfg(test)]
mod time_tests {
    use super::*;

    #[test]
    fn get_time_answers_a_vst_time_info_of_the_song() {
        // VstTimeInfo: eight doubles and six 32-bit ints.
        assert_eq!(size_of::<TimeInfo>(), 88);
        let shared = SharedTransport::default();
        let playing = Transport {
            frame: 48_000,
            playing: 1,
            ..Transport::stopped(48_000.0, 120.0, 3, 4)
        };
        shared.store(&playing);
        let info = shared.time_info();
        assert!((info.ppq_pos - 2.0).abs() < 1e-9);
        assert!((info.bar_start_pos - 0.0).abs() < 1e-9);
        assert_eq!((info.time_sig_numerator, info.time_sig_denominator), (3, 4));
        assert!(info.flags & time_flags::PLAYING != 0);
        assert!(
            info.flags & time_flags::TRANSPORT_CHANGED != 0,
            "it started"
        );
        shared.store(&playing.later(64));
        assert!(shared.time_info().flags & time_flags::TRANSPORT_CHANGED == 0);
    }

    #[test]
    fn a_shell_is_told_which_plugin_to_start() {
        // Catalog ids carry the unique id a shell starts its plugin by.
        assert_eq!(unique_id("vst2:4A757374"), 0x4A75_7374);
        assert_eq!(unique_id("vst2:FFFFFFFE"), -2);
        assert_eq!(unique_id("vst2:Synth.so"), 0);
        // While the entry point runs, `audioMasterCurrentId` answers it; after, 0 again.
        let ask = || {
            host_callback(
                ptr::null_mut(),
                master::CURRENT_ID,
                0,
                0,
                ptr::null_mut(),
                0.0,
            )
        };
        LOADING_ID.with(|loading| loading.set(0x4A75_7374));
        assert_eq!(ask(), 0x4A75_7374);
        LOADING_ID.with(|loading| loading.set(0));
        assert_eq!(ask(), 0);
    }
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn vendor_versions_read_as_people_write_them() {
        assert_eq!(super::vst2_version(0x10007), "1.0.7");
        assert_eq!(super::vst2_version(1234), "1.2.3.4");
        assert_eq!(super::vst2_version(0), "");
    }
}
