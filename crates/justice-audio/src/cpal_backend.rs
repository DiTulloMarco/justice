//! Audio output through CPAL (ADR-0003). On Linux this is ALSA, which reaches PipeWire,
//! PulseAudio or JACK through their ALSA plugins.

use crate::config::{AudioConfig, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES};
use crate::device::{AudioBackend, AudioDeviceInfo, AudioError, RunningStream};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, StreamConfig, SupportedBufferSize};
use justice_core::SampleRate;

/// The CPAL backend, on the platform's default host.
pub struct CpalBackend {
    host: cpal::Host,
}

impl Default for CpalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for CpalBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpalBackend")
            .field("host", &self.host.id())
            .finish()
    }
}

impl CpalBackend {
    /// Opens the platform's default host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            host: cpal::default_host(),
        }
    }

    fn default_id(&self) -> Option<String> {
        self.host
            .default_output_device()
            .and_then(|device| device.id().ok())
            .map(|id| id.to_string())
    }

    fn info(&self, device: &cpal::Device, default: Option<&str>) -> Option<AudioDeviceInfo> {
        let id = device.id().ok()?.to_string();
        let name = device
            .description()
            .map_or_else(|_| id.clone(), |d| d.name().to_owned());
        let max_output_channels = device
            .supported_output_configs()
            .ok()?
            .map(|range| range.channels())
            .max()?;
        Some(AudioDeviceInfo {
            is_default: default == Some(id.as_str()),
            id,
            name,
            max_output_channels,
        })
    }

    fn find(&self, id: Option<&str>) -> Result<cpal::Device, AudioError> {
        let Some(id) = id else {
            return self
                .host
                .default_output_device()
                .ok_or_else(|| AudioError::Unavailable("no default output device".to_owned()));
        };
        self.host
            .output_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .find(|device| device.id().is_ok_and(|d| d.to_string() == id))
            .ok_or_else(|| AudioError::DeviceNotFound(id.to_owned()))
    }
}

impl AudioBackend for CpalBackend {
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError> {
        let default = self.default_id();
        Ok(self
            .host
            .output_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .filter_map(|device| self.info(&device, default.as_deref()))
            .collect())
    }

    fn default_device(&self) -> Result<AudioDeviceInfo, AudioError> {
        let device = self.find(None)?;
        let default = self.default_id();
        self.info(&device, default.as_deref())
            .ok_or_else(|| AudioError::Unavailable("default device has no outputs".to_owned()))
    }

    fn start<M, F, X>(
        &mut self,
        device: Option<&str>,
        request: AudioConfig,
        make_callback: M,
        mut on_xrun: X,
    ) -> Result<RunningStream, AudioError>
    where
        M: FnOnce(AudioConfig) -> F,
        F: FnMut(&mut [f32], usize) + Send + 'static,
        X: FnMut() + Send + 'static,
    {
        let handle = self.find(device)?;
        let default = self.default_id();
        let info = self
            .info(&handle, default.as_deref())
            .ok_or_else(|| AudioError::Unavailable("device has no outputs".to_owned()))?;

        // An f32 configuration with at least the requested channels, at the requested rate
        // when the device supports it, otherwise at the device's default rate.
        let ranges: Vec<_> = handle
            .supported_output_configs()
            .map_err(|e| AudioError::StreamStart(e.to_string()))?
            .filter(|range| range.sample_format() == SampleFormat::F32)
            .collect();
        let rate = request.sample_rate.get();
        let channels_ok =
            |range: &&cpal::SupportedStreamConfigRange| range.channels() >= request.channels.min(2);
        let (range, rate) = if let Some(range) = ranges
            .iter()
            .filter(channels_ok)
            .find(|range| (range.min_sample_rate()..=range.max_sample_rate()).contains(&rate))
        {
            (*range, rate)
        } else {
            let fallback = handle
                .default_output_config()
                .map_err(|e| AudioError::StreamStart(e.to_string()))?
                .sample_rate();
            let range = ranges
                .iter()
                .filter(channels_ok)
                .find(|range| {
                    (range.min_sample_rate()..=range.max_sample_rate()).contains(&fallback)
                })
                .copied()
                .ok_or_else(|| {
                    AudioError::StreamStart("no 32-bit float output configuration".to_owned())
                })?;
            (range, fallback)
        };
        let channels = range.channels().min(request.channels.max(2));
        let frames = match *range.buffer_size() {
            SupportedBufferSize::Range { min, max } => request
                .buffer_frames
                .clamp(min.max(MIN_BUFFER_FRAMES), max.min(MAX_BUFFER_FRAMES)),
            SupportedBufferSize::Unknown => request.buffer_frames,
        };
        let sample_rate =
            SampleRate::new(rate).map_err(|e| AudioError::StreamStart(e.to_string()))?;

        let config = StreamConfig {
            channels,
            sample_rate: rate,
            buffer_size: BufferSize::Fixed(frames),
        };
        let channel_count = usize::from(channels);
        let accepted = AudioConfig::new(sample_rate, frames, channels)?;
        let mut callback = make_callback(accepted);
        let stream = handle
            .build_output_stream(
                config,
                move |data: &mut [f32], _| callback(data, channel_count),
                move |_error| on_xrun(),
                None,
            )
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;
        stream
            .play()
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;

        Ok(RunningStream {
            config: accepted,
            device: info,
            _stream: Box::new(stream),
        })
    }
}
