//! Audio backend abstraction.
//!
//! The engine depends on this trait, not on CPAL. A native PipeWire or JACK backend can be added
//! later without touching the renderer. The callback runs on the real-time thread and must obey
//! the rules in `docs/real-time-safety.md`.

use crate::config::{AudioConfig, AudioConfigError};
use justice_i18n::tr_format;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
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
    /// Common sample rates the device plays as 32-bit float stereo, ascending.
    pub sample_rates: Vec<u32>,
    /// Smallest and largest buffer the device accepts, in frames, when it says.
    pub buffer_range: Option<(u32, u32)>,
}

/// Something that happened to a running stream, reported from the audio thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// A buffer underrun or a recoverable device error: a dropout was heard.
    Xrun,
    /// The device went away (unplugged, or its server stopped); the stream is dead.
    DeviceLost,
}

/// Errors produced by an audio backend.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AudioError {
    /// The configuration is invalid.
    #[error(transparent)]
    Config(#[from] AudioConfigError),
    /// The backend is unavailable.
    #[error("{}", tr_format!("audio backend unavailable: {error}", error = .0))]
    Unavailable(String),
    /// The requested device does not exist.
    #[error("{}", tr_format!("audio device not found: {device}", device = .0))]
    DeviceNotFound(String),
    /// The stream could not be started.
    #[error("{}", tr_format!("could not start audio stream: {error}", error = .0))]
    StreamStart(String),
    /// The input device does not record at the output's rate, and inputs are not
    /// resampled.
    #[error("{}", tr_format!("{device} does not record at {rate} Hz, the output's rate (inputs are not resampled)", device = device, rate = rate))]
    InputRate {
        /// The input device's name.
        device: String,
        /// The output's rate.
        rate: u32,
    },
    /// The input device does not have the channels chosen.
    #[error("{}", tr_format!("{device} has no input channel {channels}", device = device, channels = channels))]
    InputChannels {
        /// The input device's name.
        device: String,
        /// The channels chosen, as the user counts them ("3/4").
        channels: String,
    },
}

/// The longest device latency believed: a report past it is nonsense.
const MAX_BELIEVED_LATENCY: Duration = Duration::from_millis(500);

/// A device's latency as its callbacks report it (from the callback to the sound leaving,
/// or from the sound arriving to the callback), smoothed. Some backends report zero or
/// nonsense: those reports are ignored, and [`MeasuredLatency::get`] says `None`.
#[derive(Debug, Default)]
pub struct MeasuredLatency {
    nanos: AtomicU64,
}

impl MeasuredLatency {
    /// Takes one report, from the device's thread. Real-time safe.
    #[inline]
    pub(crate) fn note(&self, latency: Duration) {
        if latency.is_zero() || latency > MAX_BELIEVED_LATENCY {
            return;
        }
        let new = latency.as_nanos() as u64;
        let old = self.nanos.load(Ordering::Relaxed);
        let smoothed = if old == 0 {
            new
        } else {
            // A sixteenth of the way each report: steady through callback jitter.
            (old as i64 + (new as i64 - old as i64) / 16) as u64
        };
        self.nanos.store(smoothed.max(1), Ordering::Relaxed);
    }

    /// The latency reported, or `None` when the device reported none believable.
    #[must_use]
    pub fn get(&self) -> Option<Duration> {
        match self.nanos.load(Ordering::Relaxed) {
            0 => None,
            nanos => Some(Duration::from_nanos(nanos)),
        }
    }
}

/// A running output stream. Dropping it stops the audio.
pub struct RunningStream {
    /// The configuration the device accepted; it can differ from the one requested.
    pub config: AudioConfig,
    /// The device the stream plays on.
    pub device: AudioDeviceInfo,
    /// From the callback to the sound leaving the device, as the device reports it.
    pub latency: Arc<MeasuredLatency>,
    /// Keeps the backend's stream alive.
    pub(crate) _stream: Box<dyn std::any::Any>,
}

impl std::fmt::Debug for RunningStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningStream")
            .field("config", &self.config)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// A source of audio output devices.
pub trait AudioBackend {
    /// Lists available output devices.
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError>;

    /// Returns the default output device.
    fn default_device(&self) -> Result<AudioDeviceInfo, AudioError>;

    /// Starts an output stream on `device` (by id; the default when `None`).
    ///
    /// The device may not accept `config` as is: `make_callback` receives the configuration it
    /// did accept and returns the callback, so the engine is built at the right rate. The
    /// callback runs on the audio thread with interleaved `f32` samples and the channel count,
    /// and must be real-time safe. `on_event` runs when the device reports a
    /// dropout or goes away; it may run on the audio thread, so it must not block either.
    fn start<M, F, X>(
        &mut self,
        device: Option<&str>,
        config: AudioConfig,
        make_callback: M,
        on_event: X,
    ) -> Result<RunningStream, AudioError>
    where
        M: FnOnce(AudioConfig) -> F,
        F: FnMut(&mut [f32], usize) + Send + 'static,
        X: FnMut(StreamEvent) + Send + 'static;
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

    fn start<M, F, X>(
        &mut self,
        _device: Option<&str>,
        _config: AudioConfig,
        _make_callback: M,
        _on_event: X,
    ) -> Result<RunningStream, AudioError>
    where
        M: FnOnce(AudioConfig) -> F,
        F: FnMut(&mut [f32], usize) + Send + 'static,
        X: FnMut(StreamEvent) + Send + 'static,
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
    fn nonsense_latency_reports_are_ignored_and_believable_ones_smoothed() {
        let latency = MeasuredLatency::default();
        assert_eq!(latency.get(), None);
        latency.note(Duration::ZERO);
        latency.note(Duration::from_secs(3));
        assert_eq!(
            latency.get(),
            None,
            "zero and three seconds are not believed"
        );
        latency.note(Duration::from_millis(10));
        assert_eq!(latency.get(), Some(Duration::from_millis(10)));
        latency.note(Duration::from_millis(26));
        assert_eq!(
            latency.get(),
            Some(Duration::from_millis(11)),
            "a sixteenth of the way"
        );
    }

    #[test]
    fn null_backend_has_no_devices() {
        let backend = NullBackend;
        assert!(backend.devices().expect("devices").is_empty());
        assert!(backend.default_device().is_err());
    }
}
