//! Audio output through CPAL. On Linux this is ALSA, which reaches PipeWire,
//! PulseAudio or JACK through their ALSA plugins.

use crate::config::{AudioConfig, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES};
use crate::device::{
    AudioBackend, AudioDeviceInfo, AudioError, MeasuredLatency, RunningStream, StreamEvent,
};
use crate::input::{INPUT_RING_SECONDS, InputDeviceInfo, InputLevel, RunningInput};
use crate::settings::InputChannels;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, SampleFormat, StreamConfig, SupportedBufferSize};
use justice_core::SampleRate;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Prefix of the ids of devices on PipeWire.
const PIPEWIRE: &str = "pipewire:";

/// Whether the id is one of PipeWire's stand-ins for "whatever the default is"
/// (`output_default`, `sink_default`). Playing on one follows the system's default output.
fn is_pipewire_default(id: &str) -> bool {
    id.strip_prefix(PIPEWIRE)
        .is_some_and(|node| node.ends_with("_default"))
}

/// Whether a device belongs in a list of outputs to choose from. Under PipeWire, cpal also
/// lists the default stand-ins (the "System default" choice covers them) and other apps'
/// playback streams, which are output-only; real sinks are listed as duplex.
fn is_choosable(id: &str, device: &cpal::Device) -> bool {
    !id.starts_with(PIPEWIRE) || (!is_pipewire_default(id) && device.supports_input())
}

/// Sample rates offered in the settings, when the device supports them.
pub const COMMON_SAMPLE_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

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
        let name = if is_pipewire_default(&id) {
            "System output".to_owned()
        } else {
            device
                .description()
                .map_or_else(|_| id.clone(), |d| d.name().to_owned())
        };
        let ranges: Vec<_> = device.supported_output_configs().ok()?.collect();
        let max_output_channels = ranges.iter().map(|range| range.channels()).max()?;
        let usable: Vec<_> = ranges
            .iter()
            .filter(|range| range.sample_format() == SampleFormat::F32 && range.channels() >= 2)
            .collect();
        let sample_rates = COMMON_SAMPLE_RATES
            .into_iter()
            .filter(|rate| {
                usable
                    .iter()
                    .any(|range| (range.min_sample_rate()..=range.max_sample_rate()).contains(rate))
            })
            .collect();
        let buffer_range = usable.iter().find_map(|range| match *range.buffer_size() {
            SupportedBufferSize::Range { min, max } => {
                Some((min.max(MIN_BUFFER_FRAMES), max.min(MAX_BUFFER_FRAMES)))
            }
            SupportedBufferSize::Unknown => None,
        });
        Some(AudioDeviceInfo {
            is_default: default == Some(id.as_str()),
            id,
            name,
            max_output_channels,
            sample_rates,
            buffer_range,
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

/// Whether a device belongs in a list of inputs to choose from, by its id. Under PipeWire,
/// cpal also lists the default stand-ins: only the input's is kept (as "System input").
fn is_choosable_input(id: &str) -> bool {
    !id.starts_with(PIPEWIRE) || !is_pipewire_default(id) || id.ends_with("input_default")
}

/// Whether a PipeWire input, by what cpal tells of it, is a device to record from. cpal
/// does not pass on a node's media class, so it is told from what it does pass on:
/// - outputs are listed as inputs too (recording what plays on them): left out, since
///   they share their names with the microphones of the same card;
/// - other programs' capture streams, Justice's own included, are listed as inputs: they
///   carry no description (cpal names them "unknown"), which every device has.
fn is_pipewire_recording_device(id: &str, device: &cpal::Device) -> bool {
    if !id.starts_with(PIPEWIRE) || is_pipewire_default(id) {
        return true;
    }
    let named = device
        .description()
        .is_ok_and(|description| description.name() != "unknown");
    named && !device.supports_output()
}

impl CpalBackend {
    fn default_input_id(&self) -> Option<String> {
        self.host
            .default_input_device()
            .and_then(|device| device.id().ok())
            .map(|id| id.to_string())
    }

    fn input_info(&self, device: &cpal::Device, default: Option<&str>) -> Option<InputDeviceInfo> {
        let id = device.id().ok()?.to_string();
        let name = if is_pipewire_default(&id) {
            "System input".to_owned()
        } else {
            device
                .description()
                .map_or_else(|_| id.clone(), |d| d.name().to_owned())
        };
        let ranges: Vec<_> = device
            .supported_input_configs()
            .ok()?
            .filter(|range| range.sample_format() == SampleFormat::F32)
            .collect();
        let channels = ranges.iter().map(|range| range.channels()).max()?;
        let sample_rates = COMMON_SAMPLE_RATES
            .into_iter()
            .filter(|rate| {
                ranges
                    .iter()
                    .any(|range| (range.min_sample_rate()..=range.max_sample_rate()).contains(rate))
            })
            .collect();
        Some(InputDeviceInfo {
            is_default: default == Some(id.as_str()),
            id,
            name,
            channels,
            sample_rates,
        })
    }

    /// Lists the input devices that record 32-bit float at a common rate, default first.
    ///
    /// # Errors
    ///
    /// Returns an error if the audio system cannot be reached.
    pub fn input_devices(&self) -> Result<Vec<InputDeviceInfo>, AudioError> {
        let default = self.default_input_id();
        let mut devices: Vec<_> = self
            .host
            .input_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .filter(|device| {
                device.id().is_ok_and(|id| {
                    let id = id.to_string();
                    is_choosable_input(&id) && is_pipewire_recording_device(&id, device)
                })
            })
            .filter_map(|device| self.input_info(&device, default.as_deref()))
            .filter(|device| !device.sample_rates.is_empty() && device.id != "alsa:null")
            .collect();
        devices.sort_by_key(|device| !device.is_default);
        Ok(devices)
    }

    /// The ids of every input device, sorted, asking for nothing else (not what each
    /// supports, which opens them): cheap enough to ask every couple of seconds, to notice
    /// a device coming or going.
    ///
    /// # Errors
    ///
    /// Returns an error if the audio system cannot be reached.
    pub fn input_ids(&self) -> Result<Vec<String>, AudioError> {
        let mut ids: Vec<String> = self
            .host
            .input_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .filter_map(|device| device.id().ok().map(|id| id.to_string()))
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// Whether input device `id` is there, asking only for the devices' ids.
    ///
    /// # Errors
    ///
    /// Returns an error if the audio system cannot be reached.
    pub fn has_input(&self, id: &str) -> Result<bool, AudioError> {
        Ok(self
            .host
            .input_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .any(|device| device.id().is_ok_and(|d| d.to_string() == id)))
    }

    /// Opens input device `id` at `rate` (the output's), in blocks of `buffer_frames` (the
    /// output's) when it takes that size, its first channels into a ring: as many as
    /// `channels` and the tracks (`wanted`) need.
    ///
    /// # Errors
    ///
    /// [`AudioError::DeviceNotFound`] when it is not there, [`AudioError::InputRate`] when
    /// it cannot record at `rate`, [`AudioError::InputChannels`] when it lacks the channels,
    /// and [`AudioError::StreamStart`] when it will not open.
    pub fn start_input(
        &mut self,
        id: &str,
        rate: u32,
        buffer_frames: u32,
        channels: InputChannels,
        wanted: u16,
    ) -> Result<RunningInput, AudioError> {
        let handle = self
            .host
            .input_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .find(|device| device.id().is_ok_and(|d| d.to_string() == id))
            .ok_or_else(|| AudioError::DeviceNotFound(id.to_owned()))?;
        let default = self.default_input_id();
        let info = self
            .input_info(&handle, default.as_deref())
            .ok_or_else(|| AudioError::StreamStart("it records no 32-bit float".to_owned()))?;
        if !channels.fits(info.channels) {
            return Err(AudioError::InputChannels {
                device: info.name,
                channels: channels.label(),
            });
        }
        // What the tracks want beyond it is silent where the device ends.
        let needed = (channels.first() + channels.width() as u16).max(wanted.min(info.channels));
        let ranges: Vec<_> = handle
            .supported_input_configs()
            .map_err(|e| AudioError::StreamStart(e.to_string()))?
            .filter(|range| {
                range.sample_format() == SampleFormat::F32 && range.channels() >= needed
            })
            .collect();
        // The fewest channels that hold the chosen ones, at the output's rate.
        let range = ranges
            .iter()
            .filter(|range| (range.min_sample_rate()..=range.max_sample_rate()).contains(&rate))
            .min_by_key(|range| range.channels())
            .ok_or_else(|| AudioError::InputRate {
                device: info.name.clone(),
                rate,
            })?;
        let device_channels = range.channels();
        // The output's buffer keeps monitoring's lag low; a device that will not say what
        // it takes keeps its own.
        let buffer = match *range.buffer_size() {
            SupportedBufferSize::Range { min, max } => {
                Some(buffer_frames.clamp(min.max(MIN_BUFFER_FRAMES), max.min(MAX_BUFFER_FRAMES)))
            }
            SupportedBufferSize::Unknown => None,
        };
        let config = StreamConfig {
            channels: device_channels,
            sample_rate: rate,
            buffer_size: buffer.map_or(BufferSize::Default, BufferSize::Fixed),
        };
        let capacity = (rate * INPUT_RING_SECONDS) as usize * usize::from(needed);
        let (mut producer, consumer) = rtrb::RingBuffer::new(capacity);
        let level = Arc::new(InputLevel::default());
        let lost = Arc::new(AtomicBool::new(false));
        let (callback_level, error_lost) = (level.clone(), lost.clone());
        let latency = Arc::new(MeasuredLatency::default());
        let reported = latency.clone();
        let stream = handle
            .build_input_stream(
                config,
                move |data: &[f32], info: &cpal::InputCallbackInfo| {
                    let at = info.timestamp();
                    reported.note(at.callback.duration_since(at.capture));
                    crate::input::deliver(
                        data,
                        usize::from(device_channels),
                        channels,
                        usize::from(needed),
                        &mut producer,
                        &callback_level,
                    );
                },
                move |error: cpal::Error| {
                    if matches!(
                        error.kind(),
                        ErrorKind::DeviceNotAvailable
                            | ErrorKind::StreamInvalidated
                            | ErrorKind::HostUnavailable
                    ) {
                        error_lost.store(true, Ordering::Release);
                    }
                },
                None,
            )
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;
        stream
            .play()
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;
        Ok(RunningInput {
            device: info,
            channels,
            open: needed,
            sample_rate: rate,
            buffer_frames: buffer,
            latency,
            samples: Some(consumer),
            level,
            lost,
            _stream: Box::new(stream),
        })
    }
}

impl AudioBackend for CpalBackend {
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError> {
        let default = self.default_id();
        Ok(self
            .host
            .output_devices()
            .map_err(|e| AudioError::Unavailable(e.to_string()))?
            .filter(|device| {
                device
                    .id()
                    .is_ok_and(|id| is_choosable(&id.to_string(), device))
            })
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
        mut on_event: X,
    ) -> Result<RunningStream, AudioError>
    where
        M: FnOnce(AudioConfig) -> F,
        F: FnMut(&mut [f32], usize) + Send + 'static,
        X: FnMut(StreamEvent) + Send + 'static,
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
        #[cfg(target_os = "linux")]
        crate::rt_guard::install(frames, rate);
        let latency = Arc::new(MeasuredLatency::default());
        let reported = latency.clone();
        let stream = handle
            .build_output_stream(
                config,
                move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    #[cfg(target_os = "linux")]
                    crate::rt_guard::enter();
                    let at = info.timestamp();
                    reported.note(at.playback.duration_since(at.callback));
                    callback(data, channel_count);
                },
                move |error: cpal::Error| match error.kind() {
                    // The stream was moved to the new default device and keeps playing.
                    ErrorKind::DeviceChanged => {}
                    ErrorKind::DeviceNotAvailable
                    | ErrorKind::StreamInvalidated
                    | ErrorKind::HostUnavailable => on_event(StreamEvent::DeviceLost),
                    _ => on_event(StreamEvent::Xrun),
                },
                None,
            )
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;
        stream
            .play()
            .map_err(|e| AudioError::StreamStart(e.to_string()))?;

        Ok(RunningStream {
            config: accepted,
            device: info,
            latency,
            _stream: Box::new(stream),
        })
    }
}
