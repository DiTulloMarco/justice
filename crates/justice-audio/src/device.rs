//! Audio backend abstraction.
//!
//! The engine depends on this trait, not on CPAL. A native PipeWire or JACK backend can be added
//! later without touching the renderer. The callback runs on the real-time thread and must obey
//! the rules in `docs/real-time-safety.md`.

use crate::config::{AudioConfig, AudioConfigError};
use thiserror::Error;

/// Information about an audio device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    /// Stable identifier used to persist per-device settings.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Whether this is the system default device.
    pub is_default: bool,
    /// Maximum number of output channels.
    pub max_output_channels: u16,
}

/// Errors produced by an audio backend.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AudioError {
    /// The configuration is invalid.
    #[error(transparent)]
    Config(#[from] AudioConfigError),
    /// The backend is unavailable.
    #[error("audio backend unavailable: {0}")]
    Unavailable(String),
    /// The requested device does not exist.
    #[error("audio device not found: {0}")]
    DeviceNotFound(String),
    /// The stream could not be started.
    #[error("could not start audio stream: {0}")]
    StreamStart(String),
}

/// A handle to a running stream.
pub trait StreamHandle: Send {
    /// Stops the stream and releases the device.
    fn stop(self);
}

/// An audio backend.
pub trait AudioBackend {
    /// Lists available output devices.
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError>;

    /// Returns the default output device.
    fn default_device(&self) -> Result<AudioDeviceInfo, AudioError>;

    /// Starts a stream. The callback receives interleaved `f32` samples and the frame count.
    fn start<F>(
        &mut self,
        config: AudioConfig,
        callback: F,
    ) -> Result<Box<dyn StreamHandle>, AudioError>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static;
}

/// A backend that produces no devices. Useful for tests and offline-only builds.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullBackend;

impl AudioBackend for NullBackend {
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError> {
        Ok(Vec::new())
    }

    fn default_device(&self) -> Result<AudioDeviceInfo, AudioError> {
        Err(AudioError::Unavailable(
            "no audio backend configured".to_owned(),
        ))
    }

    fn start<F>(
        &mut self,
        _config: AudioConfig,
        _callback: F,
    ) -> Result<Box<dyn StreamHandle>, AudioError>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        Err(AudioError::Unavailable(
            "no audio backend configured".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_backend_has_no_devices() {
        let backend = NullBackend;
        assert!(backend.devices().expect("devices").is_empty());
        assert!(backend.default_device().is_err());
    }
}
