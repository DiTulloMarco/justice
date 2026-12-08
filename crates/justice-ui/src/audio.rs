//! Live audio: the engine on an output device.

use justice_audio::{
    AudioBackend, AudioConfig, AudioError, CpalBackend, LatencyPreset, RunningStream,
};
use justice_core::SampleRate;
use justice_engine::{EngineHandle, Telemetry};
use std::sync::Arc;

/// The engine and the device stream it plays on. Dropping it stops the audio.
pub struct LiveAudio {
    /// Control and telemetry for the engine.
    pub engine: EngineHandle,
    /// The device stream.
    pub stream: RunningStream,
}

impl LiveAudio {
    /// Starts the engine on the default output device, at `sample_rate` when the device
    /// supports it (otherwise at the device's rate), with the balanced latency preset.
    ///
    /// # Errors
    ///
    /// Returns an error if there is no usable output device.
    pub fn start(sample_rate: SampleRate) -> Result<Self, AudioError> {
        let mut backend = CpalBackend::new();
        let request = AudioConfig::from_preset(sample_rate, LatencyPreset::Balanced, 2)?;
        let telemetry = Arc::new(Telemetry::default());
        let xruns = telemetry.clone();
        let mut engine = None;
        let stream = backend.start(
            None,
            request,
            |accepted| {
                let (handle, mut player) =
                    EngineHandle::with_telemetry(accepted.sample_rate, telemetry);
                engine = Some(handle);
                move |out: &mut [f32], channels| player.process(out, channels)
            },
            move || xruns.report_xrun(),
        )?;
        let engine =
            engine.ok_or_else(|| AudioError::StreamStart("engine not built".to_owned()))?;
        Ok(Self { engine, stream })
    }
}
