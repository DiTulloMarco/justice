//! Live audio: the engine on an output device, chosen by the user's audio settings.

use justice_audio::{
    AudioBackend, AudioConfig, AudioDeviceInfo, AudioError, AudioSettings, CpalBackend,
    InputDeviceInfo, InputSettings, RunningInput, RunningStream, StreamEvent,
};
use justice_core::SampleRate;
use justice_engine::{EngineHandle, InputFeed, Telemetry};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Frames an input delivers at a time when its device does not say: PipeWire's usual
/// quantum. Monitoring lags by about this much.
const INPUT_BURST_GUESS: u32 = 1_024;

/// The engine and the device stream it plays on. Dropping it stops the audio.
pub struct LiveAudio {
    /// Control and telemetry for the engine.
    pub engine: EngineHandle,
    /// The device stream.
    pub stream: RunningStream,
    /// Set from the audio thread when the device goes away.
    lost: Arc<AtomicBool>,
    /// The input recorded from, when the user chose one and it opened. Its trouble never
    /// stops the output.
    pub input: Option<RunningInput>,
    /// Why the chosen input is not open (missing, wrong rate, would not start, went away).
    pub input_error: Option<AudioError>,
    /// Whether `input_error` was shown to the user already.
    pub input_error_shown: bool,
    /// How many of the input's channels the tracks' own inputs need open.
    wanted: u16,
    /// Looking for the chosen input while it is unplugged.
    pub(crate) input_watch: crate::audio_sheet::DeviceWatch,
}

impl LiveAudio {
    /// Starts the engine on the device the settings choose, with that device's remembered
    /// rate and buffer. The rate defaults to the project's; the device may run at another,
    /// and the engine follows it. With no device chosen it follows the system default.
    ///
    /// # Errors
    ///
    /// [`AudioError::DeviceNotFound`] when the chosen device is not connected: another one is
    /// never used in its place, so speakers do not start unexpectedly. Other errors when the
    /// device does not open.
    pub fn start(settings: &AudioSettings, project_rate: SampleRate) -> Result<Self, AudioError> {
        let mut backend = CpalBackend::new();
        Self::start_on(
            &mut backend,
            settings.device.as_deref(),
            settings,
            project_rate,
        )
    }

    /// Opens the input the settings choose, at the output's rate, after closing the one
    /// open; with none chosen it only closes. The output plays on whatever happens here.
    ///
    /// # Errors
    ///
    /// Returns why the input did not open; it is also kept in `input_error`.
    pub fn open_input(&mut self, settings: &InputSettings) -> Result<(), AudioError> {
        if self.input.take().is_some() {
            self.engine.set_input(None);
        }
        self.input_error = None;
        self.input_error_shown = false;
        let Some(id) = settings.device.as_deref() else {
            return Ok(());
        };
        let config = self.stream.config;
        let rate = config.sample_rate.get();
        match CpalBackend::new().start_input(
            id,
            rate,
            config.buffer_frames,
            settings.channels,
            self.wanted,
        ) {
            Ok(mut input) => {
                // Monitored tracks hear it: the engine reads its ring, lagging by one of its
                // bursts (the output's buffer when it took that size).
                if let Some(ring) = input.samples.take() {
                    let burst = input.buffer_frames.unwrap_or(INPUT_BURST_GUESS);
                    let feed = InputFeed::new(ring, usize::from(input.open), burst as usize);
                    let own = crate::track_input::of_settings(input.channels);
                    self.engine.set_input(Some(feed.hearing(own)));
                }
                self.input = Some(input);
                Ok(())
            }
            Err(error) => {
                self.input_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Opens the input again when the tracks' own inputs need more of its channels than are
    /// open, as far as the device has them.
    pub fn want_channels(&mut self, needed: u16, settings: &InputSettings) {
        self.wanted = needed;
        let more = |input: &RunningInput| needed.min(input.device.channels) > input.open;
        if self.input.as_ref().is_some_and(more) {
            // Its trouble is kept and told like that of any input that will not open.
            let _ = self.open_input(settings);
        }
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
        let mut audio = Self {
            engine,
            stream,
            lost,
            input: None,
            input_error: None,
            input_error_shown: false,
            wanted: 0,
            input_watch: crate::audio_sheet::DeviceWatch::default(),
        };
        // An input that will not open is reported later; the output plays regardless.
        let _ = audio.open_input(&settings.input);
        Ok(audio)
    }

    /// Closes the input after its device went away, and takes it from monitored tracks.
    pub fn close_lost_input(&mut self) -> Option<RunningInput> {
        let input = self.input.take_if(|input| input.is_lost())?;
        self.engine.set_input(None);
        Some(input)
    }

    /// Whether the chosen input is off only because it is not connected: worth looking for
    /// it again, unlike an input refused for its rate or channels.
    #[must_use]
    pub fn input_unplugged(&self) -> bool {
        self.input.is_none() && matches!(self.input_error, Some(AudioError::DeviceNotFound(_)))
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

/// The input devices Justice can record from, default first: those that record 32-bit
/// float at a common rate. Listing asks each what it supports; it records nothing.
///
/// # Errors
///
/// Returns an error if the audio system cannot be reached.
pub fn input_devices() -> Result<Vec<InputDeviceInfo>, AudioError> {
    CpalBackend::new().input_devices()
}

/// Whether input device `id` is connected; asks only for ids, so it opens nothing.
///
/// # Errors
///
/// Returns an error if the audio system cannot be reached.
pub fn has_input(id: &str) -> Result<bool, AudioError> {
    CpalBackend::new().has_input(id)
}
