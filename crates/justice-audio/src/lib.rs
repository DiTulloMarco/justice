//! Audio backend abstraction and device configuration.

pub mod config;
pub mod cpal_backend;
pub mod device;
pub mod input;
#[cfg(target_os = "linux")]
mod rt_guard;
pub mod settings;

pub use config::{
    AudioConfig, AudioConfigError, LatencyPreset, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES,
};
pub use cpal_backend::{COMMON_SAMPLE_RATES, CpalBackend};
pub use device::{
    AudioBackend, AudioDeviceInfo, AudioError, MeasuredLatency, NullBackend, RunningStream,
    StreamEvent,
};
pub use input::{INPUT_RING_SECONDS, InputDeviceInfo, InputLevel, RunningInput};
#[cfg(target_os = "linux")]
pub use rt_guard::demotions;

/// Gives the calling thread real-time priority for audio in blocks of `frames` at `rate`
/// (through rtkit), guarded like the main audio thread against one long block: for the audio
/// thread of a plug-in's helper process. Without rtkit it keeps normal priority.
pub fn promote_audio_thread(frames: u32, rate: u32) {
    if audio_thread_priority::promote_current_thread_to_real_time(frames, rate).is_ok() {
        rt_guard::install(frames, rate);
        rt_guard::enter();
    }
}
pub use settings::{
    AudioSettings, BUFFER_CHOICES, DeviceSettings, InputChannels, InputSettings, MeasuredRoundTrip,
    RECORD_OFFSET_RANGE_MS, config_dir,
};
