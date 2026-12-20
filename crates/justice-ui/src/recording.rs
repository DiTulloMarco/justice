//! Recording: the record button captures the audio input into a new audio clip on every
//! armed audio track.
//!
//! The audio thread copies the input, block by block while playing, into a ring
//! ([`justice_engine::Recorder`]); a writer thread empties it into a WAV file (32-bit
//! float, the output's rate) and flushes its header every second, so a crash leaves a
//! playable file. When the take ends, the file is read back and placed where the take was
//! heard: the engine's playhead at its first block, less the time the sound took to reach
//! the speakers and to come back through the input (measured when the devices report it,
//! else estimated from their buffers), plus the input's recording offset.
//!
//! Takes go into the project's `samples/recordings/` folder, or, for a project with no
//! folder yet, into Justice's recordings folder (linked by absolute path, copied into the
//! project by Save As). Justice never deletes a recording.

use crate::app::Workspace;
use crate::arrangement::BoundsCell;
use crate::theme::{self, Theme};
use crate::waveform::Peaks;
use gpui::{Bounds, ContentMask, Context, Rgba, Window, canvas, point, prelude::*, px, size};
use justice_core::{AudioClip, Clip, ClipId, Coalesce, TrackId, TrackKind, arrange};
use std::collections::BTreeSet;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Seconds of input the ring between the audio thread and the writer holds.
const RING_SECONDS: usize = 10;
/// How often the writer empties the ring.
const WRITE_INTERVAL: Duration = Duration::from_millis(20);
/// How often the writer brings the file's header up to date.
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
/// How long the writer waits for the audio thread to let go of a take that was ended.
const LET_GO_TIMEOUT: Duration = Duration::from_secs(2);
/// Frames an input delivers at a time when it does not say (PipeWire's usual quantum).
const INPUT_BURST_GUESS: f64 = 1_024.0;

/// A take being recorded.
pub(crate) struct Take {
    /// The armed tracks it records onto.
    tracks: Vec<TrackId>,
    /// The file, and the path the clips store for it.
    path: PathBuf,
    source: String,
    /// The clips' name.
    name: String,
    /// The writer thread: the frames it wrote, or why it stopped.
    writer: Option<JoinHandle<Result<u64, String>>>,
    /// Tells the writer the take is over (it also sees the audio thread let go).
    stop: Arc<AtomicBool>,
    /// Ended: waiting for the writer.
    ending: bool,
}

/// Where a finished take lands, and what is known about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Landing {
    /// Seconds from the song's start to the take's first sample; negative when the take
    /// began before the song (its start is then cut).
    pub start_seconds: f64,
    /// Whether a device latency was estimated rather than reported.
    pub estimated: bool,
}

/// What the engine and devices tell of a take, in frames at the output's `rate`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Timing {
    pub rate: f64,
    /// The playhead at the take's first block.
    pub record_start: f64,
    /// How long the input waited in the engine before being recorded.
    pub input_lag: f64,
    /// From rendering to leaving for the output device (plug-in compensation, limiter).
    pub output_delay: f64,
    /// The devices' own latencies, seconds, when they reported them.
    pub output_latency: Option<f64>,
    pub input_latency: Option<f64>,
    /// Their buffers, frames: the estimate when they did not.
    pub output_buffer: f64,
    pub input_buffer: Option<f64>,
    /// The input's recording offset, ms.
    pub offset_ms: f64,
}

/// Where a take lands: when the user heard the playhead it was recorded against. The sound
/// left the engine `output_delay` after being rendered and took the output's latency to be
/// heard; what the user played took the input's latency to arrive and waited `input_lag`
/// to be recorded.
pub(crate) fn landing(timing: &Timing) -> Landing {
    let rate = timing.rate.max(1.0);
    let output = timing.output_latency.unwrap_or(timing.output_buffer / rate);
    let input = timing
        .input_latency
        .unwrap_or(timing.input_buffer.unwrap_or(INPUT_BURST_GUESS) / rate);
    let frames = timing.record_start - timing.input_lag - timing.output_delay;
    Landing {
        start_seconds: frames / rate - output - input + timing.offset_ms / 1_000.0,
        estimated: timing.output_latency.is_none() || timing.input_latency.is_none(),
    }
}

/// Justice's own recordings folder, for projects with no folder: `$XDG_DATA_HOME/justice/
/// recordings`, else `~/.local/share/justice/recordings`.
pub(crate) fn recordings_dir() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    Some(data.join("justice").join("recordings"))
}

/// A file name for a take on `track` in `folder` that no file has: "Voice take 3.wav".
/// Characters a file name cannot hold become spaces.
fn take_name(folder: &Path, track: &str) -> String {
    let stem: String = track
        .chars()
        .map(|c| {
            if c == '/' || c == '\0' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim();
    let stem = if stem.is_empty() { "Take" } else { stem };
    (1..)
        .map(|n| format!("{stem} take {n}"))
        .find(|name| !folder.join(format!("{name}.wav")).exists())
        .unwrap_or_else(|| stem.to_owned())
}

/// Empties `ring` into `wav` until the audio thread lets go of the take (or, once `stop`
/// is set, at most [`LET_GO_TIMEOUT`] later). Returns the frames written.
fn write_take(
    mut ring: rtrb::Consumer<f32>,
    mut wav: hound::WavWriter<BufWriter<std::fs::File>>,
    stop: &AtomicBool,
    width: usize,
) -> Result<u64, String> {
    let mut samples = 0_u64;
    let mut flushed = Instant::now();
    let mut stopped: Option<Instant> = None;
    loop {
        let waiting = ring.slots();
        if waiting > 0
            && let Ok(chunk) = ring.read_chunk(waiting)
        {
            let (first, second) = chunk.as_slices();
            for &sample in first.iter().chain(second) {
                wav.write_sample(sample)
                    .map_err(|error| error.to_string())?;
            }
            chunk.commit_all();
            samples += waiting as u64;
        }
        if ring.is_abandoned() && ring.is_empty() {
            break;
        }
        if stop.load(Ordering::Acquire)
            && stopped.get_or_insert_with(Instant::now).elapsed() > LET_GO_TIMEOUT
        {
            break;
        }
        if flushed.elapsed() >= FLUSH_INTERVAL {
            wav.flush().map_err(|error| error.to_string())?;
            flushed = Instant::now();
        }
        std::thread::sleep(WRITE_INTERVAL);
    }
    wav.finalize().map_err(|error| error.to_string())?;
    Ok(samples / width.max(1) as u64)
}

impl Workspace {
    /// The record button: starts a take on the armed tracks (starting playback when
    /// stopped), or ends the one recording, playback carrying on.
    pub(crate) fn toggle_recording(&mut self, cx: &mut Context<'_, Self>) {
        if self.take.is_some() {
            self.end_take(cx);
            return;
        }
        let armed: Vec<(TrackId, String)> = self
            .project
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio && track.armed)
            .map(|track| (track.id, track.name.clone()))
            .collect();
        let Some(first) = armed.first() else {
            self.notify_user("Arm an audio track (●) to record on it.", cx);
            return;
        };
        let Some(audio) = self.transport.audio() else {
            self.notify_user("No audio output, so nothing can be recorded.", cx);
            return;
        };
        let Some(input) = audio.input.as_ref() else {
            self.notify_user("Choose an input in Audio settings (Ctrl+,) to record.", cx);
            return;
        };
        let width = input.channels.width();
        let rate = audio.stream.config.sample_rate.get();
        let (folder, in_project) = match &self.store {
            Some(store) => (store.root().join("samples").join("recordings"), true),
            None => match recordings_dir() {
                Some(folder) => (folder, false),
                None => {
                    self.notify_user("No folder to record into (no home folder).", cx);
                    return;
                }
            },
        };
        if let Err(error) = std::fs::create_dir_all(&folder) {
            self.notify_user(format!("Could not record: {error}"), cx);
            return;
        }
        let name = take_name(&folder, &first.1);
        let path = folder.join(format!("{name}.wav"));
        let source = if in_project {
            format!("samples/recordings/{name}.wav")
        } else {
            path.display().to_string()
        };
        let spec = hound::WavSpec {
            channels: width as u16,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let wav = match hound::WavWriter::create(&path, spec) {
            Ok(wav) => wav,
            Err(error) => {
                self.notify_user(
                    format!("Could not record into {}: {error}", path.display()),
                    cx,
                );
                return;
            }
        };
        let (producer, consumer) = rtrb::RingBuffer::new(rate as usize * RING_SECONDS * width);
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer = std::thread::Builder::new()
            .name("justice-recorder".to_owned())
            .spawn(move || write_take(consumer, wav, &writer_stop, width));
        let writer = match writer {
            Ok(writer) => writer,
            Err(error) => {
                self.notify_user(format!("Could not record: {error}"), cx);
                return;
            }
        };
        if let Some(audio) = self.transport.audio_mut() {
            audio
                .engine
                .record(Some(justice_engine::Recorder::new(producer, width)));
        }
        self.take = Some(Take {
            tracks: armed.iter().map(|(id, _)| *id).collect(),
            path,
            source,
            name,
            writer: Some(writer),
            stop,
            ending: false,
        });
        self.record_armed = true;
        if !self.transport.is_playing() {
            self.toggle_playback();
        }
        cx.notify();
    }

    /// Ends the take: the audio thread lets go of it, and the writer finishes the file.
    fn end_take(&mut self, cx: &mut Context<'_, Self>) {
        let Some(take) = self.take.as_mut() else {
            return;
        };
        if take.ending {
            return;
        }
        take.ending = true;
        take.stop.store(true, Ordering::Release);
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.record(None);
        }
        self.record_armed = false;
        cx.notify();
    }

    /// From the periodic audio poll: ends the take when playback stopped, and places it
    /// once its file is written.
    pub(crate) fn poll_recording(&mut self, cx: &mut Context<'_, Self>) {
        let Some(take) = self.take.as_ref() else {
            return;
        };
        if !take.ending && !self.transport.is_playing() {
            self.end_take(cx);
        }
        if let Some(audio) = self.transport.audio_mut() {
            // The ended recorder comes back here; freeing it lets the writer finish.
            audio.engine.collect_garbage();
        }
        let finished = self
            .take
            .as_ref()
            .and_then(|take| take.writer.as_ref())
            .is_some_and(JoinHandle::is_finished);
        if !finished {
            return;
        }
        let Some(mut take) = self.take.take() else {
            return;
        };
        self.record_armed = false;
        let written = take
            .writer
            .take()
            .map_or(Err("no writer".to_owned()), |writer| {
                writer
                    .join()
                    .unwrap_or_else(|_| Err("the writer stopped".to_owned()))
            });
        self.finish_take(take, written, cx);
    }

    /// Works out where the written take lands, reads it back in the background, and
    /// places it.
    fn finish_take(
        &mut self,
        take: Take,
        written: Result<u64, String>,
        cx: &mut Context<'_, Self>,
    ) {
        let frames = match written {
            Ok(frames) => frames,
            Err(error) => {
                self.notify_user(
                    format!(
                        "Recording stopped: {error}. What was recorded is in {}.",
                        take.path.display()
                    ),
                    cx,
                );
                return;
            }
        };
        let Some(audio) = self.transport.audio() else {
            return;
        };
        let telemetry = audio.engine.telemetry();
        let (Some(record_start), true) = (telemetry.record_start(), frames > 0) else {
            self.notify_user("Nothing was recorded.", cx);
            return;
        };
        let rate = f64::from(audio.stream.config.sample_rate.get());
        let input = audio.input.as_ref();
        let input_id = self.audio_settings.input.device.clone().unwrap_or_default();
        let timing = Timing {
            rate,
            record_start: record_start as f64,
            input_lag: telemetry.record_lag(),
            output_delay: telemetry.output_delay() as f64,
            output_latency: audio.stream.latency.get().map(|d| d.as_secs_f64()),
            input_latency: input
                .and_then(|input| input.latency.get())
                .map(|d| d.as_secs_f64()),
            output_buffer: f64::from(audio.stream.config.buffer_frames),
            input_buffer: input.and_then(|input| input.buffer_frames).map(f64::from),
            offset_ms: f64::from(self.audio_settings.input.offset_ms(&input_id)),
        };
        let dropped = telemetry.record_dropped();
        if dropped > 0 {
            self.notify_user(
                format!(
                    "The take lost {:.0} ms of audio: the computer could not write it to \
                     disk fast enough.",
                    dropped as f64 * 1_000.0 / rate
                ),
                cx,
            );
        }
        let landing = landing(&timing);
        let project_rate = self.project.sample_rate.get();
        let path = take.path.clone();
        let reading = cx.background_executor().spawn(async move {
            justice_engine::load_sample(&path, project_rate)
                .ok()
                .map(|buffer| {
                    let peaks = Peaks::from_buffer(&buffer, project_rate);
                    (Arc::new(buffer), Arc::new(peaks))
                })
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |this, cx| this.place_take(take, landing, read, cx))
                .ok();
        })
        .detach();
    }

    /// A clip of the take on each of its tracks, where it lands, as one undo step. Where
    /// the take began before the song, its start is cut.
    fn place_take(
        &mut self,
        take: Take,
        landing: Landing,
        read: Option<(Arc<justice_engine::SampleBuffer>, Arc<Peaks>)>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((buffer, peaks)) = read else {
            self.notify_user(
                format!(
                    "The take in {} could not be read back.",
                    take.path.display()
                ),
                cx,
            );
            return;
        };
        let rate = self.project.sample_rate.get();
        if let Some(audio) = self.transport.audio_mut() {
            audio
                .engine
                .share_sample(&take.source, Arc::clone(&buffer), rate);
        }
        let tps = self.ticks_per_second();
        let cut = (-landing.start_seconds).max(0.0);
        let seconds = peaks.seconds() - cut;
        if seconds <= 0.0 {
            self.notify_user("The take ended before the song's start.", cx);
            return;
        }
        let start = (landing.start_seconds.max(0.0) * tps).round() as u64;
        let length = (seconds * tps).ceil().max(1.0) as u64;
        let mut waveforms = self.waveforms.0.as_ref().clone();
        waveforms.insert(take.source.clone(), Some(Arc::clone(&peaks)));
        let mut tracks = self.project.tracks.clone();
        let mut placed = BTreeSet::new();
        for id in &take.tracks {
            let Some(index) = tracks.iter().position(|track| track.id == *id) else {
                continue;
            };
            let clip_id = ClipId::new(self.alloc_id());
            let mut clip = AudioClip::new(clip_id, &take.name, start, length, &take.source);
            clip.offset_frames = (cut * f64::from(rate)).round() as u64;
            let added = arrange::add_clip(&tracks, index, Clip::Audio(clip));
            // A take replaces what it was recorded over, as a recorder does.
            tracks = self.clear_under(&added, &std::iter::once(clip_id).collect());
            placed.insert(clip_id);
        }
        if placed.is_empty() {
            self.notify_user(
                format!(
                    "The tracks recorded on are gone; the take is in {}.",
                    take.path.display()
                ),
                cx,
            );
            return;
        }
        self.waveforms = crate::waveform::Waveforms(Arc::new(waveforms));
        if self.set_tracks(tracks, "Record", Coalesce::No, cx) {
            self.clips.selection = Arc::new(placed);
        }
        if landing.estimated && !self.estimated_noted {
            self.estimated_noted = true;
            self.notify_user(
                "The take was placed using estimated device latency. If it sounds early or \
                 late, set the input's recording offset in Audio settings.",
                cx,
            );
        }
    }

    /// While a take records, a red band on each of its tracks from where it began to the
    /// playhead. Painted over the cached arrangement like the playhead, so it costs a few
    /// quads a frame, never a redraw of the arrangement.
    pub(crate) fn take_overlay(&self, t: &Theme, playhead: f64) -> Option<impl IntoElement> {
        let take = self.take.as_ref().filter(|take| !take.ending)?;
        let audio = self.transport.audio()?;
        let record_start = audio.engine.telemetry().record_start()?;
        let rate = f64::from(audio.stream.config.sample_rate.get());
        let start = record_start as f64 / rate * self.ticks_per_second();
        let rows: Vec<usize> = take
            .tracks
            .iter()
            .filter_map(|id| self.project.tracks.iter().position(|track| track.id == *id))
            .collect();
        let timeline = self.timeline;
        let scroll = self.track_scroll;
        let bounds = self.timeline_bounds.clone();
        let color = t.record;
        Some(
            canvas(
                |_, _, _| {},
                move |_, (), window: &mut Window, _| {
                    paint_take(
                        window, &bounds, timeline, scroll, &rows, start, playhead, color,
                    );
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// Paints the take's bands: on each row in `rows`, from tick `start` to `playhead`.
#[allow(clippy::too_many_arguments)]
fn paint_take(
    window: &mut Window,
    cell: &BoundsCell,
    timeline: crate::timeline::Timeline,
    scroll: f32,
    rows: &[usize],
    start: f64,
    playhead: f64,
    color: Rgba,
) {
    let Some(bounds) = cell.0.get() else {
        return;
    };
    let width = f32::from(bounds.size.width);
    let x0 = timeline.tick_to_x(start).clamp(0.0, width);
    let x1 = timeline.tick_to_x(playhead).clamp(0.0, width);
    if x1 <= x0 {
        return;
    }
    let row = f32::from(theme::TRACK_ROW_HEIGHT);
    let ruler = f32::from(theme::STRIP_HEIGHT);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for &index in rows {
            let top = ruler + index as f32 * row - scroll + 4.0;
            window.paint_quad(gpui::quad(
                Bounds::new(
                    point(bounds.origin.x + px(x0), bounds.origin.y + px(top)),
                    size(px(x1 - x0), px(row - 8.0)),
                ),
                px(3.0),
                Rgba { a: 0.28, ..color },
                px(1.0),
                Rgba { a: 0.7, ..color },
                gpui::BorderStyle::default(),
            ));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing() -> Timing {
        Timing {
            rate: 48_000.0,
            record_start: 96_000.0,
            input_lag: 480.0,
            output_delay: 240.0,
            output_latency: Some(0.005),
            input_latency: Some(0.003),
            output_buffer: 256.0,
            input_buffer: Some(256.0),
            offset_ms: 0.0,
        }
    }

    #[test]
    fn a_take_lands_where_it_was_heard() {
        let landing = landing(&timing());
        // 2 s, less 15 ms of lag and delay in the engine, less 8 ms in the devices.
        let expected = 2.0 - 720.0 / 48_000.0 - 0.008;
        assert!((landing.start_seconds - expected).abs() < 1e-9);
        assert!(!landing.estimated);
    }

    #[test]
    fn unreported_latency_is_estimated_from_buffers_and_the_offset_applies() {
        let mut timing = timing();
        timing.output_latency = None;
        timing.input_latency = None;
        timing.input_buffer = None;
        timing.offset_ms = 10.0;
        let landing = landing(&timing);
        let expected = 2.0 - 720.0 / 48_000.0 - (256.0 + 1_024.0) / 48_000.0 + 0.010;
        assert!((landing.start_seconds - expected).abs() < 1e-9);
        assert!(landing.estimated);
    }

    #[test]
    fn take_names_are_free_and_file_safe() {
        let folder = std::env::temp_dir().join(format!("justice-takes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        assert_eq!(take_name(&folder, "Voice"), "Voice take 1");
        std::fs::write(folder.join("Voice take 1.wav"), b"").expect("file");
        assert_eq!(take_name(&folder, "Voice"), "Voice take 2");
        assert_eq!(take_name(&folder, "A/B"), "A B take 1");
        assert_eq!(take_name(&folder, "  "), "Take take 1");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_writer_writes_every_frame_and_stops_when_let_go() {
        let folder = std::env::temp_dir().join(format!("justice-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("take.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let wav = hound::WavWriter::create(&path, spec).expect("create");
        let (mut producer, consumer) = rtrb::RingBuffer::new(4_096);
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer = std::thread::spawn(move || write_take(consumer, wav, &writer_stop, 2));
        for frame in 0..10_000 {
            for sample in [frame as f32, -(frame as f32)] {
                while producer.push(sample).is_err() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        drop(producer);
        assert_eq!(writer.join().expect("join"), Ok(10_000));
        let samples: Vec<f32> = hound::WavReader::open(&path)
            .expect("open")
            .into_samples()
            .map(|sample| sample.expect("sample"))
            .collect();
        assert_eq!(samples.len(), 20_000);
        assert_eq!(samples[2 * 9_999], 9_999.0);
        assert_eq!(samples[2 * 9_999 + 1], -9_999.0);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
