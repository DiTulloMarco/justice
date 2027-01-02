//! A small CLAP synth for Justice's tests: a sine per held key at
//! `0.2 × velocity × level`, in stereo, with one parameter (Level) and its state.
//!
//! Key 0 (C-1) is a crash on purpose: the plugin aborts its process, for testing that a
//! crashing plugin takes only its helper process down.
//!
//! Built as a `.clap` bundle (`cargo build -p justice-test-plugin`, then copy
//! `libjustice_test_plugin.so` to `TestSynth.clap`) it can be loaded by Justice too.

use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::note_ports::{
    NoteDialect, NoteDialects, NotePortInfo, NotePortInfoWriter, PluginNotePorts,
    PluginNotePortsImpl,
};
use clack_extensions::params::{
    ParamDisplayWriter, ParamInfo, ParamInfoFlags, ParamInfoWriter, PluginAudioProcessorParams,
    PluginMainThreadParams, PluginParams,
};
use clack_extensions::state::{PluginState, PluginStateImpl};
use clack_plugin::events::Match;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;
use clack_plugin::stream::{InputStream, OutputStream};
use std::ffi::CStr;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The plugin's id.
pub const PLUGIN_ID: &str = "org.justice.test-synth";
/// The Level parameter's id.
pub const LEVEL: u32 = 1;
/// The key that makes the plugin abort its process.
pub const CRASH_KEY: u16 = 0;

/// The song as the last block heard it: tempo (f64 bits), and position in beats (f64 bits),
/// 0 when no transport came.
pub static HEARD_TEMPO: AtomicU64 = AtomicU64::new(0);
pub static HEARD_BEATS: AtomicU64 = AtomicU64::new(0);

/// A test synth: a sine per held key at `0.2 × velocity × level`, in stereo.
pub struct TestSynth;

pub struct Shared {
    level: AtomicU32,
}

impl Shared {
    fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    fn set_level(&self, level: f32) {
        self.level
            .store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn handle(&self, event: &UnknownEvent) {
        if let Some(CoreEventSpace::ParamValue(event)) = event.as_core_event()
            && event.param_id() == ClapId::new(LEVEL)
        {
            self.set_level(event.value() as f32);
        }
    }
}

impl PluginShared<'_> for Shared {}

pub struct MainThread<'a> {
    shared: &'a Shared,
}

impl<'a> PluginMainThread<'a, Shared> for MainThread<'a> {}

pub struct Processor<'a> {
    shared: &'a Shared,
    rate: f32,
    voices: Vec<(u16, f32, f32)>,
}

impl Plugin for TestSynth {
    type AudioProcessor<'a> = Processor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<'_, Self>, _shared: Option<&Shared>) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginNotePorts>()
            .register::<PluginParams>()
            .register::<PluginState>();
    }
}

impl DefaultPluginFactory for TestSynth {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new(PLUGIN_ID, "Test Synth")
            .with_vendor("Justice")
            .with_features([INSTRUMENT, SYNTHESIZER])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<Shared, PluginError> {
        Ok(Shared {
            level: AtomicU32::new(0.5_f32.to_bits()),
        })
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        shared: &'a Shared,
    ) -> Result<MainThread<'a>, PluginError> {
        Ok(MainThread { shared })
    }
}

impl<'a> PluginAudioProcessor<'a, Shared, MainThread<'a>> for Processor<'a> {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &MainThread<'_>,
        shared: &'a Shared,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            shared,
            rate: config.sample_rate as f32,
            voices: Vec::with_capacity(16),
        })
    }

    fn process(
        &mut self,
        process: Process<'_>,
        mut audio: Audio<'_>,
        events: Events<'_>,
    ) -> Result<ProcessStatus, PluginError> {
        let (tempo, beats) = process.transport.map_or((0.0, 0.0), |transport| {
            (transport.tempo, transport.song_pos_beats.to_float())
        });
        HEARD_TEMPO.store(f64::to_bits(tempo), Ordering::Relaxed);
        HEARD_BEATS.store(f64::to_bits(beats), Ordering::Relaxed);
        let mut port = audio
            .output_port(0)
            .ok_or(PluginError::Message("no output"))?;
        let mut channels = port
            .channels()?
            .into_f32()
            .ok_or(PluginError::Message("not f32"))?;
        let left = channels
            .channel_mut(0)
            .ok_or(PluginError::Message("no channel"))?;
        left.fill(0.0);
        for batch in events.input.batch() {
            for event in batch.events() {
                match event.as_core_event() {
                    Some(CoreEventSpace::NoteOn(on)) => {
                        if let Match::Specific(key) = on.key() {
                            if key == CRASH_KEY {
                                std::process::abort();
                            }
                            self.voices.push((key, 0.0, on.velocity() as f32));
                        }
                    }
                    Some(CoreEventSpace::NoteOff(off)) => match off.key() {
                        Match::Specific(key) => self.voices.retain(|voice| voice.0 != key),
                        Match::All => self.voices.clear(),
                    },
                    _ => self.shared.handle(event),
                }
            }
            let level = self.shared.level();
            for sample in &mut left[batch.sample_bounds()] {
                for (key, phase, velocity) in &mut self.voices {
                    let hz = 440.0 * 2.0_f32.powf((f32::from(*key) - 69.0) / 12.0);
                    *sample += phase.sin() * 0.2 * *velocity * level;
                    *phase =
                        (*phase + std::f32::consts::TAU * hz / self.rate) % std::f32::consts::TAU;
                }
            }
        }
        let (first, mut rest) = channels.split_at_mut(1);
        let first = first.channel(0).ok_or(PluginError::Message("no channel"))?;
        if let Some(right) = rest.channel_mut(0) {
            right.copy_from_slice(first);
        }
        Ok(ProcessStatus::Continue)
    }
}

impl PluginAudioPortsImpl for MainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        u32::from(!is_input)
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter<'_>) {
        if !is_input && index == 0 {
            writer.set(&AudioPortInfo {
                id: ClapId::new(0),
                name: b"main",
                channel_count: 2,
                flags: AudioPortFlags::IS_MAIN,
                port_type: Some(AudioPortType::STEREO),
                in_place_pair: None,
            });
        }
    }
}

impl PluginNotePortsImpl for MainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        u32::from(is_input)
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut NotePortInfoWriter<'_>) {
        if is_input && index == 0 {
            writer.set(&NotePortInfo {
                id: ClapId::new(0),
                name: b"notes",
                preferred_dialect: Some(NoteDialect::Clap),
                supported_dialects: NoteDialects::CLAP,
            });
        }
    }
}

impl PluginMainThreadParams for MainThread<'_> {
    fn count(&self) -> u32 {
        1
    }

    fn get_info(&self, index: u32, info: &mut ParamInfoWriter<'_>) {
        if index == 0 {
            info.set(&ParamInfo {
                id: ClapId::new(LEVEL),
                flags: ParamInfoFlags::IS_AUTOMATABLE,
                cookie: Default::default(),
                name: b"Level",
                module: b"",
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.5,
            });
        }
    }

    fn get_value(&self, id: ClapId) -> Option<f64> {
        (id == ClapId::new(LEVEL)).then(|| f64::from(self.shared.level()))
    }

    fn value_to_text(
        &self,
        id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter<'_>,
    ) -> std::fmt::Result {
        if id == ClapId::new(LEVEL) {
            write!(writer, "{:.0} %", value * 100.0)
        } else {
            Err(std::fmt::Error)
        }
    }

    fn text_to_value(&self, _id: ClapId, _text: &CStr) -> Option<f64> {
        None
    }

    fn flush(&self, input: &InputEvents<'_>, _output: &mut OutputEvents<'_>) {
        for event in input {
            self.shared.handle(event);
        }
    }
}

impl PluginAudioProcessorParams for Processor<'_> {
    fn flush(&mut self, input: &InputEvents<'_>, _output: &mut OutputEvents<'_>) {
        for event in input {
            self.shared.handle(event);
        }
    }
}

impl PluginStateImpl for MainThread<'_> {
    fn save(&self, output: &mut OutputStream<'_>) -> Result<(), PluginError> {
        output.write_all(&self.shared.level().to_le_bytes())?;
        Ok(())
    }

    fn load(&self, input: &mut InputStream<'_>) -> Result<(), PluginError> {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        self.shared.set_level(f32::from_le_bytes(bytes));
        Ok(())
    }
}

/// The test ducker's id.
pub const DUCKER_ID: &str = "org.justice.test-ducker";

/// A test effect with a sidechain input: its output is its input less the sidechain's sound.
pub struct TestDucker;

pub struct DuckerShared;
impl PluginShared<'_> for DuckerShared {}
pub struct DuckerMain;
impl<'a> PluginMainThread<'a, DuckerShared> for DuckerMain {}
pub struct DuckerProcessor;

impl Plugin for TestDucker {
    type AudioProcessor<'a> = DuckerProcessor;
    type Shared<'a> = DuckerShared;
    type MainThread<'a> = DuckerMain;

    fn declare_extensions(
        builder: &mut PluginExtensions<'_, Self>,
        _shared: Option<&DuckerShared>,
    ) {
        builder.register::<PluginAudioPorts>();
    }
}

impl DefaultPluginFactory for TestDucker {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new(DUCKER_ID, "Test Ducker")
            .with_vendor("Justice")
            .with_features([AUDIO_EFFECT])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<DuckerShared, PluginError> {
        Ok(DuckerShared)
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a DuckerShared,
    ) -> Result<DuckerMain, PluginError> {
        Ok(DuckerMain)
    }
}

impl<'a> PluginAudioProcessor<'a, DuckerShared, DuckerMain> for DuckerProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &DuckerMain,
        _shared: &'a DuckerShared,
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn process(
        &mut self,
        _process: Process<'_>,
        mut audio: Audio<'_>,
        _events: Events<'_>,
    ) -> Result<ProcessStatus, PluginError> {
        const MISSING: PluginError = PluginError::Message("a port is missing");
        for channel in 0..2 {
            let mut sound = [[0.0_f32; 64]; 2];
            let mut frames = 0;
            for (index, sound) in sound.iter_mut().enumerate() {
                let port = audio.input_port(index).ok_or(MISSING)?;
                let channels = port.channels()?.into_f32().ok_or(MISSING)?;
                let input = channels.channel(channel).ok_or(MISSING)?;
                frames = input.len().min(64);
                sound[..frames].copy_from_slice(&input[..frames]);
            }
            let mut port = audio.output_port(0).ok_or(MISSING)?;
            let mut channels = port.channels()?.into_f32().ok_or(MISSING)?;
            let out = channels.channel_mut(channel).ok_or(MISSING)?;
            for (frame, out) in out[..frames].iter_mut().enumerate() {
                *out = sound[0][frame] - sound[1][frame];
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

impl PluginAudioPortsImpl for DuckerMain {
    fn count(&self, is_input: bool) -> u32 {
        1 + u32::from(is_input)
    }

    fn get(&self, index: u32, _is_input: bool, writer: &mut AudioPortInfoWriter<'_>) {
        writer.set(&AudioPortInfo {
            id: ClapId::new(index),
            name: if index == 0 { b"main" } else { b"sidechain" },
            channel_count: 2,
            flags: if index == 0 {
                AudioPortFlags::IS_MAIN
            } else {
                AudioPortFlags::empty()
            },
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: None,
        });
    }
}

#[allow(unsafe_code)]
mod entry {
    use super::TestSynth;
    use clack_plugin::prelude::*;
    clack_export_entry!(SinglePluginEntry<TestSynth>);
}
