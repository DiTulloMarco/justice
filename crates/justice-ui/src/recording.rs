//! Recording: the record button captures into a new audio clip on every armed audio track
//! what that track's input hears.
//!
//! The audio thread copies the input, block by block while playing, into a ring
//! ([`justice_engine::Recorder`]); a writer thread empties it into a WAV file (32-bit
//! float, the output's rate) and flushes its header every second, so a crash leaves a
//! playable file. Tracks that share an input share its file; each other input has its own
//! ring, writer and file, all in step. When the take ends, the file is read back and placed where the take was
//! heard: the engine's playhead at its first block, less the time the sound took to reach
//! the speakers and to come back through the input (measured by loopback for this setup,
//! else estimated from the buffers), plus the input's recording offset. The devices' own
//! latency reports are not used: on PipeWire they vary from run to run.
//!
//! A take recorded over an audio clip that covers it becomes one of that clip's takes,
//! played over the range it covers; otherwise it is a new clip. With a punch range, only
//! that range is kept (the file holds all of it, for the clip's edges to reveal). While
//! loop recording, playback keeps looping and each pass becomes a take of one clip over
//! the loop.
//!
//! Takes go into the project's `samples/recordings/` folder, or, for a project with no
//! folder yet, into Justice's recordings folder (linked by absolute path, copied into the
//! project by Save As). Justice never deletes a recording.

use crate::app::Workspace;
use crate::arrangement::BoundsCell;
use crate::theme::{self, Theme};
use crate::waveform::Peaks;
use gpui::{Bounds, ContentMask, Context, Rgba, Window, canvas, point, prelude::*, px, size};
use justice_core::{
    AudioClip, AudioTake, Clip, ClipId, Coalesce, Edit, TrackId, TrackInput, TrackKind, arrange,
};
use justice_i18n::{msg, tr, tr_format};
use std::collections::BTreeSet;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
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

/// Frames in each bin of [`LivePeaks`].
const LIVE_BIN: usize = 256;
/// Bins in each of its coarse ones.
const LIVE_COARSE: usize = 64;

/// The peaks of a take as it is written, for the waveform in its band. The writer thread
/// fills it and the window reads it; the audio thread never sees it.
#[derive(Default)]
struct LivePeaks {
    fine: Vec<f32>,
    /// One for every [`LIVE_COARSE`] fine ones, so a long take zoomed out stays cheap.
    coarse: Vec<f32>,
    /// The bin being filled: its peak so far, and the samples in it.
    open: f32,
    count: usize,
}

impl LivePeaks {
    /// Adds interleaved samples of `width` channels.
    fn push(&mut self, samples: &[f32], width: usize) {
        for sample in samples {
            self.open = self.open.max(sample.abs());
            self.count += 1;
            if self.count == LIVE_BIN * width.max(1) {
                let index = self.fine.len() / LIVE_COARSE;
                match self.coarse.get_mut(index) {
                    Some(coarse) => *coarse = coarse.max(self.open),
                    None => self.coarse.push(self.open),
                }
                self.fine.push(self.open);
                (self.open, self.count) = (0.0, 0);
            }
        }
    }

    /// Frames in finished bins.
    fn frames(&self) -> f64 {
        (self.fine.len() * LIVE_BIN) as f64
    }

    /// The highest peak from frame `from` to frame `to`; `None` where nothing is written.
    fn peak(&self, from: f64, to: f64) -> Option<f32> {
        if to <= 0.0 || from >= self.frames() {
            return None;
        }
        let first = (from.max(0.0) as usize) / LIVE_BIN;
        let last = ((to.max(0.0) as usize) / LIVE_BIN).clamp(first, self.fine.len() - 1);
        let bins = if last - first >= 2 * LIVE_COARSE {
            &self.coarse[first / LIVE_COARSE..=last / LIVE_COARSE]
        } else {
            &self.fine[first..=last]
        };
        bins.iter().copied().reduce(f32::max)
    }
}

/// The frame of the recording heard at the start of the pass being played: 0 on the first,
/// which began at `start` ticks. Later ones begin at the loop's start, `lead` frames after
/// the recording did and then every `length`; `played` is how far into the pass the playhead
/// is and `written` what the file holds, which tells the passes apart.
fn pass_frame(lead: f64, length: f64, played: f64, written: f64) -> f64 {
    let passes = ((written - lead - played) / length.max(1.0))
        .round()
        .max(0.0);
    lead + passes * length
}

/// The recording of one input in a take.
struct TakeFile {
    /// What it sounds like so far.
    peaks: Arc<Mutex<LivePeaks>>,
    /// The armed tracks it goes onto: those that share the input.
    tracks: Vec<TrackId>,
    /// The file, and the path the clips store for it.
    path: PathBuf,
    source: String,
    /// The clips' name.
    name: String,
    /// The writer thread: the frames it wrote, or why it stopped.
    writer: Option<JoinHandle<Result<u64, String>>>,
}

/// A file read back: its sound, and the peaks it is drawn with.
type ReadBack = (Arc<justice_engine::SampleBuffer>, Arc<Peaks>);

/// The armed tracks by the input they record, in the order of the tracks. `own` is the input
/// of a track that chose none; a track without any input records nothing.
fn by_input(
    armed: Vec<(TrackId, String, Option<TrackInput>)>,
    own: Option<TrackInput>,
) -> Vec<(TrackInput, Vec<(TrackId, String)>)> {
    let mut inputs: Vec<(TrackInput, Vec<(TrackId, String)>)> = Vec::new();
    for (id, name, input) in armed {
        let Some(input) = input.or(own).filter(|input| *input != TrackInput::Off) else {
            continue;
        };
        match inputs.iter_mut().find(|(other, _)| *other == input) {
            Some((_, tracks)) => tracks.push((id, name)),
            None => inputs.push((input, vec![(id, name)])),
        }
    }
    inputs
}

/// A take being recorded.
pub(crate) struct Take {
    /// One for each input its tracks record, all in step: the same frames, one by one.
    files: Vec<TakeFile>,
    /// Tells the writers the take is over (it also sees the audio thread let go).
    stop: Arc<AtomicBool>,
    /// Ended: waiting for the writers.
    ending: bool,
    /// The loop it records pass after pass over, ticks; `None` records straight on.
    looped: Option<(f64, f64)>,
    /// The punch range when it began, ticks.
    punch: Option<(u64, u64)>,
    /// The tracks as the notes recorded with it left them: unless something changed since,
    /// its clips join the notes' undo step.
    notes_placed: Option<Vec<Arc<justice_core::Track>>>,
    /// How it was timed, taken down when its engine closed before the file was finished
    /// (the output was unplugged, or another one chosen).
    timed: Option<Timed>,
    /// What is wrong with one of its files, told last so that no other message covers it.
    trouble: Option<String>,
}

impl Take {
    /// Its files, as a message names them.
    fn paths(&self) -> String {
        let paths = self
            .files
            .iter()
            .map(|file| file.path.display().to_string());
        paths.collect::<Vec<_>>().join(", ")
    }
}

/// What only the engine that recorded a take knows: needed to place it.
struct Timed {
    /// `None` when the engine recorded nothing.
    timing: Option<Timing>,
    /// Frames lost on the way to the file.
    dropped: u64,
    /// The song's tempo map and the engine's rate: where its frames are in the song.
    map: Arc<justice_core::TempoMap>,
    rate: justice_core::SampleRate,
}

/// The shortest share of the span a loop pass must cover to become a take: a pass cut
/// short by stopping (or begun late) gives one only if a quarter of it was played.
const PASS_MIN_SHARE: f64 = 0.25;

/// Where each take of a recording `duration` seconds long starts in its file, in seconds,
/// for a recorded span `length` seconds long that begins `start` seconds after the
/// recording's first sample: one pass, or with `period` (the loop's length) one a pass,
/// those that cover at least [`PASS_MIN_SHARE`] of the span. Negative: the take begins that
/// long after the span's start.
pub(crate) fn pass_starts(start: f64, length: f64, period: Option<f64>, duration: f64) -> Vec<f64> {
    let covered = |at: f64| ((at + length).min(duration) - at.max(0.0)).max(0.0);
    let Some(period) = period.filter(|period| *period > 0.0) else {
        return if covered(start) > 0.0 {
            vec![start]
        } else {
            Vec::new()
        };
    };
    let mut starts = Vec::new();
    let mut best: Option<(f64, f64)> = None;
    let mut at = start;
    while at < duration {
        let share = covered(at);
        if share >= length * PASS_MIN_SHARE {
            starts.push(at);
        }
        if share > 0.0 && best.is_none_or(|(_, most)| share > most) {
            best = Some((at, share));
        }
        at += period;
    }
    if starts.is_empty()
        && let Some((at, _)) = best
    {
        starts.push(at);
    }
    starts
}

/// The shortest piece of a clip a recording's cuts leave, seconds: less is a slip, not a
/// sound to keep apart.
const SLIVER: f64 = 0.020;

/// How much of a pass may be missing for it to count as whole, seconds: stopping right as
/// the loop ends loses the input's latency off the last one.
const PASS_SLACK: f64 = 0.05;

/// Which of the passes at `starts` plays at first: the newest whole one, so stopping
/// halfway through a pass does not leave the rest of the loop silent; without a whole one,
/// the one that covers most (the newest of equals). Each is `length` seconds long, in a
/// file `duration` long.
fn playing_pass(starts: &[f64], length: f64, duration: f64) -> usize {
    let covered = |at: f64| ((at + length).min(duration) - at.max(0.0)).max(0.0);
    starts
        .iter()
        .rposition(|at| covered(*at) >= length - PASS_SLACK)
        .or_else(|| {
            (0..starts.len()).max_by(|a, b| covered(starts[*a]).total_cmp(&covered(starts[*b])))
        })
        .unwrap_or(0)
}

/// Of two ranges, what they share, if anything.
fn overlap(a: (f64, f64), b: (f64, f64)) -> Option<(f64, f64)> {
    let (from, to) = (a.0.max(b.0), a.1.min(b.1));
    (to > from).then_some((from, to))
}

/// Where a finished take lands, and what is known about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Landing {
    /// Seconds from the song's start to the take's first sample; negative when the take
    /// began before the song (its start is then cut).
    pub start_seconds: f64,
    /// Whether the devices' round trip was estimated rather than measured by loopback.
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
    /// The devices' round trip measured by loopback for this setup, seconds.
    pub measured: Option<f64>,
    /// Their buffers, frames: the estimate without a measurement.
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
    let frames = timing.record_start - timing.input_lag - timing.output_delay;
    Landing {
        start_seconds: frames / rate - devices_round_trip(timing) + timing.offset_ms / 1_000.0,
        estimated: timing.measured.is_none(),
    }
}

/// The devices' round trip, seconds: measured, else both buffers (the input's guessed as
/// PipeWire's usual quantum when it does not say).
pub(crate) fn devices_round_trip(timing: &Timing) -> f64 {
    timing.measured.unwrap_or_else(|| {
        (timing.output_buffer + timing.input_buffer.unwrap_or(INPUT_BURST_GUESS))
            / timing.rate.max(1.0)
    })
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

/// What the clip on `track` is called: after the track alone. The file's name has a take's
/// number, but every armed track shares it, and a clip may play another of its takes.
fn clip_name(take: &str, track: &str) -> String {
    match track.trim() {
        "" => take.to_owned(),
        track => track.to_owned(),
    }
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
    peaks: &Mutex<LivePeaks>,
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
            {
                let mut peaks = peaks.lock().unwrap_or_else(PoisonError::into_inner);
                peaks.push(first, width);
                peaks.push(second, width);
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

/// Begins the file of `input` in `folder`, named after the first of its `tracks`, with the
/// thread that writes it; or says why it cannot. Returns the ring the audio thread fills too.
fn start_file(
    folder: &Path,
    in_project: bool,
    rate: u32,
    input: TrackInput,
    tracks: &[(TrackId, String)],
    stop: &Arc<AtomicBool>,
) -> Result<(TakeFile, rtrb::Producer<f32>), String> {
    let width = input.width();
    let name = take_name(folder, tracks.first().map_or("", |(_, name)| name));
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
    let wav = hound::WavWriter::create(&path, spec).map_err(|error| {
        tr_format!(
            "Could not record into {file}: {error}",
            file = path.display(),
            error = error
        )
    })?;
    let (producer, consumer) = rtrb::RingBuffer::new(rate as usize * RING_SECONDS * width);
    let peaks = Arc::new(Mutex::new(LivePeaks::default()));
    let (writer_stop, writer_peaks) = (Arc::clone(stop), Arc::clone(&peaks));
    let writer = std::thread::Builder::new()
        .name("justice-recorder".to_owned())
        .spawn(move || write_take(consumer, wav, &writer_stop, width, &writer_peaks))
        .map_err(|error| {
            std::fs::remove_file(&path).ok();
            tr_format!("Could not record: {error}", error = error)
        })?;
    let file = TakeFile {
        peaks,
        tracks: tracks.iter().map(|(id, _)| *id).collect(),
        path,
        source,
        name,
        writer: Some(writer),
    };
    Ok((file, producer))
}

impl Workspace {
    /// The record button: starts a take on the armed tracks (starting playback when
    /// stopped), or ends the one recording, playback carrying on. Audio tracks record the
    /// input, instrument tracks the notes played on them.
    pub(crate) fn toggle_recording(&mut self, cx: &mut Context<'_, Self>) {
        if self.take.is_some() || self.note_take.is_some() {
            // Still counting: there is no song playing to carry on with.
            let counting = self.transport.counting().is_some();
            self.end_take(cx);
            if counting {
                self.toggle_playback();
            }
            return;
        }
        if !self.output_is_here(cx) {
            return;
        }
        let armed: Vec<(TrackId, String, Option<TrackInput>)> = self
            .project
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio && track.armed)
            .map(|track| (track.id, track.name.clone(), track.input))
            .collect();
        let players = self.armed_for_notes();
        if armed.is_empty() && players.is_empty() {
            self.notify_user(
                tr("Arm a track (●) to record on it. Ctrl+Shift+T adds an audio track."),
                cx,
            );
            return;
        }
        // Armed tracks set to "No input" have nothing to record.
        let listening = armed
            .iter()
            .any(|(_, _, input)| *input != Some(TrackInput::Off));
        if !listening && players.is_empty() {
            self.notify_user(
                tr("The armed track has no input. Choose one in the Channel panel."),
                cx,
            );
            return;
        }
        if listening && !self.start_audio_take(armed, cx) {
            return;
        }
        // The bars counted in; before punching in they are the song's, with clicks over them,
        // and without a count-in there is a bar to play along to.
        let lead = self.app_settings.lead();
        let counts = !lead.is_none();
        let looped = self.transport.loop_range.is_some() && self.looping && self.loop_takes;
        let lead_in = self
            .project
            .punch
            .filter(|_| !looped && !self.transport.is_playing())
            .map(|(from, _)| {
                (from, {
                    let lead = if counts {
                        lead
                    } else {
                        crate::app::Lead::Bars(1)
                    };
                    self.transport.before_punch(from, lead)
                })
            });
        if !players.is_empty() {
            let position = self.transport.position();
            self.begin_note_take(players, lead_in.map_or(position, |(_, from)| from), cx);
        }
        self.record_armed = true;
        let counted = counts && !self.transport.is_playing();
        if let Some((punch, from)) = lead_in {
            self.audition(None);
            if counts {
                self.transport.play_to_punch(punch, lead);
            } else {
                self.transport.play_from(from);
            }
        } else if !self.transport.is_playing() {
            self.audition(None);
            self.transport
                .play_counted(self.transport.marker_tick, lead);
        }
        if counted {
            self.note_take_counts(self.transport.count_seconds());
        }
        cx.notify();
    }

    /// Starts recording the armed audio tracks, each its input; says why when it cannot.
    fn start_audio_take(
        &mut self,
        armed: Vec<(TrackId, String, Option<TrackInput>)>,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        // A track's input may have been chosen just now: its channels must be open.
        self.poll_track_inputs();
        let inputs = by_input(armed, self.own_input());
        let Some(audio) = self.transport.audio() else {
            self.notify_user(tr("No audio output, so nothing can be recorded."), cx);
            return false;
        };
        let Some(input) = audio.input.as_ref().filter(|_| !inputs.is_empty()) else {
            self.notify_user(
                tr("Choose an input in Settings → Audio (Ctrl+,) to record."),
                cx,
            );
            return false;
        };
        // It would record silence.
        let missing = inputs.iter().find(|(from, _)| from.needs() > input.open);
        if let Some((from, tracks)) = missing {
            let text = tr_format!(
                "{track} records {input}, which the audio input does not have. Choose another \
                 in the Channel panel.",
                track = tracks[0].1,
                input = crate::track_input::name(*from)
            );
            self.notify_user(text, cx);
            return false;
        }
        let rate = audio.stream.config.sample_rate.get();
        let (folder, in_project) = match &self.store {
            Some(store) => (store.root().join("samples").join("recordings"), true),
            None => match recordings_dir() {
                Some(folder) => (folder, false),
                None => {
                    self.notify_user(tr("No folder to record into (no home folder)."), cx);
                    return false;
                }
            },
        };
        if let Err(error) = std::fs::create_dir_all(&folder) {
            self.notify_user(tr_format!("Could not record: {error}", error = error), cx);
            return false;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let mut files: Vec<TakeFile> = Vec::new();
        let mut lanes = Vec::new();
        for (input, tracks) in inputs {
            match start_file(&folder, in_project, rate, input, &tracks, &stop) {
                Ok((file, ring)) => {
                    files.push(file);
                    lanes.push((ring, Some(input), input.width()));
                }
                Err(error) => {
                    // The files already begun are empty; without their rings their writers end.
                    drop(lanes);
                    for file in files {
                        std::fs::remove_file(&file.path).ok();
                    }
                    self.notify_user(error, cx);
                    return false;
                }
            }
        }
        let looped = self
            .transport
            .loop_range
            .filter(|_| self.looping && self.loop_takes);
        let punch = self.project.punch;
        if let Some(audio) = self.transport.audio_mut() {
            let recorder = justice_engine::Recorder::onto(lanes);
            let recorder = if looped.is_some() {
                recorder.looping()
            } else {
                recorder
            };
            audio.engine.record(Some(recorder));
        }
        self.take = Some(Take {
            files,
            stop,
            ending: false,
            looped,
            punch,
            notes_placed: None,
            timed: None,
            trouble: None,
        });
        true
    }

    /// Ends the take: the audio thread lets go of it, and the writer finishes the file.
    fn end_take(&mut self, cx: &mut Context<'_, Self>) {
        self.record_armed = false;
        let placed_notes = self.end_note_take(cx);
        let tracks = placed_notes.then(|| self.project.tracks.clone());
        let Some(take) = self.take.as_mut() else {
            return;
        };
        if tracks.is_some() {
            take.notes_placed = tracks;
        }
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
        self.poll_measurement(cx);
        if self.note_take.is_some() && !self.transport.is_playing() {
            self.end_take(cx);
        }
        let Some(take) = self.take.as_ref() else {
            return;
        };
        let is_finished =
            |file: &TakeFile| file.writer.as_ref().is_none_or(JoinHandle::is_finished);
        // A file that cannot be written ends the take: its full ring would stop the others.
        let broken = take.files.iter().any(is_finished);
        if !take.ending && (broken || !self.transport.is_playing()) {
            self.end_take(cx);
        }
        if let Some(audio) = self.transport.audio_mut() {
            // The ended recorder comes back here; freeing it lets the writer finish.
            audio.engine.collect_garbage();
        }
        let finished = self
            .take
            .as_ref()
            .is_some_and(|take| take.files.iter().all(is_finished));
        if !finished {
            return;
        }
        let Some(mut take) = self.take.take() else {
            return;
        };
        self.record_armed = false;
        let written = take
            .files
            .iter_mut()
            .map(|file| {
                let writer = file.writer.take().ok_or("no writer")?;
                writer.join().map_err(|_| "the writer stopped")?
            })
            .collect();
        self.finish_take(take, written, cx);
    }

    /// How the running engine timed the take it records, or recorded last.
    fn time_take(&self) -> Option<Timed> {
        let audio = self.transport.audio()?;
        let telemetry = audio.engine.telemetry();
        let input_id = self.audio_settings.input.device.clone().unwrap_or_default();
        let timing = telemetry.record_start().map(|record_start| Timing {
            rate: f64::from(audio.stream.config.sample_rate.get()),
            record_start: record_start as f64,
            input_lag: telemetry.record_lag(),
            output_delay: telemetry.output_delay() as f64,
            measured: self.measured_round_trip(),
            output_buffer: f64::from(audio.stream.config.buffer_frames),
            input_buffer: audio
                .input
                .as_ref()
                .and_then(|input| input.buffer_frames)
                .map(f64::from),
            offset_ms: f64::from(self.audio_settings.input.offset_ms(&input_id)),
        });
        Some(Timed {
            timing,
            dropped: telemetry.record_dropped(),
            map: Arc::clone(self.transport.map()),
            rate: audio.engine.sample_rate(),
        })
    }

    /// Before the engine closes: keeps how it timed the take being recorded, which can then
    /// still be placed. The engine's end lets go of the take, so its file is finished.
    pub(crate) fn keep_take_timing(&mut self) {
        if self.take.as_ref().is_some_and(|take| take.timed.is_none()) {
            let timed = self.time_take();
            if let Some(take) = self.take.as_mut() {
                take.timed = timed;
            }
        }
    }

    /// Works out where the written take lands, reads it back in the background, and
    /// places it.
    fn finish_take(
        &mut self,
        mut take: Take,
        written: Vec<Result<u64, String>>,
        cx: &mut Context<'_, Self>,
    ) {
        let mut frames = 0;
        let mut whole = Vec::new();
        for (file, written) in take.files.into_iter().zip(written) {
            match written {
                Ok(count) => {
                    frames = frames.max(count);
                    whole.push(file);
                }
                Err(error) => {
                    take.trouble = Some(tr_format!(
                        "Recording stopped: {error}. What was recorded is in {file}.",
                        error = error,
                        file = file.path.display()
                    ));
                }
            }
        }
        take.files = whole;
        if take.files.is_empty() {
            self.tell_trouble(take.trouble, cx);
            return;
        }
        let Some(timed) = take.timed.take().or_else(|| self.time_take()) else {
            // Not in the song: what waited for it stays, so that the message is read.
            self.after_take = None;
            self.notify_user(
                tr_format!(
                    "The take could not be placed in the song. It is in {file}.",
                    file = take.paths()
                ),
                cx,
            );
            return;
        };
        let (Some(timing), true) = (timed.timing, frames > 0) else {
            if frames == 0 {
                // Stopped while it counted in: nothing is in the file.
                for file in &take.files {
                    std::fs::remove_file(&file.path).ok();
                }
            }
            self.notify_user(tr("Nothing was recorded."), cx);
            return;
        };
        let (rate, dropped) = (timing.rate, timed.dropped);
        // A take that began past the loop's end never wrapped: it recorded straight on.
        if let Some((_, end)) = take.looped
            && timed
                .map
                .frame_to_tick_exact(timing.record_start, timed.rate)
                >= end
        {
            take.looped = None;
        }
        if dropped > 0 {
            self.notify_user(
                tr_format!(
                    "The take lost {ms} ms of audio: the computer could not write it to \
                     disk fast enough.",
                    ms = format!("{:.0}", dropped as f64 * 1_000.0 / rate)
                ),
                cx,
            );
        }
        let landing = landing(&timing);
        let project_rate = self.project.sample_rate.get();
        let paths: Vec<PathBuf> = take.files.iter().map(|file| file.path.clone()).collect();
        let reading = cx.background_executor().spawn(async move {
            let read = |path: PathBuf| {
                let buffer = Arc::new(justice_engine::load_sample(&path, project_rate).ok()?);
                let peaks = Peaks::from_buffer(Arc::clone(&buffer), project_rate);
                Some((buffer, Arc::new(peaks)))
            };
            paths.into_iter().map(read).collect()
        });
        self.takes_placing += 1;
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |this, cx| {
                this.takes_placing -= 1;
                this.place_take(take, landing, read, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Says what went wrong with a file of a take, long enough to read where it is.
    fn tell_trouble(&mut self, trouble: Option<String>, cx: &mut Context<'_, Self>) {
        if let Some(trouble) = trouble {
            // What waited for the take stays, so that this is read.
            self.after_take = None;
            self.notify_user_for(trouble, Duration::from_secs(8), cx);
        }
    }

    /// The take on each of its tracks, where it lands, as one undo step: a take of the
    /// clip it was recorded over, when one covers it, else a new clip (replacing what it
    /// was recorded over, as a recorder does). Where the take began before the song, its
    /// start is cut.
    fn place_take(
        &mut self,
        mut take: Take,
        landing: Landing,
        read: Vec<Option<ReadBack>>,
        cx: &mut Context<'_, Self>,
    ) {
        let mut files = Vec::new();
        for (file, read) in take.files.iter().zip(read) {
            match read {
                Some((buffer, peaks)) => files.push((file, buffer, peaks)),
                None => {
                    take.trouble = Some(tr_format!(
                        "The take in {file} could not be read back.",
                        file = file.path.display()
                    ));
                }
            }
        }
        // They are in step, so as long as each other.
        let Some(duration) = files.first().map(|(_, _, peaks)| peaks.seconds()) else {
            self.tell_trouble(take.trouble, cx);
            return;
        };
        let rate = self.project.sample_rate.get();
        if let Some(audio) = self.transport.audio_mut() {
            for (file, buffer, _) in &files {
                audio
                    .engine
                    .share_sample(&file.source, Arc::clone(buffer), rate);
            }
        }
        let map = self.tempo_map();
        let secs = |tick: f64| map.tick_to_seconds(tick);
        let land = landing.start_seconds;
        // The span the clip covers, seconds: the loop, else what was recorded from the
        // song's start; either cut to the punch range.
        let recorded = take
            .looped
            .map_or((land.max(0.0), land + duration), |(from, to)| {
                (secs(from), secs(to))
            });
        let punch = take
            .punch
            .map(|(from, to)| (secs(from as f64), secs(to as f64)));
        let span = match punch {
            Some(punch) => overlap(recorded, punch),
            None => overlap(recorded, (0.0, f64::MAX)),
        };
        let Some(span) = span else {
            self.notify_user(
                if punch.is_some() {
                    tr("The take did not reach the punch range.")
                } else {
                    tr("The take ended before the song's start.")
                },
                cx,
            );
            return;
        };
        let period = take.looped.map(|(from, to)| secs(to) - secs(from));
        let to_ticks = |seconds: f64| map.seconds_to_tick(seconds).round().max(0.0) as u64;
        let (span_from, span_to) = (to_ticks(span.0), to_ticks(span.1).max(to_ticks(span.0) + 1));
        let frames = |seconds: f64| (seconds * f64::from(rate)).round() as i64;
        let mut waveforms = self.waveforms.0.as_ref().clone();
        for (file, _, peaks) in &files {
            waveforms.insert(file.source.clone(), Some(Arc::clone(peaks)));
        }
        let mut tracks = self.project.tracks.clone();
        let mut placed = BTreeSet::new();
        let mut passes_placed = 0;
        let mut over_pitched = false;
        let onto = files
            .iter()
            .flat_map(|(file, ..)| file.tracks.iter().map(move |id| (*file, id)));
        for (file, id) in onto {
            let Some(index) = tracks.iter().position(|track| track.id == *id) else {
                continue;
            };
            let length = secs(span_to as f64) - secs(span_from as f64);
            let starts = pass_starts(secs(span_from as f64) - land, length, period, duration);
            if starts.is_empty() {
                continue;
            }
            passes_placed = passes_placed.max(starts.len());
            let plays = playing_pass(&starts, length, duration);
            // Over clips, or parts of them: the audio there stays, as takes. A take covers what
            // was recorded and no more, so a longer clip is cut there: past its loop, a pass's
            // file goes on with the next pass.
            let mut under = tracks[index].clips.iter().filter_map(|clip| match clip {
                Clip::Audio(audio)
                    if audio.start_tick < span_to
                        && span_from < audio.start_tick + audio.length_ticks =>
                {
                    Some(audio.pitch_semitones == 0.0)
                }
                _ => None,
            });
            if under
                .next()
                .is_some_and(|plain| plain && under.all(|plain| plain))
            {
                let name = clip_name(&file.name, &tracks[index].name);
                let mut next = self.project.next_id;
                let (after, clips) = arrange::record_over(
                    &tracks,
                    index,
                    (span_from, span_to),
                    (map.advance(span_from as f64, SLIVER) - span_from as f64).round() as u64,
                    &name,
                    plays,
                    |into| {
                        let into = secs((span_from + into) as f64) - secs(span_from as f64);
                        let takes = starts.iter().enumerate();
                        takes
                            .map(|(n, at)| {
                                let name = format!("Take {}", n + 1);
                                AudioTake::at(name, &file.source, frames(at + into))
                            })
                            .collect()
                    },
                    || {
                        next += 1;
                        next - 1
                    },
                    &justice_core::Timing::of(&self.project),
                );
                Arc::make_mut(&mut self.project).next_id = next;
                tracks = after;
                placed.extend(clips);
                continue;
            }
            over_pitched |= tracks[index].clips.iter().any(|clip| match clip {
                Clip::Audio(audio) => {
                    audio.pitch_semitones != 0.0
                        && clip.start_tick() < span_to
                        && span_from < clip.end_tick()
                }
                Clip::Midi(_) => false,
            });
            let clip_id = ClipId::new(self.alloc_id());
            let name = clip_name(&file.name, &tracks[index].name);
            let mut clip =
                AudioClip::new(clip_id, &name, span_from, span_to - span_from, &file.source);
            // Played to this tempo: it stays on its beats at another. Played through a tempo
            // change, its file is in seconds, and keeps its speed to stay in time.
            clip.follow_tempo = !map
                .tempo_change_ticks()
                .any(|tick| tick > span_from && tick < span_to);
            if starts.len() == 1 && starts[0] >= 0.0 {
                clip.offset_frames = frames(starts[0]).max(0) as u64;
            } else {
                clip.takes = starts
                    .iter()
                    .enumerate()
                    .map(|(n, at)| {
                        AudioTake::at(format!("Take {}", n + 1), &file.source, frames(*at))
                    })
                    .collect();
                clip.comp_range(0, span_to - span_from, plays);
            }
            let added = arrange::add_clip(&tracks, index, Clip::Audio(clip));
            tracks = self.clear_under(&added, &std::iter::once(clip_id).collect());
            placed.insert(clip_id);
        }
        if placed.is_empty() {
            self.after_take = None;
            self.notify_user(
                tr_format!(
                    "Nothing of the take could be placed; it is in {file}.",
                    file = take.paths()
                ),
                cx,
            );
            return;
        }
        self.waveforms = crate::waveform::Waveforms(Arc::new(waveforms));
        let untouched = take.notes_placed.as_ref().is_some_and(|then| {
            then.len() == self.project.tracks.len()
                && then
                    .iter()
                    .zip(&self.project.tracks)
                    .all(|(a, b)| Arc::ptr_eq(a, b))
        });
        let (label, coalesce) = if untouched {
            (crate::note_take::RECORD_NOTES, Coalesce::WithPrevious)
        } else {
            (msg("Record"), Coalesce::No)
        };
        // The new clips are selected, unless a time range was since the take ended: Delete,
        // meant for the range, must not remove the recording.
        if self.set_tracks(tracks, label, coalesce, cx) && !self.range_active {
            self.clips.selection = Arc::new(placed);
        }
        if take.trouble.is_some() {
            self.tell_trouble(take.trouble, cx);
        } else if over_pitched {
            self.notify_user(
                tr(
                    "The clip there has its pitch changed, so the take replaced that part instead \
                 of joining its takes. Undo (Ctrl+Z) brings it back.",
                ),
                cx,
            );
        } else if passes_placed > 1 {
            self.notify_user(
                tr_format!(
                    "{passes_placed} takes recorded, stacked under the clip: click one to play it.",
                    passes_placed = passes_placed
                ),
                cx,
            );
        } else if landing.estimated && !self.estimated_noted {
            self.estimated_noted = true;
            self.notify_user(
                tr(
                    "The take was placed using an estimated latency. For accuracy, connect the \
                 output to the input and use Measure latency in Settings → Audio (Ctrl+,).",
                ),
                cx,
            );
        }
    }

    /// Punch In/Out: punches over the selection (else the loop), or clears the range.
    /// One undo step, saved with the project.
    pub(crate) fn toggle_punch(&mut self, cx: &mut Context<'_, Self>) {
        let after = if self.project.punch.is_some() {
            None
        } else {
            match self.selection.or(self.transport.loop_range) {
                Some(range) => punch_range(range),
                None => {
                    self.notify_user(
                        tr(
                            "Nothing to punch: double-click on the timeline and drag to select \
                         a range.",
                        ),
                        cx,
                    );
                    return;
                }
            }
        };
        self.set_punch(after, cx);
    }

    /// Set Punch from Selection.
    pub(crate) fn set_punch_from_selection(&mut self, cx: &mut Context<'_, Self>) {
        match self.selection.and_then(punch_range) {
            Some(range) => self.set_punch(Some(range), cx),
            None => self.notify_user(tr("Select a time range to punch in and out over."), cx),
        }
    }

    fn set_punch(&mut self, after: Option<(u64, u64)>, cx: &mut Context<'_, Self>) {
        let before = self.project.punch;
        if before != after {
            self.commit(Edit::SetPunch { before, after }, Coalesce::No, cx);
            self.notify_user(
                if after.is_some() {
                    tr("Punch on: recording keeps only the punch range.")
                } else {
                    tr("Punch off")
                },
                cx,
            );
        }
    }

    /// Toggle Loop Recording.
    pub(crate) fn toggle_loop_takes(&mut self, cx: &mut Context<'_, Self>) {
        self.loop_takes = !self.loop_takes;
        self.notify_user(
            if self.loop_takes {
                tr("Loop recording on: each pass of the loop is a take.")
            } else {
                tr("Loop recording off: recording plays straight on past the loop.")
            },
            cx,
        );
        cx.notify();
    }

    /// While a take records, a red band on each of its tracks from where it began to the
    /// playhead. Painted over the cached arrangement like the playhead, so it costs a few
    /// quads a frame, never a redraw of the arrangement.
    /// With a punch range, it is marked on the ruler, and the band shows only what is kept
    /// of it; while loop recording, the band covers the pass being played.
    pub(crate) fn take_overlay(&self, t: &Theme, playhead: f64) -> Option<impl IntoElement> {
        let punch = self
            .project
            .punch
            .map(|(from, to)| (from as f64, to as f64));
        let band = self
            .take
            .as_ref()
            .filter(|take| !take.ending)
            .and_then(|take| {
                let audio = self.transport.audio()?;
                let record_start = audio.engine.telemetry().record_start()?;
                let rate_hz = audio.stream.config.sample_rate.get();
                let rate = f64::from(rate_hz);
                let map = Arc::clone(self.transport.map());
                let at_rate =
                    justice_core::SampleRate::new(rate_hz).unwrap_or(self.project.sample_rate);
                let frame_of = |tick: f64| map.tick_to_frame_exact(tick, at_rate);
                let mut start = map.frame_to_tick_exact(record_start as f64, at_rate);
                let mut first_frame = 0.0;
                if let Some((from, to)) = take.looped {
                    let written = take.files.first().map_or(0.0, |file| {
                        let peaks = file.peaks.lock();
                        peaks.unwrap_or_else(PoisonError::into_inner).frames()
                    });
                    let lead = frame_of(to) - record_start as f64;
                    // Round again: the pass from the loop's start. (Past the recording's own
                    // start, only the length of the file tells.)
                    if playhead < start || written > lead + rate {
                        first_frame = pass_frame(
                            lead,
                            frame_of(to) - frame_of(from),
                            frame_of(playhead) - frame_of(from),
                            written,
                        );
                        start = from;
                    }
                }
                let mut range = (start, playhead);
                if let Some((from, to)) = take.punch.map(|(f, t)| (f as f64, t as f64)) {
                    range = (range.0.max(from), range.1.min(to));
                }
                // Each file's sound, over the tracks it goes to.
                let mut rows = Vec::new();
                let mut waves = Vec::new();
                for file in &take.files {
                    let on: Vec<usize> = file
                        .tracks
                        .iter()
                        .filter_map(|id| self.project.tracks.iter().position(|t| t.id == *id))
                        .collect();
                    let places: Vec<(f32, f32)> = on
                        .iter()
                        .map(|&row| (self.rows().top(row), self.rows().room(row).lanes_from()))
                        .collect();
                    let wave = Wave {
                        peaks: file.peaks.clone(),
                        start,
                        first_frame,
                        map: Arc::clone(&map),
                        rate: at_rate,
                    };
                    waves.push((places, wave));
                    rows.extend(on);
                }
                Some((rows, range, waves))
            });
        let (band, waves) = match band {
            Some((rows, range, waves)) => (Some((rows, range)), waves),
            None => (None, Vec::new()),
        };
        // Played notes: the same band, on the tracks they go to.
        let notes = self.note_take.as_ref().map(|take| {
            let mut start = take.start;
            if let Some((from, _)) = take.looped
                && playhead < start
            {
                start = from;
            }
            let mut range = (start, playhead);
            if let Some((from, to)) = take.punch.map(|(f, t)| (f as f64, t as f64)) {
                range = (range.0.max(from), range.1.min(to));
            }
            let rows: Vec<usize> = take
                .tracks
                .iter()
                .filter_map(|id| self.project.tracks.iter().position(|track| track.id == *id))
                .collect();
            (rows, range)
        });
        let band = match (band, notes) {
            (Some((mut rows, range)), Some((more, _))) => {
                rows.extend(more);
                Some((rows, range))
            }
            (band, notes) => band.or(notes),
        };
        if band.is_none() && punch.is_none() {
            return None;
        }
        let timeline = self.timeline;
        // Where the lanes begin, and how much of them shows.
        let view = (self.lanes_top(), self.rows().tracks_view());
        let places: Vec<(f32, f32)> = band
            .iter()
            .flat_map(|(rows, _)| rows)
            .map(|&row| (self.rows().top(row), self.rows().room(row).lanes_from()))
            .collect();
        let bounds = self.timeline_bounds.clone();
        let color = t.recording;
        let (ink, clipped) = (Rgba { a: 0.75, ..t.text }, t.meter_clip);
        Some(
            canvas(
                |_, _, _| {},
                move |_, (), window: &mut Window, _| {
                    if let Some(punch) = punch {
                        paint_punch(window, &bounds, timeline, punch, color);
                    }
                    if let Some((_, range)) = &band {
                        paint_take(window, &bounds, timeline, &places, view, *range, color);
                        for (rows, wave) in &waves {
                            let inks = [ink, clipped];
                            paint_wave(window, &bounds, timeline, rows, view, *range, wave, inks);
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// The waveform of the take being recorded: `first_frame` of the recording is at tick
/// `start`; frames run through the song's tempo map at the engine's rate.
struct Wave {
    peaks: Arc<Mutex<LivePeaks>>,
    start: f64,
    first_frame: f64,
    map: Arc<justice_core::TempoMap>,
    rate: justice_core::SampleRate,
}

/// A time range in ticks as a punch range, if it is not empty.
fn punch_range((from, to): (f64, f64)) -> Option<(u64, u64)> {
    let (from, to) = (from.max(0.0).round() as u64, to.max(0.0).round() as u64);
    (to > from).then_some((from, to))
}

/// Paints the punch range: a bar along the ruler's foot, with thin lines down from its
/// ends.
fn paint_punch(
    window: &mut Window,
    cell: &BoundsCell,
    timeline: crate::timeline::Timeline,
    (from, to): (f64, f64),
    color: Rgba,
) {
    let Some(bounds) = cell.0.get() else {
        return;
    };
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let (x0, x1) = (timeline.tick_to_x(from), timeline.tick_to_x(to));
    if x1 < 0.0 || x0 > width {
        return;
    }
    let ruler = f32::from(theme::RULER_HEIGHT);
    let origin = bounds.origin;
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let (left, right) = (x0.max(-1.0), x1.min(width + 1.0));
        window.paint_quad(gpui::fill(
            Bounds::new(
                point(origin.x + px(left), origin.y + px(ruler - 4.0)),
                size(px(right - left), px(3.0)),
            ),
            Rgba { a: 0.85, ..color },
        ));
        for x in [x0, x1] {
            if (0.0..=width).contains(&x) {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(origin.x + px(x - 0.5), origin.y + px(ruler)),
                        size(px(1.0), px(height - ruler)),
                    ),
                    Rgba { a: 0.35, ..color },
                ));
            }
        }
    });
}

/// Paints the take's bands: on each row in `rows` (top and height), in the top `view` px of
/// the lanes, over the tick range `range`.
#[allow(clippy::too_many_arguments)]
fn paint_take(
    window: &mut Window,
    cell: &BoundsCell,
    timeline: crate::timeline::Timeline,
    rows: &[(f32, f32)],
    (lanes_top, view): (f32, f32),
    (start, end): (f64, f64),
    color: Rgba,
) {
    let Some(bounds) = cell.0.get() else {
        return;
    };
    let width = f32::from(bounds.size.width);
    let x0 = timeline.tick_to_x(start).clamp(0.0, width);
    let x1 = timeline.tick_to_x(end).clamp(0.0, width);
    if x1 <= x0 {
        return;
    }
    let ruler = lanes_top;
    // A pinned foot (the returns) covers the tracks under it.
    let tracks = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + px(ruler)),
        size(bounds.size.width, px(view)),
    );
    window.with_content_mask(Some(ContentMask { bounds: tracks }), |window| {
        for &(top, row) in rows {
            let top = ruler + top + 4.0;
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

/// The peak from which a recording counts as clipping: converters that clip stop a hair
/// short of full scale (32,767 of 32,768).
const CLIPS: f32 = 0.999;

/// Pixels between the columns of the live waveform.
const WAVE_STEP: f32 = 2.0;

/// Paints the sound coming in over the take's band, on the rows it records: a column every
/// [`WAVE_STEP`] px, as high as its peak in dB on the meters' scale, so a quiet input shows
/// too. One that clips fills the row in the meters' red.
#[allow(clippy::too_many_arguments)]
fn paint_wave(
    window: &mut Window,
    cell: &BoundsCell,
    timeline: crate::timeline::Timeline,
    rows: &[(f32, f32)],
    (lanes_top, view): (f32, f32),
    (start, end): (f64, f64),
    wave: &Wave,
    [ink, clipped]: [Rgba; 2],
) {
    let Some(bounds) = cell.0.get() else {
        return;
    };
    let width = f32::from(bounds.size.width);
    let x0 = timeline.tick_to_x(start).clamp(0.0, width);
    let x1 = timeline.tick_to_x(end).clamp(0.0, width);
    let frame_of = |tick: f64| wave.map.tick_to_frame_exact(tick, wave.rate);
    let start_frame = frame_of(wave.start);
    let frame_at = |x: f32| wave.first_frame + frame_of(timeline.x_to_tick(x)) - start_frame;
    let mut columns = Vec::new();
    {
        let peaks = wave.peaks.lock().unwrap_or_else(PoisonError::into_inner);
        // On a fixed raster, so columns do not shimmer as the band grows.
        let mut x = (x0 / WAVE_STEP).ceil() * WAVE_STEP;
        while x < x1 {
            if let Some(peak) = peaks.peak(frame_at(x), frame_at(x + WAVE_STEP)) {
                columns.push((x, peak));
            }
            x += WAVE_STEP;
        }
    }
    let ruler = lanes_top;
    let tracks = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + px(ruler)),
        size(bounds.size.width, px(view)),
    );
    window.with_content_mask(Some(ContentMask { bounds: tracks }), |window| {
        for &(top, row) in rows {
            let (middle, room) = (ruler + top + row / 2.0, (row - 12.0).max(1.0));
            for &(x, peak) in &columns {
                let over = peak >= CLIPS;
                let level = crate::widgets::fader_position(20.0 * peak.max(1e-6).log10());
                let high = if over { room } else { (level * room).max(1.0) };
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + px(x),
                            bounds.origin.y + px(middle - high / 2.0),
                        ),
                        size(px(1.0), px(high)),
                    ),
                    if over { clipped } else { ink },
                ));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_peaks_follow_the_input() {
        let mut peaks = LivePeaks::default();
        assert_eq!(peaks.peak(0.0, 100.0), None);
        // Stereo, in odd pieces: a loud sample on the right in the second bin.
        let mut samples = vec![0.1_f32; LIVE_BIN * 2 * 3];
        samples[LIVE_BIN * 2 + 11] = -0.9;
        for piece in samples.chunks(77) {
            peaks.push(piece, 2);
        }
        let bin = LIVE_BIN as f64;
        assert_eq!(peaks.frames(), bin * 3.0);
        assert_eq!(peaks.peak(0.0, bin - 1.0), Some(0.1));
        assert_eq!(peaks.peak(bin, bin + 1.0), Some(0.9));
        assert_eq!(peaks.peak(bin * 2.0, bin * 9.0), Some(0.1));
        assert_eq!(peaks.peak(bin * 3.0, bin * 4.0), None);
        assert_eq!(peaks.peak(-50.0, -1.0), None);
        // Long ranges read the coarse bins, the last unfinished one too.
        peaks.push(&vec![0.2; LIVE_BIN * 2 * 1_000], 2);
        assert_eq!(peaks.peak(0.0, bin * 1_003.0), Some(0.9));
        assert_eq!(peaks.peak(bin * 200.0, bin * 1_003.0), Some(0.2));
    }

    #[test]
    fn the_pass_being_recorded_is_told_by_the_file() {
        // The recording began 1,000 frames before the loop's end; the loop is 4,000 long.
        // The file runs a little behind the playhead.
        assert_eq!(pass_frame(1_000.0, 4_000.0, 500.0, 1_450.0), 1_000.0);
        assert_eq!(pass_frame(1_000.0, 4_000.0, 3_900.0, 4_800.0), 1_000.0);
        assert_eq!(pass_frame(1_000.0, 4_000.0, 100.0, 5_000.0), 5_000.0);
        // Just round, nothing of the new pass written yet.
        assert_eq!(pass_frame(1_000.0, 4_000.0, 10.0, 900.0), 1_000.0);
    }

    fn timing() -> Timing {
        Timing {
            rate: 48_000.0,
            record_start: 96_000.0,
            input_lag: 480.0,
            output_delay: 240.0,
            measured: Some(0.008),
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
        timing.measured = None;
        timing.input_buffer = None;
        timing.offset_ms = 10.0;
        let landing = landing(&timing);
        let expected = 2.0 - 720.0 / 48_000.0 - (256.0 + 1_024.0) / 48_000.0 + 0.010;
        assert!((landing.start_seconds - expected).abs() < 1e-9);
        assert!(landing.estimated);
    }

    #[test]
    fn a_straight_take_is_one_pass_from_where_the_clip_starts() {
        // A clip 2 s after the take began, 1 s long, in a 5 s recording.
        assert_eq!(pass_starts(2.0, 1.0, None, 5.0), [2.0]);
        // Wholly past the recording: nothing.
        assert!(pass_starts(6.0, 1.0, None, 5.0).is_empty());
    }

    #[test]
    fn a_looping_take_gives_a_take_a_pass_skipping_scraps() {
        // A 2 s loop entered 1.5 s before its end: the first pass has 0.5 s of it (a
        // quarter, kept, delayed 1.5 s), then whole passes, then 0.3 s (dropped).
        let starts = pass_starts(-1.5, 2.0, Some(2.0), 4.8);
        assert_eq!(starts, [-1.5, 0.5, 2.5]);
        // Only a scrap was recorded: the scrap is the take.
        assert_eq!(pass_starts(-1.8, 2.0, Some(2.0), 0.3), [-1.8]);
    }

    #[test]
    fn the_newest_whole_pass_plays() {
        // Whole passes at 0.5 and 2.5 s, then half a one.
        let starts = pass_starts(-1.5, 2.0, Some(2.0), 5.5);
        assert_eq!(starts, [-1.5, 0.5, 2.5, 4.5]);
        assert_eq!(playing_pass(&starts, 2.0, 5.5), 2);
        // Stopped as the loop ended: 20 ms short is whole.
        assert_eq!(playing_pass(&starts, 2.0, 6.48), 3);
        // None whole: the one with most of it.
        assert_eq!(playing_pass(&[-1.2, 0.8], 2.0, 2.0), 1);
        // 44 ms before the loop came round are no take of their own.
        let starts = pass_starts(-1.956, 2.0, Some(2.0), 4.1);
        assert_eq!(starts.len(), 2);
        assert!((starts[0] - 0.044).abs() < 1e-9);
    }

    #[test]
    fn punch_ranges_round_and_reject_empty_ranges() {
        assert_eq!(punch_range((10.4, 99.6)), Some((10, 100)));
        assert_eq!(punch_range((-5.0, 0.2)), None);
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
    fn tracks_that_share_an_input_share_its_file() {
        use TrackInput::{Mono, Off, Stereo};
        let track = |n: u64, input| (TrackId::new(n), format!("T{n}"), input);
        let ids = |own| {
            let armed = vec![
                track(1, Some(Mono(1))),
                track(2, None),
                track(3, Some(Off)),
                track(4, Some(Mono(1))),
                track(5, Some(Stereo(0))),
            ];
            by_input(armed, own)
                .into_iter()
                .map(|(input, on)| (input, on.iter().map(|(id, _)| id.get()).collect::<Vec<_>>()))
                .collect::<Vec<_>>()
        };
        // The second track follows the settings, which the fifth chose itself.
        assert_eq!(
            ids(Some(Stereo(0))),
            [(Mono(1), vec![1, 4]), (Stereo(0), vec![2, 5])]
        );
        assert_eq!(ids(None), [(Mono(1), vec![1, 4]), (Stereo(0), vec![5])]);
    }

    #[test]
    fn a_clip_is_named_after_its_own_track() {
        assert_eq!(clip_name("Voice take 3", "Voice"), "Voice");
        assert_eq!(clip_name("Voice take 3", "Guitar"), "Guitar");
        assert_eq!(clip_name("Take take 1", " "), "Take take 1");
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
        let writer = std::thread::spawn(move || {
            write_take(consumer, wav, &writer_stop, 2, &Mutex::default())
        });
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
