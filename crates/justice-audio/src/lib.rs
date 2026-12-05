//! Audio backend abstraction and device configuration.

pub mod config;
pub mod device;

pub use config::{
    AudioConfig, AudioConfigError, LatencyPreset, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES,
};
pub use device::{AudioBackend, AudioDeviceInfo, AudioError, NullBackend, StreamHandle};
