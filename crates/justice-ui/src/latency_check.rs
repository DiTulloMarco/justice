//! Measure latency: plays a few chirps on the output and finds them in the input, to learn
//! the devices' round trip for this setup (output, input, buffer, rate) once, by loopback.
//! Takes recorded on a measured setup are placed with exactly that (and the input's
//! offset); see [`crate::recording`].

use crate::app::Workspace;
use gpui::Context;
use justice_audio::MeasuredRoundTrip;
use justice_engine::loopback::{self, RoundTrip};
use justice_i18n::{tr, tr_format};
use std::time::{Duration, Instant};

/// How long past the signal's length a measurement waits for the input before giving up.
const GRACE: Duration = Duration::from_secs(2);
/// The most the chirps may disagree by, seconds, for the measurement to be trusted.
const TOLERANCE_SECONDS: f64 = 0.001;

/// A measurement under way.
pub(crate) struct Measuring {
    ring: rtrb::Consumer<f32>,
    recorded: Vec<f32>,
    frames: usize,
    rate: u32,
    started: Instant,
    /// The setup measured, its round trip still unknown.
    setup: MeasuredRoundTrip,
}

impl Workspace {
    /// The round trip measured for the devices running now, seconds, if there is one.
    pub(crate) fn measured_round_trip(&self) -> Option<f64> {
        let audio = self.transport.audio()?;
        let input = audio.input.as_ref()?;
        self.audio_settings
            .input
            .measured_ms(
                &audio.stream.device.id,
                &input.device.id,
                audio.stream.config.buffer_frames,
                audio.stream.config.sample_rate.get(),
            )
            .map(|ms| f64::from(ms) / 1_000.0)
    }

    /// Whether a measurement is under way.
    pub(crate) fn is_measuring(&self) -> bool {
        self.measuring.is_some()
    }

    /// Measure latency: plays the chirps and records the input. Not while playing or
    /// recording.
    pub(crate) fn measure_latency(&mut self, cx: &mut Context<'_, Self>) {
        if self.measuring.is_some() {
            return;
        }
        if self.transport.is_playing() || self.take.is_some() {
            self.notify_user(tr("Stop playback to measure the latency."), cx);
            return;
        }
        let Some(audio) = self.transport.audio_mut() else {
            self.notify_user(tr("No audio output to measure."), cx);
            return;
        };
        let Some(input) = audio.input.as_ref() else {
            self.notify_user(tr("Choose an input to measure the latency."), cx);
            return;
        };
        let rate = audio.stream.config.sample_rate.get();
        let setup = MeasuredRoundTrip {
            output: audio.stream.device.id.clone(),
            input: input.device.id.clone(),
            buffer_frames: audio.stream.config.buffer_frames,
            sample_rate: rate,
            ms: 0.0,
        };
        let frames = loopback::recording_frames(rate);
        let (producer, ring) = rtrb::RingBuffer::new(frames + rate as usize);
        audio.engine.measure(Some(justice_engine::Measurer::new(
            loopback::signal(rate),
            producer,
        )));
        self.measuring = Some(Measuring {
            ring,
            recorded: Vec::with_capacity(frames),
            frames,
            rate,
            started: Instant::now(),
            setup,
        });
        cx.notify();
    }

    /// From the periodic audio poll: gathers what the input recorded, and once it is all
    /// there finds the chirps in the background and saves the round trip.
    pub(crate) fn poll_measurement(&mut self, cx: &mut Context<'_, Self>) {
        // Playback started, or the devices changed under it: stop cleanly.
        let setup_now = self.transport.audio().and_then(|audio| {
            let input = audio.input.as_ref()?;
            Some((
                audio.stream.device.id.clone(),
                input.device.id.clone(),
                audio.stream.config.buffer_frames,
                audio.stream.config.sample_rate.get(),
            ))
        });
        let Some(measuring) = self.measuring.as_mut() else {
            return;
        };
        let setup = &measuring.setup;
        let same = setup_now
            .as_ref()
            .is_some_and(|(output, input, buffer, rate)| {
                (output, input, *buffer, *rate)
                    == (
                        &setup.output,
                        &setup.input,
                        setup.buffer_frames,
                        setup.sample_rate,
                    )
            });
        let interrupted = if !same || measuring.ring.is_abandoned() {
            Some(tr(
                "Measuring stopped: the audio devices changed. Measure again.",
            ))
        } else if self.transport.is_playing() || self.take.is_some() {
            Some(tr("Measuring stopped: playback started."))
        } else {
            None
        };
        if let Some(message) = interrupted {
            self.measuring = None;
            if let Some(audio) = self.transport.audio_mut() {
                audio.engine.measure(None);
            }
            self.notify_user(message, cx);
            return;
        }
        while let Ok(chunk) = measuring.ring.read_chunk(measuring.ring.slots()) {
            let (first, second) = chunk.as_slices();
            measuring.recorded.extend_from_slice(first);
            measuring.recorded.extend_from_slice(second);
            chunk.commit_all();
            if measuring.ring.is_empty() {
                break;
            }
        }
        let done = measuring.recorded.len() >= measuring.frames;
        let waited = Duration::from_secs_f64(measuring.frames as f64 / f64::from(measuring.rate));
        if !done && measuring.started.elapsed() < waited + GRACE {
            return;
        }
        let Some(measuring) = self.measuring.take() else {
            return;
        };
        let lag = self
            .transport
            .audio()
            .map_or(0.0, |audio| audio.engine.telemetry().measure_lag());
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.measure(None);
        }
        cx.notify();
        if !done {
            self.notify_user_for(
                tr("No input arrived while measuring: check the input in Settings → Audio."),
                Duration::from_secs(6),
                cx,
            );
            return;
        }
        let Measuring {
            recorded,
            rate,
            setup,
            ..
        } = measuring;
        let finding = cx.background_executor().spawn(async move {
            let found = loopback::find_chirps(&recorded, rate);
            loopback::round_trip(&found, TOLERANCE_SECONDS * f64::from(rate))
        });
        cx.spawn(async move |this, cx| {
            let result = finding.await;
            this.update(cx, |this, cx| this.measured(result, lag, setup, cx))
                .ok();
        })
        .detach();
    }

    /// Saves what a measurement found, or says why it could not be trusted.
    fn measured(
        &mut self,
        result: RoundTrip,
        lag: f64,
        mut setup: MeasuredRoundTrip,
        cx: &mut Context<'_, Self>,
    ) {
        let rate = f64::from(setup.sample_rate.max(1));
        let message = match result {
            RoundTrip::Found { frames, spread } if frames >= lag => {
                setup.ms = ((frames - lag) / rate * 1_000.0) as f32;
                let ms = setup.ms;
                self.audio_settings.input.set_measured(setup);
                if let Err(error) = self.audio_settings.save() {
                    self.notify_user(
                        tr_format!("Audio settings not saved: {error}", error = error),
                        cx,
                    );
                }
                tr_format!(
                    "Round trip measured by loopback: {ms} ms ({count} chirps within {spread} ms). \
                     Takes on this setup are placed with it.",
                    ms = format!("{ms:.1}"),
                    count = loopback::CHIRPS,
                    spread = format!("{:.2}", spread / rate * 1_000.0)
                )
            }
            RoundTrip::Found { .. } => tr(
                "The measurement is unreliable: connect the output to the input with a cable, \
                 or hold the microphone to a speaker, and measure again.",
            )
            .to_owned(),
            RoundTrip::Unreliable { spread } => tr_format!(
                "The measurement is unreliable (the chirps came back {spread} ms apart): \
                 connect the output to the input with a cable, or hold the microphone to a \
                 speaker, and measure again.",
                spread = format!("{:.1}", spread / rate * 1_000.0)
            ),
            RoundTrip::NotHeard => tr(
                "The chirps were not heard back: connect the output to the input, turn the \
                 input up, and measure again.",
            )
            .to_owned(),
        };
        self.notify_user_for(message, Duration::from_secs(8), cx);
        cx.notify();
    }
}
