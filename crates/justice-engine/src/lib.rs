//! Voice allocation, event scheduling, graph rendering and offline export.

pub mod audio_clips;
mod automation;
mod controls;
pub mod drums;
pub mod effects;
pub mod error;
pub mod event;
mod export;
pub mod instrument;
pub mod latency;
pub mod live;
pub mod loopback;
pub mod offline;
pub mod piano;
pub mod plugin;
pub mod render;
pub mod sample;
pub mod sampler;
mod sends;
pub mod sidechain;
pub mod stretch;
pub mod synth;
pub mod wav;

pub use drums::{DrumKit, render_sound};
pub use error::EngineError;
pub use event::{EventKind, ScheduledEvent, build_events};
pub use export::{ExportFormat, export_memory, free_memory, mp3_encoder, write_audio};
pub use instrument::{InstrumentPlayer, InstrumentSpec};
pub use live::{
    EngineHandle, InputFeed, LivePlayer, MasterLoudness, Measurer, Recorder, Telemetry,
    TrackMeters, TrackTap,
};
pub use offline::{
    record_track, render_offline, render_offline_frames, render_project_folder, render_with_plugins,
};
pub use plugin::{
    DeviceKey, PluginEvent, PluginInstrument, PluginProcessor, PluginSlot, PluginSlots, Start,
    Transport,
};
pub use render::{INTERNAL_BLOCK_FRAMES, RenderStats, RenderedAudio, Renderer};
pub use sample::{
    ProcessKey, SAMPLE_EXTENSIONS, SampleBuffer, SampleCache, SampleError, load_sample,
};
pub use sampler::Sampler;
pub use synth::Synth;
pub use wav::{write_mono_wav, write_wav};
