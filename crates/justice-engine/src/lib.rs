//! Voice allocation, event scheduling, graph rendering and offline export.

pub mod error;
pub mod event;
pub mod live;
pub mod offline;
pub mod render;
pub mod synth;
pub mod wav;

pub use error::EngineError;
pub use event::{EventKind, ScheduledEvent, build_events};
pub use live::{EngineHandle, LivePlayer, Telemetry, TrackMeters};
pub use offline::{render_offline, render_offline_frames};
pub use render::{INTERNAL_BLOCK_FRAMES, RenderStats, RenderedAudio, Renderer};
pub use synth::Synth;
pub use wav::write_wav;
