//! Audio backend abstraction and device configuration.

pub mod config;
pub mod cpal_backend;
pub mod device;
#[cfg(target_os = "linux")]
mod rt_guard;
pub mod settings;

pub use config::{
    AudioConfig, AudioConfigError, LatencyPreset, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES,
};
pub use cpal_backend::{COMMON_SAMPLE_RATES, CpalBackend};
pub use device::{
    AudioBackend, AudioDeviceInfo, AudioError, NullBackend, RunningStream, StreamEvent,
};
#[cfg(target_os = "linux")]
pub use rt_guard::demotions;
pub use settings::{AudioSettings, BUFFER_CHOICES, DeviceSettings, config_dir};
