//! Audio backend abstraction and device configuration.

pub mod config;
pub mod cpal_backend;
pub mod device;

pub use config::{
    AudioConfig, AudioConfigError, LatencyPreset, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES,
};
pub use cpal_backend::CpalBackend;
pub use device::{AudioBackend, AudioDeviceInfo, AudioError, NullBackend, RunningStream};
