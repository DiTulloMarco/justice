//! Live audio: the engine on an output device, chosen by the user's audio settings.

use justice_audio::{
    AudioBackend, AudioConfig, AudioDeviceInfo, AudioError, AudioSettings, CpalBackend,
    RunningStream, StreamEvent,
};
use justice_core::SampleRate;
use justice_engine::{EngineHandle, Telemetry};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// The engine and the device stream it plays on. Dropping it stops the audio.
pub struct LiveAudio {
    /// Control and telemetry for the engine.
    pub engine: EngineHandle,
    /// The device stream.
    pub stream: RunningStream,
    /// Set from the audio thread when the device goes away.
    lost: Arc<AtomicBool>,
}

/// A started engine, and whether it is not on the device the settings asked for.
pub struct Started {
    /// The running engine.
    pub audio: LiveAudio,
    /// The chosen device's id when it was missing and the default device was used instead.
    pub missing: Option<String>,
}

impl LiveAudio {
    /// Starts the engine on the device the settings choose, with that device's remembered
    /// rate and buffer. The rate defaults to the project's; the device may run at another,
    /// and the engine follows it. A chosen device that is missing falls back to the default.
    ///
    /// # Errors
    ///
    /// Returns an error if there is no usable output device.
    pub fn start(
        settings: &AudioSettings,
        project_rate: SampleRate,
    ) -> Result<Started, AudioError> {
        let mut backend = CpalBackend::new();
        if let Some(id) = settings.device.as_deref() {
            match Self::start_on(&mut backend, Some(id), settings, project_rate) {
                Ok(audio) => {
                    return Ok(Started {
                        audio,
                        missing: None,
                    });
                }
                Err(AudioError::DeviceNotFound(_)) => {
                    let audio = Self::start_on(&mut backend, None, settings, project_rate)?;
                    return Ok(Started {
                        audio,
                        missing: Some(id.to_owned()),
                    });
                }
                Err(error) => return Err(error),
            }
        }
        let audio = Self::start_on(&mut backend, None, settings, project_rate)?;
        Ok(Started {
            audio,
            missing: None,
        })
    }

    fn start_on(
        backend: &mut CpalBackend,
        device: Option<&str>,
        settings: &AudioSettings,
        project_rate: SampleRate,
    ) -> Result<Self, AudioError> {
        let id = match device {
            Some(id) => id.to_owned(),
            None => backend.default_device()?.id,
        };
        let remembered = settings.for_device(&id);
        let rate = remembered
            .sample_rate
            .and_then(|hz| SampleRate::new(hz).ok())
            .unwrap_or(project_rate);
        let request = AudioConfig::new(rate, remembered.buffer_frames, 2)?;
        let telemetry = Arc::new(Telemetry::default());
        let events = telemetry.clone();
        let lost = Arc::new(AtomicBool::new(false));
        let lost_flag = lost.clone();
        let mut engine = None;
        let stream = backend.start(
            Some(&id),
            request,
            |accepted| {
                let (handle, mut player) =
                    EngineHandle::with_telemetry(accepted.sample_rate, telemetry);
                engine = Some(handle);
                move |out: &mut [f32], channels| player.process(out, channels)
            },
            move |event| match event {
                StreamEvent::Xrun => events.report_xrun(),
                StreamEvent::DeviceLost => lost_flag.store(true, Ordering::Release),
            },
        )?;
        let engine =
            engine.ok_or_else(|| AudioError::StreamStart("engine not built".to_owned()))?;
        Ok(Self {
            engine,
            stream,
            lost,
        })
    }

    /// Whether the device went away; the stream no longer plays.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }
}

/// The output devices Justice can play on, default first: those that take 32-bit float
/// stereo at a common rate. ALSA also lists raw `hw:` and surround devices that do not, and
/// `null`, which discards everything.
///
/// # Errors
///
/// Returns an error if the audio system cannot be reached.
pub fn devices() -> Result<Vec<AudioDeviceInfo>, AudioError> {
    let mut devices: Vec<_> = CpalBackend::new()
        .devices()?
        .into_iter()
        .filter(|device| !device.sample_rates.is_empty() && device.id != "alsa:null")
        .collect();
    devices.sort_by_key(|device| !device.is_default);
    Ok(devices)
}
