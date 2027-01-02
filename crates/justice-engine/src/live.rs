//! Live playback: the project played through an audio device as it is edited.
//!
//! Two halves talk through lock-free rings and atomics only:
//! - [`EngineHandle`] lives on the UI thread. It compiles the project into a program (synths,
//!   gains, the note schedule), sends transport commands, and reads telemetry.
//! - [`LivePlayer`] lives on the audio thread. It renders fixed 64-frame blocks with
//!   the same arithmetic as the offline [`crate::Renderer`], so what you hear is what you
//!   export, at any device buffer size.
//!
//! Edits reach the sound without interrupting it. A knob changes the settings of the running
//! synth, so sounding notes follow it. Only what needs a new synth (an added track, a new
//! voice count) is built, on the UI thread, and swapped in at a block boundary. Notes are
//! released only where their schedule changed. Everything the audio thread replaces goes back
//! to the UI thread to be freed: the audio thread never allocates or frees.

use crate::event::{EventKind, ScheduledEvent, build_events};
use crate::instrument::{InstrumentPlayer, InstrumentSpec};
use crate::render::INTERNAL_BLOCK_FRAMES;
use crate::sample::{ProcessKey, SampleBuffer, SampleCache};
use justice_core::controls::Control;
use justice_core::{Clip, NoteId, Project, SampleRate, TrackId, TrackInput, TrackKind};
use justice_dsp::limiter::{DEFAULT_CEILING_DB, Limiter};
use justice_dsp::loudness::Loudness;
use justice_dsp::math::db_to_linear;
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

/// Commands the audio thread can fall behind on before the UI's are dropped.
const COMMAND_CAPACITY: usize = 256;
/// Replaced programs waiting for the UI thread to free them.
const GARBAGE_CAPACITY: usize = 64;
/// Commands handled per callback, to bound the work done on the audio thread.
const COMMANDS_PER_CALLBACK: usize = 32;

/// Telemetry the audio thread publishes and the UI reads.
#[derive(Debug, Default)]
pub struct Telemetry {
    position: AtomicU64,
    playing: AtomicBool,
    /// Left and right peaks of the master output since the UI last read them, as `f32` bits.
    master_peak: [AtomicU32; 2],
    /// Highest callback load (time spent / time available) since last read, as `f32` bits.
    load: AtomicU32,
    /// Callbacks that took longer than the audio they produced.
    overruns: AtomicU64,
    /// Device errors and buffer underruns reported by the backend.
    xruns: AtomicU64,
    /// Sequence number of the last transport command the audio thread applied.
    applied: AtomicU64,
    /// The master's loudness, as `f32` bits: momentary, short-term and integrated LUFS, RMS
    /// and true peak (dB), and the limiter's gain reduction (dB).
    loudness: [AtomicU32; 6],
    /// Blocks the monitored input played as silence because it had not delivered enough.
    input_short: AtomicU64,
    /// Input frames skipped because more had piled up than monitoring may lag by.
    input_skipped: AtomicU64,
    /// The playhead frame the take's first block was recorded at; `u64::MAX` before.
    record_start: AtomicU64,
    /// Over the take's first blocks: the summed input lag (frames from the input arriving
    /// to being recorded) and how many blocks it sums.
    record_lag: [AtomicU64; 2],
    /// Frames of the take lost because the recorder's ring was full.
    record_dropped: AtomicU64,
    /// Frames from the engine rendering a playhead position to it leaving for the device:
    /// the plug-ins' delay compensation and the master limiter's look-ahead.
    output_delay: AtomicU64,
    /// Which frame each callback began with.
    clock: PlayheadClock,
    /// Over a latency measurement: the summed input lag and the blocks it sums.
    measure_lag: [AtomicU64; 2],
    tap: TrackTap,
}

/// The song frame the last device callback began with, and when that was: from the two, the
/// playhead at any moment nearby, exactly. The position alone moves a block at a time.
/// Written without locks: `turn` is odd while the pair is being changed.
#[derive(Debug)]
struct PlayheadClock {
    epoch: Instant,
    turn: AtomicU64,
    /// An `i64`: at the very start of the song the callback may begin with a few frames
    /// rendered before the position moved there.
    frame: AtomicU64,
    /// Frames from the end of the count-in to the callback, an `i64`: negative while it
    /// counts, `i64::MAX` when playback started without one.
    counted: AtomicU64,
    /// Nanoseconds after `epoch`.
    at: AtomicU64,
}

impl Default for PlayheadClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            turn: AtomicU64::new(0),
            frame: AtomicU64::new(0),
            counted: AtomicU64::new(i64::MAX as u64),
            at: AtomicU64::new(0),
        }
    }
}

impl PlayheadClock {
    /// Notes that a callback that started at `at` begins with `frame`, `counted` frames after
    /// the count-in. Real-time safe; only the audio thread calls it.
    fn set(&self, frame: i64, counted: i64, at: Instant) {
        let nanos = at.saturating_duration_since(self.epoch).as_nanos() as u64;
        self.turn.fetch_add(1, Ordering::SeqCst);
        self.frame.store(frame as u64, Ordering::SeqCst);
        self.counted.store(counted as u64, Ordering::SeqCst);
        self.at.store(nanos, Ordering::SeqCst);
        self.turn.fetch_add(1, Ordering::SeqCst);
    }

    /// The last callback's first frame, its frames after the count-in, and its start; `None`
    /// before any.
    fn get(&self) -> Option<(i64, i64, Instant)> {
        for _ in 0..1_000 {
            let turn = self.turn.load(Ordering::SeqCst);
            let frame = self.frame.load(Ordering::SeqCst) as i64;
            let counted = self.counted.load(Ordering::SeqCst) as i64;
            let nanos = self.at.load(Ordering::SeqCst);
            if turn == 0 {
                return None;
            }
            if turn.is_multiple_of(2) && self.turn.load(Ordering::SeqCst) == turn {
                let at = self.epoch + std::time::Duration::from_nanos(nanos);
                return Some((frame, counted, at));
            }
            std::hint::spin_loop();
        }
        None
    }
}

/// The latest samples of the one track the UI looks at, after its effects and before its
/// fader, both sides averaged: for a spectrum. The audio thread writes round and round
/// without locks; a reader may catch a few samples newer than the rest, which a picture
/// can take.
#[derive(Debug)]
pub struct TrackTap {
    /// The track's index, or `usize::MAX` for none.
    track: AtomicUsize,
    samples: Box<[AtomicU32]>,
    written: AtomicU64,
}

/// Samples a [`TrackTap`] keeps: more than a reader takes, so it reads behind the writer.
const TAP_SAMPLES: usize = 16_384;

impl Default for TrackTap {
    fn default() -> Self {
        Self {
            track: AtomicUsize::new(usize::MAX),
            samples: (0..TAP_SAMPLES).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
        }
    }
}

impl TrackTap {
    /// Picks the track to keep, by its index in the project, or none.
    pub fn listen(&self, track: Option<usize>) {
        self.track
            .store(track.unwrap_or(usize::MAX), Ordering::Relaxed);
    }

    /// Samples written since the engine began.
    #[must_use]
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    /// Fills `out` with the latest samples, oldest first (at most half of what is kept).
    pub fn read(&self, out: &mut [f32]) {
        let start = self.written().wrapping_sub(out.len() as u64);
        for (n, sample) in out.iter_mut().enumerate() {
            let at = start.wrapping_add(n as u64) as usize % TAP_SAMPLES;
            *sample = f32::from_bits(self.samples[at].load(Ordering::Relaxed));
        }
    }

    /// Keeps `track`'s next samples, if it is the one looked at. Real-time safe.
    fn write(&self, track: usize, [left, right]: [&[f32]; 2]) {
        if self.track.load(Ordering::Relaxed) != track {
            return;
        }
        let start = self.written.load(Ordering::Relaxed);
        for (n, (l, r)) in left.iter().zip(right).enumerate() {
            let at = start.wrapping_add(n as u64) as usize % TAP_SAMPLES;
            self.samples[at].store((0.5 * (l + r)).to_bits(), Ordering::Relaxed);
        }
        self.written.store(
            start.wrapping_add(left.len().min(right.len()) as u64),
            Ordering::Release,
        );
    }
}

/// The master's loudness, as the audio thread last measured it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterLoudness {
    /// LUFS over the last 400 ms.
    pub momentary: f32,
    /// LUFS over the last 3 s.
    pub short_term: f32,
    /// Gated LUFS since playback started.
    pub integrated: f32,
    /// RMS over the last 400 ms, dBFS.
    pub rms_db: f32,
    /// Highest true peak since playback started, dBTP.
    pub true_peak_db: f32,
    /// How far the limiter is turning the master down, dB (0 or less).
    pub gain_reduction_db: f32,
}

impl Telemetry {
    /// The latest samples of the track the UI looks at.
    #[must_use]
    pub fn tap(&self) -> &TrackTap {
        &self.tap
    }

    /// The playhead frame the take began at, once its first block is recorded.
    #[must_use]
    pub fn record_start(&self) -> Option<u64> {
        let start = self.record_start.load(Ordering::Acquire);
        (start != u64::MAX).then_some(start)
    }

    /// The take's mean input lag, in frames: how long its input waited before being
    /// recorded. 0 before any block.
    #[must_use]
    pub fn record_lag(&self) -> f64 {
        let count = self.record_lag[1].load(Ordering::Relaxed);
        if count == 0 {
            return 0.0;
        }
        self.record_lag[0].load(Ordering::Relaxed) as f64 / count as f64
    }

    /// The mean input lag over the latency measurement, in frames (0 before any block).
    #[must_use]
    pub fn measure_lag(&self) -> f64 {
        let count = self.measure_lag[1].load(Ordering::Relaxed);
        if count == 0 {
            return 0.0;
        }
        self.measure_lag[0].load(Ordering::Relaxed) as f64 / count as f64
    }

    /// Frames of the take lost to a full ring.
    #[must_use]
    pub fn record_dropped(&self) -> u64 {
        self.record_dropped.load(Ordering::Relaxed)
    }

    /// Frames from rendering a position to sending it to the device: plug-in delay
    /// compensation plus the master limiter's look-ahead.
    #[must_use]
    pub fn output_delay(&self) -> u64 {
        self.output_delay.load(Ordering::Relaxed)
    }

    /// Blocks the monitored input played as silence so far, because it ran short.
    #[must_use]
    pub fn input_short_blocks(&self) -> u64 {
        self.input_short.load(Ordering::Relaxed)
    }

    /// Input frames skipped so far, to keep monitoring's lag bounded.
    #[must_use]
    pub fn input_skipped_frames(&self) -> u64 {
        self.input_skipped.load(Ordering::Relaxed)
    }

    /// Playhead, in frames from the project start.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.position.load(Ordering::Acquire)
    }

    /// Whether the transport is running.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    /// Left and right master peaks since the last call, and resets them.
    pub fn take_master_peak(&self) -> [f32; 2] {
        take(&self.master_peak)
    }

    /// The master's loudness meters.
    #[must_use]
    pub fn loudness(&self) -> MasterLoudness {
        let [
            momentary,
            short_term,
            integrated,
            rms_db,
            true_peak_db,
            gain_reduction_db,
        ] = self
            .loudness
            .each_ref()
            .map(|value| f32::from_bits(value.load(Ordering::Relaxed)));
        MasterLoudness {
            momentary,
            short_term,
            integrated,
            rms_db,
            true_peak_db,
            gain_reduction_db,
        }
    }

    fn publish_loudness(&self, meter: &Loudness, limiter: &Limiter) {
        let reading = meter.reading();
        for (slot, value) in self.loudness.iter().zip([
            reading.momentary,
            reading.short_term,
            reading.integrated,
            reading.rms_db,
            reading.true_peak_db,
            limiter.gain_reduction_db(),
        ]) {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
    }

    /// Highest audio-thread load since the last call (1.0 = the whole deadline), and resets it.
    pub fn take_load(&self) -> f32 {
        f32::from_bits(self.load.swap(0, Ordering::AcqRel))
    }

    /// Callbacks that missed their deadline, plus device xruns.
    #[must_use]
    pub fn xruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed) + self.xruns.load(Ordering::Relaxed)
    }

    /// Records a device xrun (called by the audio backend's error callback).
    pub fn report_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }
}

fn raise_pair(peaks: &[AtomicU32; 2], values: [f32; 2]) {
    raise(&peaks[0], values[0]);
    raise(&peaks[1], values[1]);
}

fn take(peaks: &[AtomicU32; 2]) -> [f32; 2] {
    peaks
        .each_ref()
        .map(|peak| f32::from_bits(peak.swap(0, Ordering::AcqRel)))
}

/// Raises an `f32` peak stored as bits. Bits of non-negative floats order like the floats.
fn raise(peak: &AtomicU32, value: f32) {
    if value.is_finite() && value > 0.0 {
        peak.fetch_max(value.to_bits(), Ordering::AcqRel);
    }
}

/// Per-track meter levels, written by the audio thread.
#[derive(Debug)]
pub struct TrackMeters {
    peaks: Box<[[AtomicU32; 2]]>,
    /// Where each track's sampler is in its sample, a fraction as `f32` bits; NaN when silent.
    playheads: Box<[AtomicU32]>,
}

impl TrackMeters {
    fn new(tracks: usize) -> Self {
        Self {
            peaks: (0..tracks).map(|_| Default::default()).collect(),
            playheads: (0..tracks)
                .map(|_| AtomicU32::new(f32::NAN.to_bits()))
                .collect(),
        }
    }

    /// Left and right peaks of a track since the last call, after its fader and pan, and
    /// resets them. Indices follow the project's tracks as of the last
    /// [`EngineHandle::set_project`].
    pub fn take(&self, track: usize) -> [f32; 2] {
        self.peaks.get(track).map_or([0.0; 2], take)
    }

    /// Where the newest note of a track's sampler is in its sample, as a fraction of its
    /// length; `None` when it is silent.
    pub fn sample_playhead(&self, track: usize) -> Option<f32> {
        let at = f32::from_bits(self.playheads.get(track)?.load(Ordering::Relaxed));
        at.is_finite().then_some(at)
    }

    fn set_playhead(&self, track: usize, at: Option<f32>) {
        if let Some(playhead) = self.playheads.get(track) {
            playhead.store(at.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
        }
    }
}

/// Where a track's synth comes from when a program is swapped in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The synth now at this index keeps playing; release its notes if `release`.
    Keep { index: usize, release: bool },
    /// A new synth arrives with the program.
    New,
    /// The track makes no sound.
    Silent,
}

#[derive(Clone, Debug)]
struct TrackProgram {
    /// What its clips move besides notes.
    controls: crate::controls::Controlled,
    gain: f32,
    pan_left: f32,
    pan_right: f32,
    /// The gain per side the audio thread is playing at, gliding to volume times pan.
    current: [f32; 2],
    /// This track's index in the previous program, to carry its glide over.
    same_track: Option<usize>,
    /// Its audio clips fading out from where playback left them (stop, loop, jump): the
    /// frame they continue from, and frames faded so far.
    tail: Option<(u64, u32)>,
    /// Its audio clips fading in where playback resumed mid-clip: that frame, and frames
    /// faded so far.
    head: Option<(u64, u32)>,
    /// What the previous program played here, fading out under this one's when an edit
    /// changed it (another tempo, a stretched file now ready): the frame it continues from
    /// and frames faded so far. Its regions stay until this program is freed.
    was: Option<(u64, u32)>,
    was_audio: Vec<crate::audio_clips::AudioRegion>,
    /// Waits for the project's slowest plugin (see [`crate::latency`]).
    delay: crate::latency::Delay,
    settings: Option<InstrumentSpec>,
    /// Audio clips, on an audio track.
    audio: Vec<crate::audio_clips::AudioRegion>,
    source: Source,
    /// The track's effects, and the previous program's chain to keep for them, if any.
    effects: Vec<justice_core::Effect>,
    keep_chain: Option<usize>,
    /// The track's automation, which changes `settings`, `effects` and these.
    automation: crate::automation::Automated,
    volume_db: f32,
    pan: f32,
    audible: bool,
    /// A return track: it plays what tracks send it, after them.
    bus: bool,
    /// A group track: it plays what its members play into it.
    group: bool,
    /// The place of the group it plays into; none for the master.
    into: Option<usize>,
    sends: Vec<crate::sends::SendTap>,
    /// It plays the audio input through itself, on top of its clips.
    monitors: bool,
    /// The input it hears then, if not the feed's own.
    input: Option<TrackInput>,
    /// Its compressors' sidechains (`crate::sidechain`).
    links: Vec<crate::sidechain::Link>,
}

/// Everything the audio thread plays, built on the UI thread.
struct State {
    tracks: Vec<TrackProgram>,
    synths: Vec<Option<Box<InstrumentPlayer>>>,
    /// Effect chains, by track; `None` for a track without effects.
    chains: Vec<Option<Box<crate::effects::EffectChain>>>,
    events: Vec<ScheduledEvent>,
    /// Every note as one span, by start frame: what sounds at a given position.
    spans: Vec<NoteSpan>,
    /// The most any event is moved late by swing or its offset, in frames.
    swing_reach: u64,
    /// The song's time: automation's tick, the metronome's beats, the plug-ins' tempo.
    map: Arc<justice_core::TempoMap>,
    rate: SampleRate,
    master_gain: f32,
    limiter_enabled: bool,
    limiter_ceiling_db: f32,
    /// The master's automation, which moves `master_gain` and `limiter_enabled`.
    master_automation: crate::automation::MasterAutomated,
    /// The master's effects, before its volume and limiter (`None` without any), and their
    /// settings now.
    master_chain: Option<Box<crate::effects::EffectChain>>,
    master_effects: Vec<justice_core::Effect>,
    /// The previous program's master chain plays on, with these settings.
    keep_master_chain: bool,
    meters: Arc<TrackMeters>,
    /// The returns' inputs, by track index (empty for other tracks).
    inputs: Vec<[Vec<f32>; 2]>,
    /// Track places in the order they render: sidechain sources before their readers.
    order: Vec<usize>,
    /// The sidechain sources' sound this block.
    bank: crate::sidechain::KeyBank,
    /// The metronome waits for the plugins' latency like the tracks.
    click_delay: crate::latency::Delay,
    nyquist: f64,
    /// The project's tempo and metre at the engine's rate, for plugins.
    transport: crate::plugin::Transport,
}

/// Which tracks [`LivePlayer::chase`] restarts notes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chase {
    /// Every track: playback starts or jumps.
    All,
    /// Tracks whose notes a new program released, and new tracks.
    Restarted,
}

/// A note from its note-on to its note-off, for chasing notes that started earlier.
#[derive(Clone, Copy, Debug)]
struct NoteSpan {
    on: u64,
    off: u64,
    track_index: usize,
    note_id: NoteId,
    pitch: u8,
    velocity: u8,
    /// Its note-on, for its chance.
    event: ScheduledEvent,
}

/// Pairs each note-on with its note-off. Runs on the UI thread with each new program.
fn note_spans(events: &[ScheduledEvent]) -> Vec<NoteSpan> {
    let mut open = std::collections::HashMap::new();
    let mut spans = Vec::new();
    for event in events {
        match event.kind {
            EventKind::NoteOn {
                note_id,
                pitch,
                velocity,
            } => {
                open.insert((event.track_index, note_id), spans.len());
                spans.push(NoteSpan {
                    on: event.frame,
                    off: u64::MAX,
                    track_index: event.track_index,
                    note_id,
                    pitch,
                    velocity,
                    event: *event,
                });
            }
            EventKind::NoteOff { note_id, .. } => {
                if let Some(index) = open.remove(&(event.track_index, note_id)) {
                    spans[index].off = event.frame;
                }
            }
        }
    }
    // Events are sorted by frame, so the spans are sorted by start already.
    spans
}

/// How many live notes can wait for their frame at once; more are played at once.
const LIVE_QUEUE: usize = 128;

/// A live note on its way to the audio thread.
#[derive(Clone, Copy, Debug)]
struct LiveNote {
    track: usize,
    pitch: u8,
    velocity: u8,
    /// When the key went down or up.
    at: Instant,
}

/// A live note waiting for its frame in the output.
#[derive(Clone, Copy, Debug)]
struct PendingNote {
    track: usize,
    pitch: u8,
    velocity: u8,
    /// The device frame (frames written since the player started) it plays at.
    frame: u64,
}

enum Command {
    /// Plays from a frame, counting in first if asked.
    Play {
        from: u64,
        seq: u64,
        count: Option<CountIn>,
        /// Clicks over the song, the metronome on or off, up to this frame.
        clicked: u64,
    },
    Stop {
        seq: u64,
    },
    /// Loop between two frames, or stop looping.
    Loop(Option<(u64, u64)>),
    Swap(Box<State>),
    /// A note played live (computer keyboard, piano roll keys, MIDI): on with a velocity,
    /// off with velocity 0, stamped with when it arrived.
    Live(LiveNote),
    /// A wheel, pedal or knob moved live: the track, the control and where to.
    Control(usize, Control, f32),
    /// The metronome on or off.
    Metronome(bool),
    /// One metronome click now, whether playing or not (tap tempo); `true` for the
    /// downbeat's higher click.
    Click(bool),
    /// Plays a sample from its start on the output, over everything else, or stops the one
    /// playing (`None`).
    Preview(Option<Arc<SampleBuffer>>),
    /// The audio input for monitored tracks, or none.
    Input(Option<Box<InputFeed>>),
    /// Starts recording a take into a recorder, or ends it (`None`).
    Record(Option<Box<Recorder>>),
    /// Starts a latency measurement, or ends it (`None`).
    Measure(Option<Box<Measurer>>),
}

/// A count-in: clicks before the song starts.
#[derive(Clone, Copy, Debug)]
struct CountIn {
    beats: u32,
    per_bar: u32,
    beat_frames: f64,
    /// Frames before the first click: the song starts at the start of a block, where a plain
    /// play starts it, so it sounds and records the same.
    lead: u64,
    /// Its length, whole blocks, and how much of it has played.
    length: u64,
    done: u64,
    /// The next beat to click.
    next: u32,
}

impl CountIn {
    fn new(beats: u32, per_bar: u32, beat_frames: f64) -> Self {
        let clicks = (f64::from(beats) * beat_frames).round() as u64;
        let length = clicks.next_multiple_of(INTERNAL_BLOCK_FRAMES as u64);
        Self {
            beats,
            per_bar,
            beat_frames,
            lead: length - clicks,
            length,
            done: 0,
            next: 0,
        }
    }

    fn left(&self) -> u64 {
        self.length - self.done
    }

    /// The next beat that starts in the coming block: its offset there, and whether it is a
    /// bar's first.
    fn next_in_block(&mut self) -> Option<(usize, bool)> {
        if self.next >= self.beats {
            return None;
        }
        let frame = self.lead + (f64::from(self.next) * self.beat_frames).round() as u64;
        let offset = frame.checked_sub(self.done)?;
        if offset >= INTERNAL_BLOCK_FRAMES as u64 {
            return None;
        }
        // Bars end where the song starts: one cut short is the first.
        let downbeat = (self.beats - self.next).is_multiple_of(self.per_bar);
        self.next += 1;
        Some((offset as usize, downbeat))
    }
}

/// Blocks over which a take's input lag is averaged.
const RECORD_LAG_BLOCKS: u64 = 256;

/// A take being recorded: the input, block by block while playing, into a ring a writer
/// thread empties into a file. Built on the UI thread; the audio thread only pushes.
pub struct Recorder {
    /// What each of its files gets.
    lanes: Vec<Lane>,
    /// Whether the first block went in (and its playhead was stamped).
    started: bool,
    /// Whether playback keeps looping while it records (each pass a take): the file
    /// stays one unbroken recording, cut into passes where the loop wrapped.
    loops: bool,
    /// Frames of silence left out where the input came late.
    left_out: u64,
    /// How late the input was before that.
    usual: u64,
}

/// What one file of a take gets: a track's input, or the feed's own (`None`), `width` samples
/// a frame.
struct Lane {
    ring: Producer<f32>,
    input: Option<TrackInput>,
    width: usize,
}

impl Recorder {
    /// A take of `width` (1 or 2) samples a frame of the feed's own input into `ring`.
    #[must_use]
    pub fn new(ring: Producer<f32>, width: usize) -> Box<Self> {
        Self::onto(vec![(ring, None, width)])
    }

    /// A take of several inputs at once, each into its ring, `width` (1 or 2) samples a
    /// frame: a track's own, or the feed's (`None`). All start on the same frame, and lose
    /// the same ones if the disk cannot follow, so they stay in step.
    #[must_use]
    pub fn onto(lanes: Vec<(Producer<f32>, Option<TrackInput>, usize)>) -> Box<Self> {
        let lanes = lanes.into_iter().map(|(ring, input, width)| Lane {
            ring,
            input,
            width: width.clamp(1, 2),
        });
        Box::new(Self {
            lanes: lanes.collect(),
            started: false,
            loops: false,
            left_out: 0,
            usual: 0,
        })
    }

    /// The same, recording while playback loops: pass after pass into one file. Wraps
    /// happen where the loop ends, so pass `k` starts `loop_end - start + k * length`
    /// frames into the file, `start` being the playhead at its first block.
    #[must_use]
    pub fn looping(mut self: Box<Self>) -> Box<Self> {
        self.loops = true;
        self
    }

    /// Records one block of input at playhead `position`, `lag` frames after it arrived.
    /// A full ring drops the block whole and counts it. Real-time safe.
    ///
    /// A burst that came late is heard late, after a silence, but recorded without it: the
    /// sound goes on unbroken, as it was played. When the input really lost frames, which the
    /// feed knows once it has learned anew how far ahead the input runs, their time is put in
    /// as silence then.
    fn record(&mut self, input: &InputFeed, position: u64, lag: u64, telemetry: &Telemetry) {
        if !self.started {
            self.started = true;
            telemetry.record_start.store(position, Ordering::Release);
        }
        if input.dry {
            self.left_out += INTERNAL_BLOCK_FRAMES as u64;
            return;
        }
        if self.left_out == 0 {
            self.usual = lag;
        }
        let late = lag.saturating_sub(self.usual);
        let lost = self.left_out.saturating_sub(late);
        // Less is the feed's rounding.
        if lost >= LOST_FRAMES && self.silence(lost) {
            self.left_out -= lost;
        }
        let lag = lag.saturating_sub(self.left_out);
        if telemetry.record_lag[1].load(Ordering::Relaxed) < RECORD_LAG_BLOCKS {
            telemetry.record_lag[0].fetch_add(lag, Ordering::Relaxed);
            telemetry.record_lag[1].fetch_add(1, Ordering::Relaxed);
        }
        let full = |lane: &Lane| lane.ring.slots() < INTERNAL_BLOCK_FRAMES * lane.width;
        if self.lanes.iter().any(full) {
            telemetry
                .record_dropped
                .fetch_add(INTERNAL_BLOCK_FRAMES as u64, Ordering::Relaxed);
            return;
        }
        let heard = input.whole();
        for lane in &mut self.lanes {
            let sides = heard.sides(lane.input);
            for frame in 0..INTERNAL_BLOCK_FRAMES {
                // A channel the device lacks records silence: the take keeps its length.
                let [left, right] = sides.map_or([0.0; 2], |sides| sides.map(|s| s[frame]));
                let _ = lane.ring.push(left);
                if lane.width == 2 {
                    let _ = lane.ring.push(right);
                }
            }
        }
    }
}

impl Recorder {
    /// Puts `frames` of silence into every file, if all have room. Real-time safe.
    fn silence(&mut self, frames: u64) -> bool {
        let frames = frames as usize;
        let room = |lane: &Lane| lane.ring.slots() >= (frames + INTERNAL_BLOCK_FRAMES) * lane.width;
        if !self.lanes.iter().all(room) {
            return false;
        }
        for lane in &mut self.lanes {
            for _ in 0..frames * lane.width {
                let _ = lane.ring.push(0.0);
            }
        }
        true
    }
}

/// Fewer frames than this missing from the input are its timing's play, not a loss.
const LOST_FRAMES: u64 = INTERNAL_BLOCK_FRAMES as u64 / 2;

/// The audio input as monitored tracks hear it: the ring the input device fills, read a
/// block at a time. Built on the UI thread with everything it needs, so the audio thread
/// never allocates for it.
pub struct InputFeed {
    ring: Consumer<f32>,
    /// Samples per frame in the ring: the device's channels that are open.
    width: usize,
    /// What a track that chose no input of its own hears.
    own: TrackInput,
    /// Frames to gather before playing, and to come back to after skipping: what monitoring
    /// lags by, at least the input device's burst.
    target: usize,
    /// More than this many frames waiting are skipped down to `target`.
    high_water: usize,
    /// Whether enough has gathered to play; after running dry it gathers `target` again.
    primed: bool,
    /// The current block of input, per channel.
    block: Box<[[f32; INTERNAL_BLOCK_FRAMES]]>,
    /// Whether `block` is silence because the input, which did play, ran dry.
    dry: bool,
    /// Frames of `block` already played.
    read: usize,
    /// How long the current block waited, frames: when, on average, its frames arrived,
    /// against the frames rendered since. See [`InputFeed::pull`].
    lag: u64,
    /// Frames taken from the ring (played or skipped), and frames rendered, since the feed
    /// began.
    consumed: u64,
    rendered: u64,
    /// Where the device's own stream was at the start of this callback, in `rendered`'s
    /// count: behind it by what was left over of the last block.
    callback: i64,
    /// How many frames ahead of the output the input runs when its bursts are on time: the
    /// mark lags are counted from. `None` before the first block. See [`OnTime`].
    ahead: Option<f64>,
    seen: OnTime,
}

/// A stretch of the input, for the tracks that hear it.
#[derive(Clone, Copy)]
struct Heard<'a> {
    block: &'a [[f32; INTERNAL_BLOCK_FRAMES]],
    own: TrackInput,
    from: usize,
    to: usize,
}

impl<'a> Heard<'a> {
    /// What a track with `input` hears, per side; a mono input on both. None when it is off
    /// or the device has no such channel.
    fn sides(self, input: Option<TrackInput>) -> Option<[&'a [f32]; 2]> {
        let (left, right) = match input.unwrap_or(self.own) {
            TrackInput::Off => return None,
            TrackInput::Mono(one) => (one, one),
            TrackInput::Stereo(first) => (first, first.saturating_add(1)),
        };
        let side = |channel: u16| Some(&self.block.get(usize::from(channel))?[self.from..self.to]);
        Some([side(left)?, side(right)?])
    }
}

/// Finds how far ahead the input runs when its bursts are on time, from how far ahead it
/// was in each output callback.
///
/// The input's and the output's threads wake together, so a burst lands before, during or
/// after the callback it was due by, while its frames come back exactly as late. During a
/// callback counts as before it: frames are counted against where the callback started. A
/// burst after it shows a burst less, so the most seen is the truth, but for an output
/// callback that itself ran late and saw a burst too many: a level counts only once
/// [`CONFIRM`] callbacks within a window reached it.
///
/// The mark does not fall by itself: that would drift takes. When the input ran dry it may
/// have lost frames (or run on a slower clock), so the next whole window sets it anew.
#[derive(Debug)]
struct OnTime {
    /// The most ahead this callback has been.
    callback: Option<f64>,
    /// The highest levels of this window's callbacks, highest first.
    top: [f64; CONFIRM],
    /// When the window ends, in rendered frames.
    until: u64,
    /// The window's end sets the mark, lower too.
    relearn: bool,
}

const CONFIRM: usize = 3;
/// A window of [`OnTime`], in frames: two seconds at 48 kHz.
const ON_TIME_WINDOW: u64 = 96_000;

impl OnTime {
    fn new() -> Self {
        Self {
            callback: None,
            top: [f64::NEG_INFINITY; CONFIRM],
            until: ON_TIME_WINDOW,
            relearn: true,
        }
    }

    /// Learns the mark anew from the next whole window. Real-time safe.
    fn restart(&mut self, rendered: u64) {
        // What was seen before says nothing of now, also when it was still learning.
        self.top = [f64::NEG_INFINITY; CONFIRM];
        if self.relearn {
            self.until = self.until.max(rendered + ON_TIME_WINDOW / 4);
        } else {
            self.relearn = true;
            self.until = rendered + ON_TIME_WINDOW;
        }
    }

    /// Ends a callback, moving `ahead` if what was seen says so. Real-time safe.
    fn end_callback(&mut self, rendered: u64, ahead: &mut Option<f64>) {
        let Some(level) = self.callback.take() else {
            return;
        };
        if let Some(at) = self.top.iter().position(|top| level > *top) {
            self.top[at..].rotate_right(1);
            self.top[at] = level;
        }
        let confirmed = self.top[CONFIRM - 1];
        if confirmed.is_finite() && ahead.is_none_or(|ahead| confirmed > ahead) {
            *ahead = Some(confirmed);
        }
        if rendered >= self.until {
            if self.relearn && confirmed.is_finite() {
                *ahead = Some(confirmed);
                self.relearn = false;
            }
            self.top = [f64::NEG_INFINITY; CONFIRM];
            self.until = rendered + ON_TIME_WINDOW;
        }
    }
}

impl InputFeed {
    /// The input in `ring`, `width` samples to a frame (a mono input, or one whose first two
    /// channels are heard; see [`InputFeed::hearing`]), lagging by about `target`
    /// frames: the input device's buffer, so it plays smoothly although it arrives in
    /// bursts. More than twice that waiting (devices on separate clocks drift) is skipped.
    #[must_use]
    pub fn new(ring: Consumer<f32>, width: usize, target: usize) -> Box<Self> {
        let target = target.max(INTERNAL_BLOCK_FRAMES);
        let width = width.max(1);
        Box::new(Self {
            ring,
            width,
            own: if width == 1 {
                TrackInput::Mono(0)
            } else {
                TrackInput::Stereo(0)
            },
            target,
            high_water: 2 * target + INTERNAL_BLOCK_FRAMES,
            primed: false,
            block: vec![[0.0; INTERNAL_BLOCK_FRAMES]; width].into_boxed_slice(),
            dry: false,
            read: 0,
            lag: 0,
            consumed: 0,
            rendered: 0,
            callback: 0,
            ahead: None,
            seen: OnTime::new(),
        })
    }

    /// The same, a track without an input of its own hearing `own`.
    #[must_use]
    pub fn hearing(mut self: Box<Self>, own: TrackInput) -> Box<Self> {
        self.own = own;
        self
    }

    /// The current block, whole.
    fn whole(&self) -> Heard<'_> {
        Heard {
            block: &self.block,
            own: self.own,
            from: 0,
            to: INTERNAL_BLOCK_FRAMES,
        }
    }

    /// An output callback starts, with `left` frames of the last block still to play.
    fn start_callback(&mut self, left: usize) {
        self.seen.end_callback(self.rendered, &mut self.ahead);
        self.callback = self.rendered as i64 - left as i64;
    }

    /// Takes the next block from the ring, or silence while too little has arrived; skips
    /// what piled up past `high_water`. Counts both in `telemetry`. Real-time safe.
    ///
    /// The lag: how far ahead the input runs when its bursts are on time (see [`OnTime`]),
    /// which skipping and running dry leave be, less how far taking has fallen behind
    /// rendering. A latency measurement and a take thus count the same lag, however the
    /// bursts fell.
    fn pull(&mut self, telemetry: &Telemetry) {
        self.read = 0;
        let width = self.width;
        let waiting = self.ring.slots() / width;
        // Delivered less played when this callback started.
        let now = ((self.consumed + waiting as u64) as i64 - self.callback) as f64;
        self.seen.callback = Some(self.seen.callback.map_or(now, |seen| seen.max(now)));
        let ahead = *self.ahead.get_or_insert(now);
        self.rendered += INTERNAL_BLOCK_FRAMES as u64;
        if waiting > self.high_water {
            let skip = waiting - self.target;
            if let Ok(chunk) = self.ring.read_chunk(skip * width) {
                chunk.commit_all();
                self.consumed += skip as u64;
                telemetry
                    .input_skipped
                    .fetch_add(skip as u64, Ordering::Relaxed);
            }
        }
        let waiting = self.ring.slots() / width;
        if !self.primed && waiting >= self.target {
            self.primed = true;
        }
        if !self.primed || waiting < INTERNAL_BLOCK_FRAMES {
            if self.primed {
                // Ran dry: gather again rather than play in crumbs, and learn anew how
                // far ahead the input runs.
                self.primed = false;
                self.seen.restart(self.rendered);
                telemetry.input_short.fetch_add(1, Ordering::Relaxed);
            }
            for channel in &mut self.block {
                channel.fill(0.0);
            }
            self.lag = self.target as u64;
            self.dry = self.consumed > 0;
            return;
        }
        self.dry = false;
        let taken_at = self.consumed;
        let Ok(chunk) = self.ring.read_chunk(INTERNAL_BLOCK_FRAMES * width) else {
            return;
        };
        let (first, second) = chunk.as_slices();
        for (index, &sample) in first.iter().chain(second).enumerate() {
            self.block[index % width][index / width] = sample;
        }
        chunk.commit_all();
        self.consumed += INTERNAL_BLOCK_FRAMES as u64;
        // This block's first frame arrived, on average, when `ahead` frames fewer had been
        // rendered than its index: the lag to now (the block's own start).
        let rendered = (self.rendered - INTERNAL_BLOCK_FRAMES as u64) as f64;
        self.lag = (rendered - (taken_at as f64 - ahead)).round().max(0.0) as u64;
    }

    /// The next `frames` frames of the current block.
    fn take(&mut self, frames: usize) -> Heard<'_> {
        let start = self.read.min(INTERNAL_BLOCK_FRAMES);
        let end = (start + frames).min(INTERNAL_BLOCK_FRAMES);
        self.read = end;
        Heard {
            from: start,
            to: end,
            ..self.whole()
        }
    }
}

/// What the audio thread is done with, for the UI thread to free.
#[expect(dead_code, reason = "held only so that the UI thread drops them")]
enum Garbage {
    State(Box<State>),
    Preview(Arc<SampleBuffer>),
    Input(Box<InputFeed>),
    Recorder(Box<Recorder>),
    Measurer(Box<Measurer>),
}

/// A latency measurement: a test signal played on the output, straight after the master,
/// while the input is recorded from the same block on. Where the signal turns up in the
/// recording, less the input's lag in the engine, is the devices' round trip. Built on the
/// UI thread; the audio thread only reads the signal and pushes.
pub struct Measurer {
    signal: Box<[f32]>,
    played: usize,
    ring: Producer<f32>,
}

impl Measurer {
    /// Plays `signal` (mono, on both sides) and records the input's first channel into
    /// `ring`, until it is taken away.
    #[must_use]
    pub fn new(signal: Box<[f32]>, ring: Producer<f32>) -> Box<Self> {
        Box::new(Self {
            signal,
            played: 0,
            ring,
        })
    }
}

/// Level of a preview: a centred track's (its equal-power pan), so a sample previews as
/// loud as it plays on a track at 0 dB.
const PREVIEW_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// The metronome's click: a short sine burst with a fast exponential decay.
#[derive(Clone, Copy, Debug, Default)]
struct Click {
    phase: f32,
    step: f32,
    level: f32,
    decay: f32,
}

impl Click {
    /// Level of a click at its start: clearly audible over a mix, well short of clipping.
    const LEVEL: f32 = 0.35;

    fn start(&mut self, downbeat: bool, sample_rate: f32) {
        let hz = if downbeat { 1_760.0 } else { 1_320.0 };
        self.phase = 0.0;
        self.step = std::f32::consts::TAU * hz / sample_rate;
        self.level = if downbeat {
            Self::LEVEL
        } else {
            Self::LEVEL * 0.7
        };
        // Down by 60 dB in about 40 ms.
        self.decay = (-6.9 / (0.040 * sample_rate)).exp();
    }

    fn is_sounding(&self) -> bool {
        self.level > 1.0e-4
    }

    fn next(&mut self) -> f32 {
        let sample = self.phase.sin() * self.level;
        self.phase = (self.phase + self.step) % std::f32::consts::TAU;
        self.level *= self.decay;
        sample
    }
}

/// Note ids for live notes, one per pitch, above any id a project allocates.
const LIVE_NOTE_BASE: u64 = u64::MAX - 256;

fn live_note_id(pitch: u8) -> NoteId {
    NoteId::new(LIVE_NOTE_BASE + u64::from(pitch))
}

fn is_live_note(id: NoteId) -> bool {
    id.get() >= LIVE_NOTE_BASE
}

/// What the previous program looked like, to decide what the next one can reuse.
#[derive(Clone, Debug, PartialEq)]
struct TrackSummary {
    id: TrackId,
    /// [`InstrumentSpec::shape`]: a player is reused only for the same shape.
    shape: Option<(u8, u8)>,
    schedule: u64,
    /// [`crate::effects::chain_shape`]: a chain is reused only for the same effects.
    chain: u64,
    /// The plugin instrument's slot: a player is reused only for the same plugin.
    plugin: Option<usize>,
}

/// The UI side of the live engine.
pub struct EngineHandle {
    commands: Producer<Command>,
    garbage: Consumer<Garbage>,
    telemetry: Arc<Telemetry>,
    meters: Arc<TrackMeters>,
    sample_rate: SampleRate,
    previous: Vec<TrackSummary>,
    /// The shape of the master's effects as last sent; `None` without any.
    previous_master: Option<u64>,
    /// The song's time, as last sent: ticks to frames and back.
    map: Arc<justice_core::TempoMap>,
    /// Drum-pad samples, decoded at the engine's rate.
    samples: SampleCache,
    /// Running plugins, by device.
    plugins: crate::plugin::PluginSlots,
    /// Last transport command sent, and where it put the playhead.
    sent: u64,
    requested: u64,
}

impl EngineHandle {
    /// Creates a handle and the player to run on the audio thread, at the device's rate.
    #[must_use]
    pub fn new(sample_rate: SampleRate) -> (Self, LivePlayer) {
        Self::with_telemetry(sample_rate, Arc::new(Telemetry::default()))
    }

    /// Like [`EngineHandle::new`], publishing into existing telemetry: an audio backend's
    /// error callback can hold it before the engine exists.
    #[must_use]
    pub fn with_telemetry(
        sample_rate: SampleRate,
        telemetry: Arc<Telemetry>,
    ) -> (Self, LivePlayer) {
        let (commands, command_rx) = RingBuffer::new(COMMAND_CAPACITY);
        let (garbage_tx, garbage) = RingBuffer::new(GARBAGE_CAPACITY);
        let meters = Arc::new(TrackMeters::new(0));
        let empty = Box::new(State {
            tracks: Vec::new(),
            synths: Vec::new(),
            chains: Vec::new(),
            events: Vec::new(),
            spans: Vec::new(),
            swing_reach: 0,
            map: Arc::new(justice_core::TempoMap::from_changes(
                &[(0, justice_core::Tempo::default())],
                &[(0, justice_core::TimeSignature::default())],
            )),
            rate: SampleRate::default(),
            master_gain: 1.0,
            limiter_enabled: false,
            limiter_ceiling_db: DEFAULT_CEILING_DB,
            master_automation: crate::automation::MasterAutomated::default(),
            master_chain: None,
            master_effects: Vec::new(),
            keep_master_chain: false,
            meters: meters.clone(),
            inputs: Vec::new(),
            order: Vec::new(),
            bank: crate::sidechain::KeyBank::default(),
            click_delay: crate::latency::Delay::default(),
            nyquist: sample_rate.nyquist(),
            transport: crate::plugin::Transport::default(),
        });
        let player = LivePlayer {
            commands: command_rx,
            garbage: garbage_tx,
            telemetry: telemetry.clone(),
            state: empty,
            playing: false,
            count: None,
            counted: None,
            position: 0,
            pass: 0,
            next_event: 0,
            loop_range: None,
            metronome: false,
            clicked: 0,
            click: Click::default(),
            tap_click: Click::default(),
            preview: None,
            preview_limiter: Limiter::new(sample_rate.as_f64() as f32, DEFAULT_CEILING_DB),
            limiter: Limiter::new(sample_rate.as_f64() as f32, DEFAULT_CEILING_DB),
            loudness: Loudness::new(sample_rate.as_f64() as f32),
            left: [0.0; INTERNAL_BLOCK_FRAMES],
            right: [0.0; INTERNAL_BLOCK_FRAMES],
            track_buf: [0.0; INTERNAL_BLOCK_FRAMES],
            effect_buf: [[0.0; INTERNAL_BLOCK_FRAMES]; 2],
            read: INTERNAL_BLOCK_FRAMES,
            sample_rate: sample_rate.as_f64(),
            master_current: 1.0,
            glide: justice_dsp::smooth::coefficient(sample_rate.as_f64() as f32),
            stop_fade: (crate::audio_clips::STOP_FADE_SECONDS * sample_rate.as_f64()).round()
                as u32,
            delay_buf: [[0.0; INTERNAL_BLOCK_FRAMES]; 2],
            send_buf: [[0.0; INTERNAL_BLOCK_FRAMES]; 2],
            programs: 0,
            input: None,
            recorder: None,
            measurer: None,
            live: VecDeque::with_capacity(LIVE_QUEUE),
            last_callback: None,
            rendered: 0,
        };
        let handle = Self {
            commands,
            garbage,
            telemetry,
            meters,
            sample_rate,
            previous: Vec::new(),
            previous_master: None,
            map: Arc::new(justice_core::TempoMap::from_changes(
                &[(0, justice_core::Tempo::default())],
                &[(0, justice_core::TimeSignature::default())],
            )),
            samples: {
                let mut samples = SampleCache::new(sample_rate.get());
                samples.defer_processing();
                samples
            },
            plugins: crate::plugin::PluginSlots::new(),
            sent: 0,
            requested: 0,
        };
        (handle, player)
    }

    /// The rate the engine runs at: the device's, which may differ from the project's.
    #[must_use]
    pub fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    /// Telemetry from the audio thread.
    #[must_use]
    pub fn telemetry(&self) -> &Telemetry {
        &self.telemetry
    }

    /// Track meters for the current program.
    #[must_use]
    pub fn meters(&self) -> &TrackMeters {
        &self.meters
    }

    /// Playhead, in ticks. Until the audio thread applies the last play or stop, this is where
    /// that command put it, so the playhead never shows a stale position.
    #[must_use]
    pub fn position_ticks(&self) -> f64 {
        let frames = if self.is_caught_up() {
            self.telemetry.position()
        } else {
            self.requested
        };
        self.map
            .frame_to_tick_exact(frames as f64, self.sample_rate)
    }

    /// The tick that was being sent to the device at `at`, a moment near now, not rounded to
    /// a block; what is heard then left a device buffer and the output delay earlier. Not
    /// wrapped round a loop; during a count-in, where the song will start. `None` before the
    /// audio thread applied the last play or stop.
    #[must_use]
    pub fn playhead_at(&self, at: Instant) -> Option<f64> {
        let (frame, counted, since) = self.clock_at(at)?;
        let mut frames = frame as f64 + since;
        if counted < 0 {
            frames = frames.max((frame - counted) as f64);
        }
        Some(self.map.frame_to_tick_exact(frames, self.sample_rate))
    }

    /// The seconds of count-in that were left at `at`, a moment near now: by the same clock as
    /// [`EngineHandle::playhead_at`]. `None` when nothing was being counted then.
    #[must_use]
    pub fn count_left_at(&self, at: Instant) -> Option<f64> {
        let (_, counted, since) = self.clock_at(at)?;
        if counted == i64::MAX {
            return None;
        }
        let left = -(counted as f64 + since) / self.sample_rate.as_f64();
        (left > 0.0).then_some(left)
    }

    /// What the last callback began with (see [`PlayheadClock`]), and the frames from then to
    /// `at`. `None` before the audio thread applied the last play or stop.
    fn clock_at(&self, at: Instant) -> Option<(i64, i64, f64)> {
        if !self.is_caught_up() {
            return None;
        }
        let (frame, counted, began) = self.telemetry.clock.get()?;
        let since = match at.checked_duration_since(began) {
            Some(after) => after.as_secs_f64(),
            None => -began.duration_since(at).as_secs_f64(),
        };
        Some((frame, counted, since * self.sample_rate.as_f64()))
    }

    /// Whether the audio thread has applied the last play or stop.
    #[must_use]
    pub fn is_caught_up(&self) -> bool {
        self.telemetry.applied.load(Ordering::Acquire) >= self.sent
    }

    /// Frames per tick at the song's first tempo and the engine's rate.
    #[must_use]
    pub fn frames_per_tick(&self) -> f64 {
        self.map.frames_per_tick_at(0.0, self.sample_rate)
    }

    /// The frame a position in ticks is at, at the engine's rate.
    fn tick_frame(&self, tick: f64) -> u64 {
        self.map
            .tick_to_frame_exact(tick.max(0.0), self.sample_rate)
            .round()
            .max(0.0) as u64
    }

    /// Loops playback between two positions in ticks, or stops looping. Playback that
    /// reaches the end from before it jumps back to the start, sample-accurately; playback
    /// that starts after the end plays on.
    pub fn set_loop(&mut self, range: Option<(f64, f64)>) {
        let frames = range.and_then(|(start, end)| {
            let (start, end) = (self.tick_frame(start), self.tick_frame(end));
            (end > start).then_some((start, end))
        });
        self.send(Command::Loop(frames));
    }

    /// Plays from a position in ticks.
    pub fn play(&mut self, from_tick: f64) {
        self.play_counted(from_tick, 0);
    }

    /// Plays from a position in ticks after counting `bars` bars in, at the tempo and the time
    /// signature there: the metronome clicks, on or off, while the song waits. Notes played
    /// live sound meanwhile; nothing is recorded, and [`Telemetry::is_playing`] is false,
    /// until the song starts. Stopping, or playing again, ends the count.
    pub fn play_counted(&mut self, from_tick: f64, bars: u32) {
        let tick = from_tick.max(0.0) as u64;
        let beats = self.map.bar_length_at(tick) / self.map.beat_length_at(tick).max(1);
        let beats = bars.saturating_mul(beats.max(1) as u32);
        self.play_after(from_tick, beats, 0);
    }

    /// [`EngineHandle::play_counted`], counting `seconds` seconds with a click on each.
    pub fn play_counted_seconds(&mut self, from_tick: f64, seconds: u32) {
        self.play_after_seconds(from_tick, seconds, 0);
    }

    /// Plays the `seconds` seconds of the song before a punch at `punch` (ticks) and on into
    /// it, the metronome's clicks over them, on or off. What the song lacks before the punch
    /// is counted in seconds first. Returns the tick the song starts from.
    pub fn play_to_punch_seconds(&mut self, punch: u64, seconds: u32) -> f64 {
        let (from, lacking) = self.map.seconds_before(punch as f64, seconds);
        let clicked = self.tick_frame(punch as f64);
        self.play_after_seconds(from, lacking, clicked);
        from
    }

    /// Plays the `bars` bars of the song before a punch at `punch` (ticks) and on into it, with
    /// clicks over them, the metronome on or off. What the song lacks before the punch is
    /// counted in with clicks alone. Returns the tick the song starts from.
    pub fn play_to_punch(&mut self, punch: u64, bars: u32) -> u64 {
        let (mut from, mut lacking) = (punch, 0);
        for _ in 0..bars {
            let bar = self.map.bar_length_at(from.saturating_sub(1));
            lacking += bar.saturating_sub(from);
            from = from.saturating_sub(bar);
        }
        let beats = lacking.div_ceil(self.map.beat_length_at(from).max(1)) as u32;
        let clicked = self.tick_frame(punch as f64);
        self.play_after(from as f64, beats, clicked);
        from
    }

    /// Plays from `from_tick` after counting `beats` beats, clicking up to frame `clicked`.
    fn play_after(&mut self, from_tick: f64, beats: u32, clicked: u64) {
        let tick = from_tick.max(0.0);
        let beat = self.map.beat_length_at(tick as u64).max(1);
        let per_bar = (self.map.bar_length_at(tick as u64) / beat).max(1) as u32;
        let count = (beats > 0).then(|| {
            let beat_frames = self.map.frames_per_tick_at(tick, self.sample_rate) * beat as f64;
            CountIn::new(beats, per_bar, beat_frames)
        });
        self.send_play(from_tick, count, clicked);
    }

    /// The same after counting `seconds` seconds, all of them alike.
    fn play_after_seconds(&mut self, from_tick: f64, seconds: u32, clicked: u64) {
        let second = self.sample_rate.as_f64();
        let count = (seconds > 0).then(|| CountIn::new(seconds, u32::MAX, second));
        self.send_play(from_tick, count, clicked);
    }

    fn send_play(&mut self, from_tick: f64, count: Option<CountIn>, clicked: u64) {
        let from = self.tick_frame(from_tick);
        self.sent += 1;
        self.requested = from;
        self.send(Command::Play {
            from,
            seq: self.sent,
            count,
            clicked,
        });
    }

    /// Starts a note on a track's instrument now, playing or not, as a keyboard would.
    pub fn note_on(&mut self, track: usize, pitch: u8, velocity: u8) {
        self.note_on_at(track, pitch, velocity, Instant::now());
    }

    /// Like [`EngineHandle::note_on`], for a key that went down at `at`. Live notes play a
    /// fixed time after they arrive (one device buffer and one block), not at the start of
    /// whichever buffer comes next, so their timing is kept.
    pub fn note_on_at(&mut self, track: usize, pitch: u8, velocity: u8, at: Instant) {
        self.send(Command::Live(LiveNote {
            track,
            pitch: pitch.min(127),
            velocity: velocity.clamp(1, 127),
            at,
        }));
    }

    /// Releases a note started with [`EngineHandle::note_on`].
    pub fn note_off(&mut self, track: usize, pitch: u8) {
        self.note_off_at(track, pitch, Instant::now());
    }

    /// Like [`EngineHandle::note_off`], for a key that came up at `at`.
    pub fn note_off_at(&mut self, track: usize, pitch: u8, at: Instant) {
        self.send(Command::Live(LiveNote {
            track,
            pitch: pitch.min(127),
            velocity: 0,
            at,
        }));
    }

    /// Moves a control of a track's instrument now, playing or not. Where the song moves the
    /// same control, its next change takes over.
    pub fn control(&mut self, track: usize, control: Control, value: f32) {
        let (low, high) = control.range();
        if value.is_finite() {
            let value = value.clamp(low, high);
            self.send(Command::Control(track, control, value));
        }
    }

    /// Turns the metronome on or off: a click on every beat while playing, higher on the
    /// first beat of a bar. Only live playback clicks; renders never do.
    pub fn set_metronome(&mut self, on: bool) {
        self.send(Command::Metronome(on));
    }

    /// Sounds one metronome click right away, playing or not (tap tempo): the downbeat's
    /// higher click when `downbeat`. It does not wait for the plugins' latency.
    pub fn click(&mut self, downbeat: bool) {
        self.send(Command::Click(downbeat));
    }

    /// The sample at `sample`, decoded at `rate`, read once and shared with what plays it;
    /// `None` when it does not load or the engine runs at another rate.
    pub fn sample(&mut self, sample: &str, rate: u32) -> Option<Arc<SampleBuffer>> {
        (rate == self.samples.rate())
            .then(|| self.samples.get(sample))
            .flatten()
    }

    /// Hands the engine a sample the UI already decoded (for a waveform), so it is not
    /// decoded again. Ignored unless it is at the engine's rate.
    pub fn share_sample(&mut self, sample: &str, buffer: Arc<SampleBuffer>, rate: u32) {
        if rate == self.samples.rate() {
            self.samples.insert(sample, buffer);
        }
    }

    /// Stretched or pitched samples audio clips need that are not made yet: the UI makes
    /// them with [`crate::stretch::process`] off the UI thread, hands them over with
    /// [`EngineHandle::share_processed`] and sets the project again. Until then those clips
    /// play their file in time but at another pitch (silent when it is not loaded). Each is returned once, with the file it is made from when loaded.
    pub fn wanted_processing(&mut self) -> Vec<(ProcessKey, Option<Arc<SampleBuffer>>)> {
        self.samples
            .take_wanted()
            .into_iter()
            .map(|key| {
                let source = self.samples.loaded(&key.path);
                (key, source)
            })
            .collect()
    }

    /// Makes them here and now, for a player with no UI to keep waiting, and says whether there
    /// were any: then set the project again.
    pub fn make_wanted(&mut self) -> bool {
        let wanted = self.wanted_processing();
        let any = !wanted.is_empty();
        let rate = self.sample_rate.get();
        for (key, source) in wanted {
            let source = source.or_else(|| {
                let read = crate::sample::load_sample(&key.path, rate);
                read.ok().map(Arc::new)
            });
            if let Some(source) = source {
                let made = crate::stretch::process(&source, rate, key.stretch(), key.semitones());
                self.share_processed(key, Arc::new(made));
            }
        }
        any
    }

    /// Takes a processed sample made for [`EngineHandle::wanted_processing`].
    pub fn share_processed(&mut self, key: ProcessKey, buffer: Arc<SampleBuffer>) {
        self.samples.insert_processed(key, buffer);
    }

    /// Plays a sample on the output from its start, over the mix and whether or not the
    /// transport runs; a sample already previewing stops. `None` stops the preview. The
    /// sample must be at the engine's rate ([`EngineHandle::sample_rate`]).
    pub fn preview(&mut self, sample: Option<Arc<SampleBuffer>>) {
        self.collect_garbage();
        self.send(Command::Preview(sample));
    }

    /// Starts a latency measurement, from the next block, or ends it (`None`); the old one
    /// comes back to be freed.
    pub fn measure(&mut self, measurer: Option<Box<Measurer>>) {
        self.send(Command::Measure(measurer));
    }

    /// Starts recording a take into `recorder`, from the next block played, or ends the
    /// take (`None`). The recorder it replaces comes back to be freed here. While a take
    /// records, playback does not loop.
    pub fn record(&mut self, recorder: Option<Box<Recorder>>) {
        self.collect_garbage();
        self.send(Command::Record(recorder));
    }

    /// Hands the audio thread the audio input for monitored tracks, or takes it away
    /// (`None`). The feed it replaces comes back to be freed here.
    pub fn set_input(&mut self, feed: Option<Box<InputFeed>>) {
        self.collect_garbage();
        self.send(Command::Input(feed));
    }

    /// Stops; sounding notes are released and ring out.
    pub fn stop(&mut self) {
        self.sent += 1;
        self.requested = self.telemetry.position();
        self.send(Command::Stop { seq: self.sent });
    }

    /// Sets the folder drum-pad samples with relative paths are read from (the project
    /// folder). Takes effect with the next [`EngineHandle::set_project`].
    pub fn set_sample_folder(&mut self, folder: Option<std::path::PathBuf>) {
        self.samples.set_base(folder);
    }

    /// Reads a sample file again on the next [`EngineHandle::set_project`]: it was
    /// missing and may be there now.
    pub fn forget_sample(&mut self, sample: &str) {
        self.samples.forget(sample);
    }

    /// The running plugins, by device. Call before [`EngineHandle::set_project`] whenever a
    /// plugin is added, replaced or removed.
    pub fn set_plugins(&mut self, plugins: crate::plugin::PluginSlots) {
        self.plugins = plugins;
    }

    /// Sends the project to the engine. Call after every change; cheap when little changed.
    pub fn set_project(&mut self, project: &Project) {
        // Frozen tracks play their recordings.
        let project = &*justice_core::freeze::playing(project);
        self.collect_garbage();
        self.samples.keep_processed_for(project);
        let rate = self.sample_rate;
        let map = project.tempo_map();
        let tempo_changed = map != *self.map;
        let map = if tempo_changed {
            Arc::new(map)
        } else {
            self.map.clone()
        };

        // Same schedule as an export, at the engine's rate.
        let mut timed = project.clone();
        timed.sample_rate = rate;

        let any_solo = project.tracks.iter().any(|track| track.solo);
        let mut compensation = crate::latency::compensation(project, &self.plugins);
        let latency = compensation.total;
        let plan = std::mem::take(&mut compensation.plan);
        let mut links = crate::sidechain::links(&plan);
        let output_delay = latency + justice_dsp::limiter::latency_at(rate.as_f64() as f32) as u32;
        self.telemetry
            .output_delay
            .store(u64::from(output_delay), Ordering::Relaxed);
        let mut tracks = Vec::with_capacity(project.tracks.len());
        let mut synths = Vec::with_capacity(project.tracks.len());
        let mut chains = Vec::with_capacity(project.tracks.len());
        let mut summaries = Vec::with_capacity(project.tracks.len());
        for (index, ((track, delay), send_delay)) in project
            .tracks
            .iter()
            .zip(compensation.master)
            .zip(compensation.sends)
            .enumerate()
        {
            let bus = track.kind == TrackKind::Bus;
            let group = track.kind == TrackKind::Group;
            let audible = if bus {
                crate::sends::return_audible(project, track)
            } else {
                crate::sends::track_audible(project, track, any_solo)
            };
            let (pan_left, pan_right) = crate::sends::pan_gains(group, track.pan);
            let settings = match (&track.kind, &track.instrument) {
                (TrackKind::Instrument, Some(instrument)) => Some(
                    InstrumentSpec::new(instrument, &mut self.samples)
                        .with_plugin(self.plugins.get(&(track.id, None)).cloned()),
                ),
                _ => None,
            };
            let plugin_of = |effect| self.plugins.get(&(track.id, Some(effect))).cloned();
            let summary = TrackSummary {
                id: track.id,
                shape: settings.as_ref().map(InstrumentSpec::shape),
                schedule: schedule_fingerprint(track),
                chain: crate::effects::chain_shape_with(&track.effects, plugin_of),
                plugin: settings
                    .as_ref()
                    .and_then(|spec| spec.plugin.as_ref())
                    .map(crate::plugin::PluginSlot::id),
            };
            let keep_chain = if track.effects.is_empty() {
                None
            } else {
                self.previous
                    .iter()
                    .position(|old| old.id == track.id && old.chain == summary.chain)
            };
            chains.push(
                (!track.effects.is_empty() && keep_chain.is_none()).then(|| {
                    Box::new(crate::effects::EffectChain::with_plugins(
                        rate.as_f64() as f32,
                        &track.effects,
                        plugin_of,
                    ))
                }),
            );
            let previous = self.previous.iter().position(|old| {
                old.id == track.id && old.shape == summary.shape && old.plugin == summary.plugin
            });
            let source = match (&settings, previous) {
                (None, _) => Source::Silent,
                (Some(_), Some(index)) => Source::Keep {
                    index,
                    release: tempo_changed || self.previous[index].schedule != summary.schedule,
                },
                (Some(_), None) => Source::New,
            };
            synths.push(match (&settings, source) {
                (Some(settings), Source::New) => Some(Box::new(InstrumentPlayer::new(
                    rate.as_f64() as f32,
                    settings,
                ))),
                _ => None,
            });
            let gain = if audible {
                db_to_linear(track.volume_db)
            } else {
                0.0
            };
            tracks.push(TrackProgram {
                controls: crate::controls::Controlled::new(track),
                gain,
                pan_left,
                pan_right,
                // A new track starts where it is set; one already playing glides from where
                // it was (set on the audio thread).
                current: [gain * pan_left, gain * pan_right],
                tail: None,
                head: None,
                was: None,
                was_audio: Vec::new(),
                delay: crate::latency::Delay::new(delay),
                same_track: self.previous.iter().position(|old| old.id == track.id),
                settings,
                audio: crate::audio_clips::regions(track, project, &mut self.samples),
                source,
                effects: track.effects.clone(),
                keep_chain,
                automation: crate::automation::Automated::new(track),
                volume_db: track.volume_db,
                pan: track.pan,
                audible,
                bus,
                group,
                into: crate::sends::group_place(project, track),
                sends: crate::sends::taps(project, track, send_delay),
                monitors: track.monitors(),
                input: track.input,
                links: std::mem::take(&mut links[index]),
            });
            summaries.push(summary);
        }

        let master_effects = project.master.effects.clone();
        let plugin_of = |effect| {
            self.plugins
                .get(&(justice_core::TrackId::MASTER, Some(effect)))
                .cloned()
        };
        let master_shape = (!master_effects.is_empty())
            .then(|| crate::effects::chain_shape_with(&master_effects, plugin_of));
        let keep_master_chain = master_shape.is_some() && master_shape == self.previous_master;
        let master_chain = (master_shape.is_some() && !keep_master_chain).then(|| {
            Box::new(crate::effects::EffectChain::with_plugins(
                rate.as_f64() as f32,
                &master_effects,
                plugin_of,
            ))
        });
        self.previous_master = master_shape;

        let events = build_events(&timed, u64::MAX);
        let spans = note_spans(&events);
        let swing_reach = events
            .iter()
            .map(|event| event.frame.saturating_sub(event.grid))
            .max()
            .unwrap_or(0);

        if summaries.len() != self.previous.len() {
            self.meters = Arc::new(TrackMeters::new(summaries.len()));
        }
        self.previous = summaries;
        self.map = map.clone();
        self.send(Command::Swap(Box::new(State {
            tracks,
            synths,
            chains,
            events,
            spans,
            swing_reach,
            map,
            rate,
            master_gain: db_to_linear(project.master.volume_db),
            limiter_enabled: project.master.limiter_enabled,
            limiter_ceiling_db: project.master.limiter_ceiling_db,
            master_automation: crate::automation::MasterAutomated::new(project),
            master_chain,
            master_effects,
            keep_master_chain,
            meters: self.meters.clone(),
            inputs: crate::sends::inputs(project, INTERNAL_BLOCK_FRAMES),
            bank: crate::sidechain::KeyBank::new(&plan),
            order: plan.order,
            // The metronome joins after the limiter: it waits for the limiter's look-ahead too.
            click_delay: crate::latency::Delay::new(output_delay),
            nyquist: rate.nyquist(),
            transport: crate::plugin::Transport::stopped(
                rate.as_f64(),
                project.tempo.bpm(),
                u32::from(project.time_signature.numerator()),
                u32::from(project.time_signature.denominator()),
            ),
        })));
    }

    /// Frees what the audio thread has finished with.
    pub fn collect_garbage(&mut self) {
        while self.garbage.pop().is_ok() {}
    }

    fn send(&mut self, command: Command) {
        // A full ring means the audio thread is stalled; dropping a command beats blocking
        // the UI. The next edit sends the whole project again.
        let _ = self.commands.push(command);
    }
}

/// A fingerprint of what a track plays: its clips and notes. Notes are shared between
/// snapshots, so an unchanged note list is recognised by its pointer.
fn schedule_fingerprint(track: &justice_core::Track) -> u64 {
    let mut hasher = DefaultHasher::new();
    for clip in &track.clips {
        if let Clip::Midi(clip) = clip {
            clip.id.hash(&mut hasher);
            clip.start_tick.hash(&mut hasher);
            clip.length_ticks.hash(&mut hasher);
            clip.muted.hash(&mut hasher);
            (Arc::as_ptr(&clip.notes) as usize).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The audio-thread side of the live engine. Call [`LivePlayer::process`] from the device
/// callback.
pub struct LivePlayer {
    commands: Consumer<Command>,
    garbage: Producer<Garbage>,
    /// The sample being previewed, and the next frame of it to play (past its end while the
    /// preview's limiter lets out its last frames).
    preview: Option<(Arc<SampleBuffer>, usize)>,
    /// The preview's own limiter, limiting when the master's does: a file louder than full
    /// scale previews as it sounds on a track, not clipped by the output.
    preview_limiter: Limiter,
    telemetry: Arc<Telemetry>,
    state: Box<State>,
    playing: bool,
    /// Counting in: the song starts when it is through.
    count: Option<CountIn>,
    /// The device frame ([`LivePlayer::rendered`]) the last count-in ended or will end at.
    counted: Option<u64>,
    position: u64,
    /// How many times the loop went round since playback started (see
    /// [`ScheduledEvent::sounds`]).
    pass: u64,
    next_event: usize,
    /// Frames playback loops between, if looping.
    loop_range: Option<(u64, u64)>,
    /// The metronome is on, and its click now sounding.
    metronome: bool,
    /// Before this frame it clicks even if off: the bars up to a punch.
    clicked: u64,
    click: Click,
    /// A click asked for directly (tap tempo), heard at once.
    tap_click: Click,
    /// Always in the path, so its look-ahead delay never changes; limits when enabled.
    limiter: Limiter,
    loudness: Loudness,
    left: [f32; INTERNAL_BLOCK_FRAMES],
    right: [f32; INTERNAL_BLOCK_FRAMES],
    track_buf: [f32; INTERNAL_BLOCK_FRAMES],
    /// A track's stereo signal through its effects.
    effect_buf: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
    /// Frames of the current block already written to the device.
    read: usize,
    sample_rate: f64,
    /// The master gain being played, gliding to the program's.
    master_current: f32,
    /// Per-sample step of a fader or pan glide.
    glide: f32,
    /// Frames audio clips fade over when playback stops, loops or jumps mid-clip.
    stop_fade: u32,
    /// A delayed track's mix, before its delay.
    delay_buf: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
    /// A delayed send, before its delay.
    send_buf: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
    /// Programs swapped in so far.
    programs: u32,
    /// The audio input monitored tracks hear, if any.
    input: Option<Box<InputFeed>>,
    /// The take being recorded, if any.
    recorder: Option<Box<Recorder>>,
    measurer: Option<Box<Measurer>>,
    /// Live notes waiting for their frame, in order (never grows past [`LIVE_QUEUE`]).
    live: VecDeque<PendingNote>,
    /// When the last callback started: notes that arrived since play in this one.
    last_callback: Option<Instant>,
    /// Device frames rendered so far (the next block starts there).
    rendered: u64,
}

impl LivePlayer {
    /// Fills an interleaved device buffer. Real-time safe: no allocation, locks or I/O.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        self.process_at(out, channels, Instant::now());
    }

    /// [`LivePlayer::process`] for a callback that started at `started`.
    fn process_at(&mut self, out: &mut [f32], channels: usize, started: Instant) {
        let channels = channels.max(1);
        let frames = out.len() / channels;
        self.handle_commands(started, frames);
        // What is left of the last block goes out first.
        let left_over = (INTERNAL_BLOCK_FRAMES - self.read) as i64;
        let (mut frame, mut counted) = (self.position as i64 - left_over, i64::MAX);
        if let Some(end) = self.counted {
            counted = self.rendered as i64 - left_over - end as i64;
            if self.count.is_some() {
                frame = self.position as i64 + counted;
            }
        }
        self.telemetry.clock.set(frame, counted, started);
        if let Some(input) = self.input.as_deref_mut() {
            input.start_callback(INTERNAL_BLOCK_FRAMES - self.read);
        }
        let mut peak = [0.0_f32; 2];
        for frame in out.chunks_exact_mut(channels) {
            if self.read == INTERNAL_BLOCK_FRAMES {
                self.render_block();
                self.read = 0;
            }
            let (l, r) = (self.left[self.read], self.right[self.read]);
            self.read += 1;
            peak = [peak[0].max(l.abs()), peak[1].max(r.abs())];
            match frame {
                [mono] => *mono = 0.5 * (l + r),
                [left, right, rest @ ..] => {
                    *left = l;
                    *right = r;
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
        raise_pair(&self.telemetry.master_peak, peak);
        if frames > 0 {
            let available = frames as f64 / self.sample_rate;
            let load = (started.elapsed().as_secs_f64() / available) as f32;
            raise(&self.telemetry.load, load);
            if load > 1.0 {
                self.telemetry.overruns.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Applies the commands sent since the last callback; this one started at `now` and
    /// writes `frames` frames.
    fn handle_commands(&mut self, now: Instant, frames: usize) {
        // Live notes that arrived since the last callback play at the same distance into
        // this one, one block later: that block is never rendered yet, so the delay is the
        // same for every note (a buffer and a block) instead of up to a buffer of jitter.
        let window = self.last_callback.unwrap_or(now);
        self.last_callback = Some(now);
        let written = self.rendered - (INTERNAL_BLOCK_FRAMES - self.read) as u64;
        let last = frames.saturating_sub(1) as u64;
        for _ in 0..COMMANDS_PER_CALLBACK {
            let Ok(command) = self.commands.pop() else {
                break;
            };
            match command {
                Command::Play {
                    from,
                    seq,
                    count,
                    clicked,
                } => {
                    // A jump ends the take: it records one stretch of the song.
                    if self.playing
                        && let Some(old) = self.recorder.take()
                    {
                        self.discard(Garbage::Recorder(old));
                    }
                    if !self.playing {
                        // A new run: the integrated loudness and the peak start over.
                        self.loudness.reset();
                    }
                    self.pass = 0;
                    self.release_all();
                    self.fade_audio_out();
                    self.seek(from);
                    self.playing = false;
                    self.count = count;
                    self.clicked = clicked;
                    self.counted = count.map(|count| self.rendered + count.left());
                    if count.is_none() {
                        self.start_playing();
                    }
                    self.telemetry.applied.store(seq, Ordering::Release);
                }
                Command::Stop { seq } => {
                    // Stopping ends the take where the playback ended.
                    if let Some(old) = self.recorder.take() {
                        self.discard(Garbage::Recorder(old));
                    }
                    self.release_all();
                    self.fade_audio_out();
                    self.playing = false;
                    self.count = None;
                    self.counted = None;
                    self.telemetry.applied.store(seq, Ordering::Release);
                }
                Command::Swap(next) => {
                    // Track numbers change with the program: waiting notes play now.
                    self.flush_live();
                    self.swap(next);
                }
                Command::Loop(range) => self.loop_range = range,
                Command::Metronome(on) => self.metronome = on,
                Command::Click(downbeat) => {
                    self.tap_click.start(downbeat, self.sample_rate as f32);
                }
                Command::Input(feed) => {
                    if let Some(old) = std::mem::replace(&mut self.input, feed) {
                        self.discard(Garbage::Input(old));
                    }
                }
                Command::Record(recorder) => {
                    if recorder.is_some() {
                        let telemetry = &self.telemetry;
                        telemetry.record_start.store(u64::MAX, Ordering::Release);
                        telemetry.record_lag[0].store(0, Ordering::Relaxed);
                        telemetry.record_lag[1].store(0, Ordering::Relaxed);
                        telemetry.record_dropped.store(0, Ordering::Relaxed);
                    }
                    if let Some(old) = std::mem::replace(&mut self.recorder, recorder) {
                        self.discard(Garbage::Recorder(old));
                    }
                }
                Command::Measure(measurer) => {
                    if measurer.is_some() {
                        self.telemetry.measure_lag[0].store(0, Ordering::Relaxed);
                        self.telemetry.measure_lag[1].store(0, Ordering::Relaxed);
                    }
                    if let Some(old) = std::mem::replace(&mut self.measurer, measurer) {
                        self.discard(Garbage::Measurer(old));
                    }
                }
                Command::Preview(sample) => {
                    if let Some((old, _)) = self.preview.take() {
                        self.discard(Garbage::Preview(old));
                    }
                    self.preview_limiter.reset();
                    self.preview = sample.map(|sample| (sample, 0));
                }
                Command::Control(track, control, value) => {
                    if let Some(Some(synth)) = self.state.synths.get_mut(track) {
                        synth.control(control, value);
                    }
                }
                Command::Live(note) => {
                    let since = note.at.saturating_duration_since(window).as_secs_f64();
                    let offset = ((since * self.sample_rate) as u64).min(last);
                    let pending = PendingNote {
                        track: note.track,
                        pitch: note.pitch,
                        velocity: note.velocity,
                        frame: written + offset + INTERNAL_BLOCK_FRAMES as u64,
                    };
                    if self.live.len() < LIVE_QUEUE {
                        self.live.push_back(pending);
                    } else {
                        self.play_live(pending);
                    }
                }
            }
        }
        self.telemetry
            .playing
            .store(self.playing, Ordering::Release);
    }

    /// The song starts, from where it was put.
    fn start_playing(&mut self) {
        self.fade_audio_in(self.position);
        self.chase(self.position, Chase::All);
        self.playing = true;
    }

    fn play_live(&mut self, note: PendingNote) {
        if let Some(Some(synth)) = self.state.synths.get_mut(note.track) {
            if note.velocity == 0 {
                synth.note_off(live_note_id(note.pitch));
            } else {
                synth.note_on(live_note_id(note.pitch), note.pitch, note.velocity);
            }
        }
    }

    /// Plays every waiting live note now.
    fn flush_live(&mut self) {
        while let Some(note) = self.live.pop_front() {
            self.play_live(note);
        }
    }

    /// Plays the live notes due by device frame `frame`; returns the frame the next one
    /// waits for.
    fn play_live_until(&mut self, frame: u64) -> Option<u64> {
        while let Some(note) = self.live.front().copied() {
            if note.frame > frame {
                return Some(note.frame);
            }
            self.live.pop_front();
            self.play_live(note);
        }
        None
    }

    fn swap(&mut self, mut next: Box<State>) {
        // Keep the playhead and the loop on the same beats when the song's time changes:
        // old frame, old map's tick, new map's frame. Look-ups only: nothing allocates.
        let (old, new) = (&self.state.map, &next.map);
        let changed = old != new || self.state.rate != next.rate;
        let remap = |frame: u64| {
            if changed {
                let tick = old.frame_to_tick_exact(frame as f64, self.state.rate);
                new.tick_to_frame_exact(tick, next.rate).round().max(0.0) as u64
            } else {
                frame
            }
        };
        let position = remap(self.position);
        let playing = self.playing;
        // Faders and pans glide from where they are; the master too, except into the first
        // program (no glide from the empty one).
        for track in &mut next.tracks {
            if let Some(old) = track
                .same_track
                .and_then(|from| self.state.tracks.get_mut(from))
            {
                track.current = old.current;
                if playing
                    && !crate::audio_clips::carries_on(
                        (&old.audio, self.position),
                        (&track.audio, position),
                    )
                {
                    std::mem::swap(&mut track.was_audio, &mut old.audio);
                    track.was = Some((self.position, 0));
                    track.head = Some((position, 0));
                }
                if matches!(track.source, Source::Keep { .. }) {
                    track.controls.carry_on(&old.controls);
                }
                // Sends glide on too, and keep what their delays hold.
                for tap in &mut track.sends {
                    if let Some(was) = old.sends.iter_mut().find(|was| was.to == tap.to) {
                        tap.current = was.current;
                        if was.delay.frames() == tap.delay.frames() {
                            std::mem::swap(&mut tap.delay, &mut was.delay);
                        }
                    }
                }
                // An unchanged delay keeps what it holds (the old, empty one is freed with
                // the old program).
                if old.delay.frames() == track.delay.frames() {
                    std::mem::swap(&mut track.delay, &mut old.delay);
                }
                // A sidechain's delays keep what they hold when they stay the same.
                for link in &mut track.links {
                    if let Some(was) = old.links.iter_mut().find(|was| was.unit == link.unit) {
                        if was.key_delay.frames() == link.key_delay.frames() {
                            std::mem::swap(&mut link.key_delay, &mut was.key_delay);
                        }
                        if was.pre_delay.frames() == link.pre_delay.frames() {
                            std::mem::swap(&mut link.pre_delay, &mut was.pre_delay);
                        }
                    }
                }
            }
        }
        if self.state.click_delay.frames() == next.click_delay.frames() {
            std::mem::swap(&mut self.state.click_delay, &mut next.click_delay);
        }
        if next.keep_master_chain {
            next.master_chain = self.state.master_chain.take();
            if let Some(chain) = next.master_chain.as_mut() {
                chain.set_settings(&next.master_effects);
            }
        }
        let first = self.programs == 0;
        self.programs = self.programs.saturating_add(1);
        for (index, track) in next.tracks.iter().enumerate() {
            if let Some(from) = track.keep_chain {
                let mut chain = self.state.chains.get_mut(from).and_then(Option::take);
                if let Some(chain) = chain.as_mut() {
                    chain.set_settings(&track.effects);
                }
                next.chains[index] = chain;
            }
            if let Source::Keep {
                index: from,
                release,
            } = track.source
            {
                let mut synth = self.state.synths.get_mut(from).and_then(Option::take);
                if let Some(synth) = synth.as_mut() {
                    if let Some(settings) = &track.settings {
                        synth.set_settings(settings);
                    }
                    if let Some(old) = self.state.tracks.get(from) {
                        let set = |control, value| synth.control(control, value);
                        track.controls.let_go(&old.controls, set);
                    }
                    if release {
                        // A note that still sounds here in the new schedule, at the same
                        // pitch, keeps playing: releasing and restarting it would click.
                        // Notes played live are not the schedule's to release.
                        let spans = &next.spans;
                        let started = spans.partition_point(|span| span.on < position);
                        synth.release_unless(|id, pitch| {
                            is_live_note(id)
                                || (playing
                                    && spans[..started].iter().any(|span| {
                                        span.track_index == index
                                            && span.note_id == id
                                            && span.pitch == pitch
                                            && span.off > position
                                    }))
                        });
                    }
                }
                next.synths[index] = synth;
            }
        }
        self.loop_range = self
            .loop_range
            .map(|(start, end)| (remap(start), remap(end)))
            .filter(|(start, end)| end > start);
        std::mem::swap(&mut self.state, &mut next);
        self.seek(position);
        self.start_gains(first);
        if self.playing {
            // Tracks whose notes were released for the new schedule, and new tracks, pick up
            // the notes that sound now.
            self.chase(position, Chase::Restarted);
        }
        // The old program is freed on the UI thread. If its ring is full the UI has stopped
        // draining it; leaking one program is better than freeing on the audio thread.
        self.discard(Garbage::State(next));
    }

    /// Tracks new in this program (and the master, in the first) start at the gains the
    /// playhead has them at, as an export does: an automated one must not glide there from
    /// its fader. Allocation-free.
    fn start_gains(&mut self, first: bool) {
        self.automate();
        if first {
            self.master_current = self.state.master_gain;
        }
        for track in &mut self.state.tracks {
            if track.same_track.is_none() {
                track.current = [track.gain * track.pan_left, track.gain * track.pan_right];
                for tap in &mut track.sends {
                    tap.current = tap.target(track.volume_db, track.pan);
                }
            }
        }
    }

    /// Hands something to the UI thread to free. If its ring is full the UI has stopped
    /// draining it; leaking is better than freeing on the audio thread.
    fn discard(&mut self, garbage: Garbage) {
        if let Err(rtrb::PushError::Full(old)) = self.garbage.push(garbage) {
            std::mem::forget(old);
        }
    }

    /// At the loop's end: the hits that lie inside the loop on the grid but that swing moved
    /// past its end, played now, so a pass loses none. Nothing without swing.
    fn play_swung_past(&mut self, end: u64) {
        let reach = self.state.swing_reach;
        if reach == 0 {
            return;
        }
        let mut index = self.next_event;
        while let Some(&event) = self.state.events.get(index) {
            if event.frame >= end + reach {
                break;
            }
            if event.grid < end && matches!(event.kind, EventKind::NoteOn { .. }) {
                self.apply_event(event);
            }
            index += 1;
        }
    }

    fn seek(&mut self, position: u64) {
        self.position = position;
        self.next_event = self
            .state
            .events
            .partition_point(|event| event.frame < position);
        self.telemetry.position.store(position, Ordering::Release);
    }

    /// Starts the notes that began before `position` and are still held there, as if
    /// playback had run through them. Allocation-free: one pass over the spans that start
    /// before `position`.
    fn chase(&mut self, position: u64, which: Chase) {
        let pass = self.pass;
        let State {
            spans,
            synths,
            tracks,
            ..
        } = &mut *self.state;
        let started = spans.partition_point(|span| span.on < position);
        for span in &spans[..started] {
            if span.off <= position || !span.event.sounds(pass) {
                continue;
            }
            if which == Chase::Restarted
                && !tracks.get(span.track_index).is_some_and(|track| {
                    matches!(
                        track.source,
                        Source::Keep { release: true, .. } | Source::New
                    )
                })
            {
                continue;
            }
            if let Some(Some(synth)) = synths.get_mut(span.track_index)
                && !synth.is_held(span.note_id)
            {
                synth.note_on(span.note_id, span.pitch, span.velocity);
            }
        }
    }

    /// Audio clips sounding now fade out over a few milliseconds instead of stopping dead:
    /// playback stops, loops or jumps.
    fn fade_audio_out(&mut self) {
        if !self.playing {
            return;
        }
        let position = self.position;
        for track in &mut self.state.tracks {
            if !track.audio.is_empty() {
                track.tail = Some((position, 0));
            }
        }
    }

    /// Audio clips that playback lands in the middle of fade in.
    fn fade_audio_in(&mut self, from: u64) {
        for track in &mut self.state.tracks {
            if !track.audio.is_empty() {
                track.head = Some((from, 0));
            }
        }
    }

    /// Releases the schedule's notes; notes played live sound until their key is let go.
    fn release_all(&mut self) {
        for synth in self.state.synths.iter_mut().flatten() {
            synth.release_unless(|id, _| is_live_note(id));
        }
    }

    /// Renders one 64-frame block, with the same arithmetic as the offline renderer. A loop
    /// end inside the block splits it: the rest is rendered from the loop start.
    /// Plays the tracks' automation at the playhead, at the start of a block (as an export
    /// does at each of its blocks).
    fn automate(&mut self) {
        let playing = self.playing;
        let State {
            tracks,
            synths,
            chains,
            map,
            rate,
            nyquist,
            master_gain,
            limiter_enabled,
            limiter_ceiling_db,
            master_automation,
            master_chain,
            master_effects,
            ..
        } = &mut *self.state;
        let tick = map.frame_to_tick_exact(self.position as f64, *rate);
        let changed = master_automation.apply(
            tick,
            master_gain,
            (limiter_enabled, limiter_ceiling_db),
            master_effects,
            &mut |effect, id, value| {
                if let Some(chain) = master_chain.as_mut() {
                    chain.plugin_param(effect, id, value);
                }
            },
        );
        if changed && let Some(chain) = master_chain.as_mut() {
            chain.set_settings(master_effects);
        }
        for ((track, synth), chain) in tracks
            .iter_mut()
            .zip(synths.iter_mut())
            .zip(chains.iter_mut())
        {
            if let Some(synth) = synth.as_mut() {
                let set = |control, value| synth.control(control, value);
                track.controls.apply(playing.then_some(tick), set);
            }
            if track.automation.is_empty() {
                continue;
            }
            let changes = track.automation.apply(
                tick,
                *nyquist,
                &mut track.volume_db,
                &mut track.pan,
                track.settings.as_mut().map(|spec| &mut spec.instrument),
                &mut track.effects,
                &mut track.sends,
                &mut |device, id, value| match device {
                    None => {
                        if let Some(synth) = synth.as_mut() {
                            synth.plugin_param(id, value);
                        }
                    }
                    Some(effect) => {
                        if let Some(chain) = chain.as_mut() {
                            chain.plugin_param(effect, id, value);
                        }
                    }
                },
            );
            if changes.mix {
                track.gain = if track.audible {
                    db_to_linear(track.volume_db)
                } else {
                    0.0
                };
                (track.pan_left, track.pan_right) = crate::sends::pan_gains(track.group, track.pan);
            }
            if changes.instrument
                && let (Some(synth), Some(settings)) = (synth.as_mut(), &track.settings)
            {
                synth.set_settings(settings);
            }
            if changes.effects
                && let Some(chain) = chain.as_mut()
            {
                chain.set_settings(&track.effects);
            }
        }
    }

    fn render_block(&mut self) {
        if self.count.is_some_and(|count| count.left() == 0) {
            self.count = None;
            self.start_playing();
            self.telemetry.playing.store(true, Ordering::Release);
        }
        self.automate();
        if let Some(input) = self.input.as_deref_mut() {
            input.pull(&self.telemetry);
            if self.playing
                && let Some(recorder) = self.recorder.as_deref_mut()
            {
                recorder.record(input, self.position, input.lag, &self.telemetry);
            }
            if let Some(measurer) = self.measurer.as_deref_mut() {
                let telemetry = &self.telemetry;
                telemetry.measure_lag[0].fetch_add(input.lag, Ordering::Relaxed);
                telemetry.measure_lag[1].fetch_add(1, Ordering::Relaxed);
                if measurer.ring.slots() >= INTERNAL_BLOCK_FRAMES {
                    let sides = input.whole().sides(None);
                    for frame in 0..INTERNAL_BLOCK_FRAMES {
                        let sample = sides.map_or(0.0, |[left, _]| left[frame]);
                        let _ = measurer.ring.push(sample);
                    }
                }
            }
        }
        // Where the song is, for plugins: playing or not, and the loop.
        let tick = self.state.map.frame_to_tick(self.position, self.state.rate);
        let mut transport = self.state.transport;
        transport.frame = self.position as i64;
        let mut transport = transport.in_time(&self.state.map, tick);
        transport.playing = u32::from(self.playing);
        if let Some((start, end)) = self.loop_range {
            transport.looping = 1;
            transport.loop_start = start as i64;
            transport.loop_end = end as i64;
            transport = transport.with_loop_beats(&self.state.map, self.state.rate);
        }
        for synth in self.state.synths.iter_mut().flatten() {
            synth.set_transport(transport);
        }
        for chain in self.state.chains.iter_mut().flatten() {
            chain.set_transport(transport);
        }
        if let Some(chain) = self.state.master_chain.as_mut() {
            chain.set_transport(transport);
        }
        // Plugin instruments start on this block at once, and work while the rest renders.
        for synth in self.state.synths.iter_mut().flatten() {
            synth.prepare();
        }
        let mut left = [0.0_f32; INTERNAL_BLOCK_FRAMES];
        let mut right = [0.0_f32; INTERNAL_BLOCK_FRAMES];
        let mut done = 0;
        // Beats starting in this block, as (offset in the block, first beat of a bar).
        let mut beats = [(0_usize, false); 4];
        let mut beat_count = 0;
        if let Some(count) = self.count.as_mut() {
            while beat_count < beats.len()
                && let Some(beat) = count.next_in_block()
            {
                beats[beat_count] = beat;
                beat_count += 1;
            }
            count.done += INTERNAL_BLOCK_FRAMES as u64;
        }
        let block_start = self.rendered;
        while done < INTERNAL_BLOCK_FRAMES {
            let mut frames = INTERNAL_BLOCK_FRAMES - done;
            // Live notes start at their own frame: the span ends where the next one waits.
            if let Some(next) = self.play_live_until(block_start + done as u64) {
                let until = (next - block_start) as usize;
                if until < INTERNAL_BLOCK_FRAMES {
                    frames = frames.min(until - done);
                }
            }
            // A take records straight on, unless it records pass after pass.
            let straight = self
                .recorder
                .as_deref()
                .is_some_and(|recorder| !recorder.loops);
            let loop_end = self
                .loop_range
                .filter(|(_, end)| self.playing && !straight && self.position < *end);
            if let Some((_, end)) = loop_end {
                frames = frames.min((end - self.position) as usize);
            }
            if self.playing && (self.metronome || self.position < self.clicked) {
                // Beats walked through the bars, each at its frame: look-ups only.
                let (map, rate) = (&self.state.map, self.state.rate);
                let from = self.position;
                let mut tick = map.frame_to_tick_exact(from as f64, rate).ceil().max(0.0) as u64;
                loop {
                    let (beat, downbeat) = map.next_beat(tick);
                    let frame = map.tick_to_frame(beat, rate);
                    if frame >= from + frames as u64 || beat_count == beats.len() {
                        break;
                    }
                    if frame >= from && (self.metronome || frame < self.clicked) {
                        beats[beat_count] = (done + (frame - from) as usize, downbeat);
                        beat_count += 1;
                    }
                    tick = beat + 1;
                }
            }
            self.render_span(
                &mut left[done..done + frames],
                &mut right[done..done + frames],
                loop_end.map(|(_, end)| end),
            );
            done += frames;
            if let Some((start, end)) = loop_end
                && self.position == end
            {
                self.play_swung_past(end);
                self.release_all();
                self.fade_audio_out();
                // Each time round decides afresh which notes with a chance sound.
                self.pass = self.pass.wrapping_add(1);
                self.seek(start);
                self.fade_audio_in(start);
                self.chase(start, Chase::All);
            }
        }

        self.rendered += INTERNAL_BLOCK_FRAMES as u64;
        if let Some(chain) = self.state.master_chain.as_mut() {
            // A bad value would stay in an echo or a filter for good.
            for sample in left.iter_mut().chain(right.iter_mut()) {
                if !sample.is_finite() {
                    *sample = 0.0;
                }
            }
            chain.process(&mut left, &mut right);
        }
        self.limiter.set_ceiling(self.state.limiter_ceiling_db);
        self.preview_limiter
            .set_ceiling(self.state.limiter_ceiling_db);
        let target = self.state.master_gain;
        for index in 0..INTERNAL_BLOCK_FRAMES {
            let gain = justice_dsp::smooth::step(&mut self.master_current, target, self.glide);
            let l = left[index] * gain;
            let r = right[index] * gain;
            let (l, r) = self.limiter.process(
                if l.is_finite() { l } else { 0.0 },
                if r.is_finite() { r } else { 0.0 },
                self.state.limiter_enabled,
            );
            self.loudness.process(l, r);
            self.left[index] = l;
            self.right[index] = r;
        }
        // A latency measurement's signal, after the master: nothing delays it in here.
        if let Some(measurer) = self.measurer.as_deref_mut() {
            for index in 0..INTERNAL_BLOCK_FRAMES {
                let value = measurer.signal.get(measurer.played).copied().unwrap_or(0.0);
                measurer.played += 1;
                self.left[index] += value;
                self.right[index] += value;
            }
        }
        self.telemetry
            .publish_loudness(&self.loudness, &self.limiter);

        // The metronome, after the master: its level does not follow the mix. It waits for
        // the plugins' latency like the tracks.
        let mut next_beat = 0;
        let [mut click_l, mut click_r] = [[0.0_f32; INTERNAL_BLOCK_FRAMES]; 2];
        for (index, (left, right)) in click_l.iter_mut().zip(click_r.iter_mut()).enumerate() {
            if next_beat < beat_count && beats[next_beat].0 == index {
                self.click
                    .start(beats[next_beat].1, self.sample_rate as f32);
                next_beat += 1;
            }
            if self.click.is_sounding() {
                let sample = self.click.next();
                *left = sample;
                *right = sample;
            }
        }
        let mut click = [click_l, click_r];
        crate::render::add_delayed(
            &mut self.state.click_delay,
            &mut click,
            INTERNAL_BLOCK_FRAMES,
            &mut self.left,
            &mut self.right,
        );
        // A tap tempo click, at once.
        if self.tap_click.is_sounding() {
            for (left, right) in self.left.iter_mut().zip(self.right.iter_mut()) {
                let sample = self.tap_click.next();
                *left += sample;
                *right += sample;
            }
        }

        // A previewed sample, after the master: as loud as on a centred track at 0 dB, so at
        // the master's volume, but not mixed into the master (its limiter and meters).
        if let Some((sample, next)) = self.preview.as_mut() {
            let gain = PREVIEW_GAIN * self.master_current;
            let end = sample.len() + self.preview_limiter.latency();
            let frames = INTERNAL_BLOCK_FRAMES.min(end.saturating_sub(*next));
            for index in 0..frames {
                let frame = *next + index;
                let (l, r) = if frame < sample.len() {
                    sample.stereo_at(frame)
                } else {
                    (0.0, 0.0)
                };
                let (l, r) =
                    self.preview_limiter
                        .process(l * gain, r * gain, self.state.limiter_enabled);
                self.left[index] += l;
                self.right[index] += r;
            }
            *next += frames;
            if *next >= end
                && let Some((done, _)) = self.preview.take()
            {
                self.discard(Garbage::Preview(done));
            }
        }
    }

    /// Renders `left.len()` frames from the current position, applying the events in them, and
    /// advances the position while playing. In a loop ending at `loop_end`, a hit nudged to
    /// before it from after it is left out: it belongs to what the loop does not play.
    fn render_span(&mut self, left: &mut [f32], right: &mut [f32], loop_end: Option<u64>) {
        let block_start = self.position;
        let block_end = block_start + left.len() as u64;
        let mut cursor = block_start;

        if self.playing {
            while let Some(&event) = self.state.events.get(self.next_event) {
                if event.frame >= block_end {
                    break;
                }
                let event_frame = event.frame.max(cursor);
                let offset = (event_frame - block_start) as usize;
                let segment_start = (cursor - block_start) as usize;
                if offset > segment_start {
                    self.render_segment(
                        &mut left[segment_start..offset],
                        &mut right[segment_start..offset],
                        Some(cursor),
                    );
                }
                let beyond = matches!(event.kind, EventKind::NoteOn { .. })
                    && loop_end.is_some_and(|end| event.grid >= end);
                if !beyond {
                    self.apply_event(event);
                }
                cursor = event_frame;
                self.next_event += 1;
            }
        }
        let segment_start = (cursor - block_start) as usize;
        let frame = self.playing.then_some(cursor);
        self.render_segment(
            &mut left[segment_start..],
            &mut right[segment_start..],
            frame,
        );

        if self.playing {
            self.position = block_end;
            self.telemetry.position.store(block_end, Ordering::Release);
        }
    }

    /// Renders instruments, and audio clips from `frame` when playing (`None` when stopped).
    fn render_segment(&mut self, left: &mut [f32], right: &mut [f32], frame: Option<u64>) {
        let frames = left.len().min(right.len());
        if frames == 0 {
            return;
        }
        let State {
            tracks,
            synths,
            chains,
            meters,
            inputs,
            order,
            bank,
            ..
        } = &mut *self.state;
        crate::sends::clear(inputs, frames);
        // This segment's stretch of the input block, the same for every track hearing it.
        let input = self.input.as_deref_mut().map(|input| input.take(frames));
        let send_buf = &mut self.send_buf;
        let delay_buf = &mut self.delay_buf;
        let glide = self.glide;
        let edge = self.stop_fade;
        let tap = &self.telemetry.tap;
        // Sidechain sources before the compressors that read them (`crate::sidechain`).
        for &index in order.iter() {
            let (Some(track), Some(synth), Some(chain)) = (
                tracks.get_mut(index),
                synths.get_mut(index),
                chains.get_mut(index),
            ) else {
                continue;
            };
            if track.bus {
                continue;
            }
            let audio = frame.filter(|_| !track.audio.is_empty());
            // The input this track hears, playing or not.
            let heard = input
                .filter(|_| track.monitors)
                .and_then(|input| input.sides(track.input));
            // A track with effects runs on while stopped: its echoes and reverb ring out.
            if synth.is_none()
                && audio.is_none()
                && chain.is_none()
                && track.tail.is_none()
                && track.was.is_none()
                && heard.is_none()
                && !track.group
            {
                // Nothing sounds, so nothing can click: a fader, mute or solo changed now
                // is there at once, and playback does not start with a glide from before.
                track.current = [track.gain * track.pan_left, track.gain * track.pan_right];
                for send in &mut track.sends {
                    send.current = send.target(track.volume_db, track.pan);
                }
                bank.silence(index, frames);
                continue;
            }
            let buffer = &mut self.track_buf[..frames];
            buffer.fill(0.0);
            let [effect_l, effect_r] = &mut self.effect_buf;
            let mut stereo_ready = track.group;
            if track.group {
                let [input_l, input_r] = &inputs[index];
                effect_l[..frames].copy_from_slice(&input_l[..frames]);
                effect_r[..frames].copy_from_slice(&input_r[..frames]);
            }
            if let Some(synth) = synth.as_mut() {
                if synth.is_stereo() {
                    synth.render_stereo(&mut effect_l[..frames], &mut effect_r[..frames]);
                    stereo_ready = true;
                } else {
                    synth.render_add(buffer);
                }
                meters.set_playhead(index, synth.playhead());
            }
            if (audio.is_some() || track.tail.is_some() || track.was.is_some() || heard.is_some())
                && !stereo_ready
            {
                // Audio clips are stereo: they join the pair the effects run on.
                effect_l[..frames].fill(0.0);
                effect_r[..frames].fill(0.0);
                stereo_ready = true;
            }
            if let Some(start) = audio {
                let (out_l, out_r) = (&mut effect_l[..frames], &mut effect_r[..frames]);
                match track.head {
                    Some((resume, done)) if done < edge => {
                        // Clips that began before the resume point fade in; later ones play
                        // from their own start.
                        crate::audio_clips::render_add_where(
                            &track.audio,
                            start,
                            out_l,
                            out_r,
                            |region| region.start >= resume,
                        );
                        crate::audio_clips::render_ramped(
                            &track.audio,
                            start,
                            crate::audio_clips::Ramp::In {
                                resume,
                                done,
                                length: edge,
                            },
                            out_l,
                            out_r,
                        );
                        track.head = Some((resume, done + frames as u32));
                    }
                    _ => {
                        track.head = None;
                        crate::audio_clips::render_add(&track.audio, start, out_l, out_r);
                    }
                }
            }
            if let Some([in_l, in_r]) = heard {
                // On top of its clips, before its effects, fader and sends.
                for (out, sample) in effect_l[..frames].iter_mut().zip(in_l) {
                    *out += sample;
                }
                for (out, sample) in effect_r[..frames].iter_mut().zip(in_r) {
                    *out += sample;
                }
            }
            if let Some((at, done)) = track.tail {
                crate::audio_clips::render_ramped(
                    &track.audio,
                    at,
                    crate::audio_clips::Ramp::Out { done, length: edge },
                    &mut effect_l[..frames],
                    &mut effect_r[..frames],
                );
                let done = done + frames as u32;
                track.tail = (done < edge).then_some((at + frames as u64, done));
            }
            if let Some((at, done)) = track.was {
                crate::audio_clips::render_ramped(
                    &track.was_audio,
                    at,
                    crate::audio_clips::Ramp::Out { done, length: edge },
                    &mut effect_l[..frames],
                    &mut effect_r[..frames],
                );
                let done = done + frames as u32;
                track.was = (done < edge).then_some((at + frames as u64, done));
            }
            let mut none = crate::effects::EffectChain::default();
            let delayed = track.delay.frames() > 0;
            let [delay_l, delay_r] = &mut *delay_buf;
            let (out_l, out_r) = if delayed || track.into.is_some() {
                delay_l[..frames].fill(0.0);
                delay_r[..frames].fill(0.0);
                (&mut delay_l[..frames], &mut delay_r[..frames])
            } else {
                (&mut left[..frames], &mut right[..frames])
            };
            let chain = chain.as_deref_mut().unwrap_or(&mut none);
            let mono = chain.is_empty() && !stereo_ready;
            let keys = (!track.links.is_empty()).then(|| crate::sidechain::Keys {
                links: &mut track.links,
                bank,
            });
            let peak = crate::render::mix_track(
                buffer,
                stereo_ready,
                (chain, keys),
                [&mut effect_l[..frames], &mut effect_r[..frames]],
                &mut track.current,
                [track.gain * track.pan_left, track.gain * track.pan_right],
                glide,
                out_l,
                out_r,
            );
            let source: [&[f32]; 2] = if mono {
                [&buffer[..], &buffer[..]]
            } else {
                [&effect_l[..frames], &effect_r[..frames]]
            };
            tap.write(index, source);
            bank.write(index, source);
            if !track.sends.is_empty() {
                crate::sends::feed(
                    &mut track.sends,
                    track.volume_db,
                    track.pan,
                    source,
                    glide,
                    inputs,
                    send_buf,
                );
            }
            if let Some([group_l, group_r]) = track.into.map(|group| &mut inputs[group]) {
                crate::render::add_delayed(&mut track.delay, delay_buf, frames, group_l, group_r);
            } else if delayed {
                crate::render::add_delayed(&mut track.delay, delay_buf, frames, left, right);
            }
            if let Some(meter) = meters.peaks.get(index) {
                raise_pair(meter, peak);
            }
        }

        // The returns, after every track has fed them.
        for &index in order.iter() {
            let (Some(track), Some(chain)) = (tracks.get_mut(index), chains.get_mut(index)) else {
                continue;
            };
            if !track.bus {
                continue;
            }
            let [input_l, input_r] = &inputs[index];
            let [effect_l, effect_r] = &mut self.effect_buf;
            effect_l[..frames].copy_from_slice(&input_l[..frames]);
            effect_r[..frames].copy_from_slice(&input_r[..frames]);
            let buffer = &mut self.track_buf[..frames];
            buffer.fill(0.0);
            let mut none = crate::effects::EffectChain::default();
            let delayed = track.delay.frames() > 0;
            let [delay_l, delay_r] = &mut *delay_buf;
            let (out_l, out_r) = if delayed {
                delay_l[..frames].fill(0.0);
                delay_r[..frames].fill(0.0);
                (&mut delay_l[..frames], &mut delay_r[..frames])
            } else {
                (&mut left[..frames], &mut right[..frames])
            };
            let keys = (!track.links.is_empty()).then(|| crate::sidechain::Keys {
                links: &mut track.links,
                bank,
            });
            let peak = crate::render::mix_track(
                buffer,
                true,
                (chain.as_deref_mut().unwrap_or(&mut none), keys),
                [&mut effect_l[..frames], &mut effect_r[..frames]],
                &mut track.current,
                [track.gain * track.pan_left, track.gain * track.pan_right],
                glide,
                out_l,
                out_r,
            );
            tap.write(index, [&effect_l[..frames], &effect_r[..frames]]);
            bank.write(index, [&effect_l[..frames], &effect_r[..frames]]);
            if delayed {
                crate::render::add_delayed(&mut track.delay, delay_buf, frames, left, right);
            }
            if let Some(meter) = meters.peaks.get(index) {
                raise_pair(meter, peak);
            }
        }
    }

    fn apply_event(&mut self, event: ScheduledEvent) {
        if !event.sounds(self.pass) {
            return;
        }
        let Some(Some(synth)) = self.state.synths.get_mut(event.track_index) else {
            return;
        };
        match event.kind {
            EventKind::NoteOn {
                note_id,
                pitch,
                velocity,
            } => synth.note_on(note_id, pitch, velocity),
            EventKind::NoteOff { note_id, .. } => synth.note_off(note_id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Renderer;
    use justice_core::{Param, SynthParam, TICKS_PER_QUARTER, Tempo, demo_project};
    use justice_dsp::math::equal_power_pan;

    fn demo() -> Project {
        demo_project(
            "Live",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    /// How late live output is behind an export: the master limiter's look-ahead.
    fn master_latency() -> usize {
        justice_dsp::limiter::latency_at(48_000.0)
    }

    /// Plays `frames` from the start in `buffer`-frame callbacks, lined up with an export
    /// (the limiter's look-ahead dropped from the start).
    fn play_from(
        handle: &mut EngineHandle,
        player: &mut LivePlayer,
        frames: usize,
        buffer: usize,
    ) -> Vec<f32> {
        handle.play(0.0);
        let mut out = vec![0.0; (frames + master_latency()) * 2];
        for chunk in out.chunks_mut(buffer * 2) {
            player.process(chunk, 2);
        }
        out.drain(..master_latency() * 2);
        out
    }

    fn play(project: &Project, frames: usize, buffer: usize) -> Vec<f32> {
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(project);
        play_from(&mut handle, &mut player, frames, buffer)
    }

    #[test]
    fn an_audio_clip_plays_from_its_frame_live_as_in_an_export() {
        use justice_core::{AudioClip, ClipId, Track, TrackKind};
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("loop.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..1_000_i32 {
            writer.write_sample((i * 30) as i16).unwrap();
        }
        writer.finalize().unwrap();

        let mut project = demo();
        let mut track = Track::new(TrackId::new(900), "Audio", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip {
            id: ClipId::new(901),
            name: "Loop".into(),
            // Beat two at 120 bpm: frame 24000.
            start_tick: TICKS_PER_QUARTER,
            length_ticks: TICKS_PER_QUARTER,
            source: path.display().to_string(),
            offset_frames: 0,
            gain_db: 0.0,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            gain_points: Vec::new(),
            pitch_semitones: 0.0,
            stretch: 1.0,
            follow_tempo: false,
            muted: false,
            takes: Vec::new(),
            comp: Vec::new(),
            crossfade: Default::default(),
            reversed: false,
        }));
        project.tracks = vec![track.into()];
        project.next_id = 902;
        project.master.limiter_enabled = false;

        let live = play(&project, 48_000, 300);
        let offline = Renderer::new(&project, 48_000)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let first = live.iter().position(|s| s.abs() > 1.0e-6).expect("sound");
        assert_eq!(
            first / 2,
            24_001,
            "the file's first frame is 0, its second the first sound"
        );
        assert!(
            live.iter()
                .zip(&offline)
                .all(|(a, b)| (a - b).abs() < 1.0e-6)
        );
    }

    /// The largest change between two neighbouring output samples, per side.
    fn largest_step(out: &[f32]) -> f32 {
        out.chunks_exact(2)
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| {
                (pair[1][0] - pair[0][0])
                    .abs()
                    .max((pair[1][1] - pair[0][1]).abs())
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn audio_clips_fade_when_playback_starts_stops_or_loops_inside_them() {
        use justice_core::{AudioClip, ClipId, Track, TrackKind};
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        // Two seconds of a loud 220 Hz sine.
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..96_000 {
            let phase = i as f32 * 220.0 * std::f32::consts::TAU / 48_000.0;
            writer
                .write_sample((phase.sin() * 26_000.0) as i16)
                .unwrap();
        }
        writer.finalize().unwrap();
        let mut project = demo();
        let mut track = Track::new(TrackId::new(900), "Audio", TrackKind::Audio);
        track.clips.push(Clip::Audio(AudioClip {
            id: ClipId::new(901),
            name: "Tone".into(),
            start_tick: 0,
            length_ticks: 4 * TICKS_PER_QUARTER,
            source: path.display().to_string(),
            offset_frames: 0,
            gain_db: 0.0,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            gain_points: Vec::new(),
            pitch_semitones: 0.0,
            stretch: 1.0,
            follow_tempo: false,
            muted: false,
            takes: Vec::new(),
            comp: Vec::new(),
            crossfade: Default::default(),
            reversed: false,
        }));
        project.tracks = vec![track.into()];
        project.next_id = 902;
        project.master.limiter_enabled = false;
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // The tone's own largest step between samples.
        let tone = 0.8 * 220.0 * std::f32::consts::TAU / 48_000.0;

        // Start in the middle of the clip, away from a zero crossing (frame 12240: a tenth
        // into a cycle), and stop 4800 frames later (again a tenth in).
        handle.play(0.51 * TICKS_PER_QUARTER as f64);
        let mut start = vec![0.0; 2 * 4_800];
        player.process(&mut start, 2);
        assert!(
            largest_step(&start) <= tone * 1.1,
            "start: {}",
            largest_step(&start)
        );

        // Stop in the middle: it fades out instead of cutting.
        handle.stop();
        let mut stop = vec![0.0; 2 * 4_800];
        player.process(&mut stop, 2);
        let joined: Vec<f32> = start.iter().chain(&stop).copied().collect();
        assert!(
            largest_step(&joined) <= tone * 1.1,
            "stop: {}",
            largest_step(&joined)
        );

        // A loop over half a beat wraps mid-sine, again and again, without a jump.
        handle.set_loop(Some((0.0, 0.37 * TICKS_PER_QUARTER as f64)));
        handle.play(0.0);
        let mut looping = vec![0.0; 2 * 48_000];
        player.process(&mut looping, 2);
        assert!(
            largest_step(&looping[2 * 4_800..]) <= tone * 1.1,
            "loop: {}",
            largest_step(&looping[2 * 4_800..])
        );

        // An edit that moves the clip in its file while it sounds, half a cycle here, fades
        // from one to the other.
        handle.set_loop(None);
        handle.play(0.51 * TICKS_PER_QUARTER as f64);
        let mut before = vec![0.0; 2 * 4_800];
        player.process(&mut before, 2);
        let mut moved = project.clone();
        if let Clip::Audio(clip) = &mut Arc::make_mut(&mut moved.tracks[0]).clips[0] {
            clip.offset_frames = 109;
        }
        handle.set_project(&moved);
        let mut after = vec![0.0; 2 * 4_800];
        player.process(&mut after, 2);
        let joined: Vec<f32> = before.iter().chain(&after).copied().collect();
        assert!(
            largest_step(&joined) <= tone * 1.4,
            "edit: {}",
            largest_step(&joined)
        );
        handle.set_project(&project);

        // Muted while stopped (or silenced by a solo): the next playback is silent from its
        // first sample, with no glide from the old level.
        handle.stop();
        let mut idle = vec![0.0; 2 * 4_800];
        player.process(&mut idle, 2);
        Arc::make_mut(&mut project.tracks[0]).mute = true;
        handle.set_project(&project);
        player.process(&mut idle, 2);
        handle.set_loop(None);
        handle.play(0.51 * TICKS_PER_QUARTER as f64);
        let mut muted = vec![0.0; 2 * 4_800];
        player.process(&mut muted, 2);
        assert!(muted.iter().all(|sample| *sample == 0.0), "a muted start");
    }

    #[test]
    fn moving_a_fader_or_the_master_during_playback_glides() {
        // A held pad; then its fader drops 40 dB and the master 12 dB at once, mid-note.
        let mut project = demo();
        project.master.limiter_enabled = false;
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut before = vec![0.0; 2 * 24_000];
        player.process(&mut before, 2);
        let mut quieter = project.clone();
        for track in &mut quieter.tracks {
            Arc::make_mut(track).volume_db -= 40.0;
            Arc::make_mut(track).pan = -1.0;
        }
        quieter.master.volume_db -= 12.0;
        handle.set_project(&quieter);
        let mut after = vec![0.0; 2 * 4_800];
        player.process(&mut after, 2);
        // Sample to sample, the cut is no bigger than the music's own movement.
        let music = largest_step(&before[before.len() - 9_600..]);
        let joined: Vec<f32> = before[before.len() - 9_600..]
            .iter()
            .chain(&after)
            .copied()
            .collect();
        assert!(
            largest_step(&joined) <= music * 1.05,
            "a jump: {} against the music's {music}",
            largest_step(&joined)
        );
        // And it got there: 100 ms later the level is down by about 52 dB.
        let tail = after[after.len() - 960..]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));
        let head = before[before.len() - 960..]
            .iter()
            .fold(0.0_f32, |m, s| m.max(s.abs()));
        assert!(tail < head * 0.01, "{tail} vs {head}");
    }

    /// The demo with its lead's volume falling from 0 to -40 dB over the first two seconds,
    /// the bass's cutoff sweeping and its pan moving.
    fn automated_demo() -> Project {
        let mut project = demo();
        let lead = project.tracks[0].id;
        let bass = project.tracks[1].id;
        let quarter = justice_core::TICKS_PER_QUARTER;
        let mut volume = justice_core::AutomationLane::new(justice_core::Param::TrackVolume(lead));
        volume.put(0, 0.0);
        volume.put(quarter * 4, -40.0);
        let mut cutoff = justice_core::AutomationLane::new(justice_core::Param::Synth(
            bass,
            justice_core::SynthParam::Cutoff,
        ));
        cutoff.put(0, 200.0);
        cutoff.put(quarter * 4, 8_000.0);
        let mut pan = justice_core::AutomationLane::new(justice_core::Param::TrackPan(bass));
        pan.put(0, -1.0);
        pan.put(quarter * 4, 1.0);
        Arc::make_mut(&mut project.tracks[0]).automation = vec![volume];
        Arc::make_mut(&mut project.tracks[1]).automation = vec![cutoff, pan];
        project.validate().expect("valid");
        project
    }

    #[test]
    fn automation_plays_live_as_in_an_export_at_any_buffer_size() {
        let project = automated_demo();
        let frames = 48_000 * 2;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let plain = Renderer::new(&demo(), frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert_ne!(offline, plain, "the automation changes the sound");
        for buffer in [37, 64, 256, 1_000] {
            let live = play(&project, frames, buffer);
            assert_eq!(live, offline, "buffer {buffer}");
        }
    }

    #[test]
    fn bends_and_controllers_play_live_as_in_an_export_at_any_buffer_size() {
        let mut project = demo();
        let quarter = justice_core::TICKS_PER_QUARTER;
        for (track, control) in [(0, Control::PitchBend), (1, Control::MOD_WHEEL)] {
            let track = Arc::make_mut(&mut project.tracks[track]);
            let Some(Clip::Midi(clip)) = track.clips.first_mut() else {
                panic!("the demo starts with notes");
            };
            let mut lane = justice_core::controls::ControlLane::new(control);
            lane.put(0, 0.0);
            lane.put(quarter * 2, 1.0);
            clip.controls.push(lane);
        }
        project.validate().expect("valid");
        let frames = 48_000 * 2;
        let render = |project: &Project| {
            Renderer::new(project, frames as u64)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let offline = render(&project);
        assert_ne!(offline, render(&demo()), "they change the sound");
        for buffer in [37, 64, 1_000] {
            assert_eq!(play(&project, frames, buffer), offline, "buffer {buffer}");
        }
    }

    /// The demo with its tempo halved from bar 2 (tick 3840, two seconds in) and 3/4 from
    /// bar 3.
    fn changed_demo() -> Project {
        let mut project = demo();
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 3_840,
            tempo: Tempo::new(60.0).unwrap(),
        }];
        project.signature_changes = vec![justice_core::SignatureChange {
            bar: 2,
            signature: justice_core::TimeSignature::new(3, 4).unwrap(),
        }];
        assert!(project.validate().is_ok());
        project
    }

    #[test]
    fn a_song_with_a_tempo_change_plays_live_as_in_an_export() {
        let project = changed_demo();
        let frames = 48_000 * 5;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let steady = Renderer::new(&demo(), frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert_ne!(offline, steady, "the change changes the song");
        assert_eq!(offline[..2 * 90_000], steady[..2 * 90_000], "not before it");
        for buffer in [64, 1_000] {
            assert_eq!(play(&project, frames, buffer), offline, "buffer {buffer}");
        }
    }

    #[test]
    fn the_metronome_follows_a_tempo_change() {
        let mut project = Project::new(
            "click",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 3_840,
            tempo: Tempo::new(60.0).unwrap(),
        }];
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.set_metronome(true);
        handle.play(0.0);
        let mut out = vec![0.0_f32; 2 * 250_000];
        for chunk in out.chunks_mut(2 * 256) {
            player.process(chunk, 2);
        }
        let left: Vec<f32> = out.chunks(2).map(|frame| frame[0]).collect();
        let loud = |at: usize| {
            left[at..at + 400]
                .iter()
                .fold(0.0_f32, |m, s| m.max(s.abs()))
        };
        // Four beats at 120 (24 000 frames), then a beat a second.
        for at in [0, 24_000, 48_000, 72_000, 96_000, 144_000, 192_000] {
            assert!(loud(at) > 0.1, "a click at {at}");
        }
        assert!(loud(120_000) < 1.0e-3, "none where 120 BPM would click");
    }

    #[test]
    fn a_loop_across_a_tempo_change_plays_the_hit_after_it_each_pass() {
        use justice_core::{
            Clip, ClipId, DrumSettings, DrumSound, Instrument, MidiClip, Note, NoteId, Track,
            TrackId,
        };
        let mut project = Project::new(
            "Loop",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 3_840,
            tempo: Tempo::new(60.0).unwrap(),
        }];
        let mut track = Track::instrument(
            TrackId::new(1),
            "Drums",
            Instrument::Drums(DrumSettings::default()),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Beat", 0, 7_680);
        let rim = DrumSound::Rim.pitch();
        // One beat after the change: frame 96 000 + 48 000.
        Arc::make_mut(&mut clip.notes).push(Note::new(NoteId::new(3), rim, 127, 4_800, 240));
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(Arc::new(track));
        project.next_id = 4;
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // From beat 3 at 120 (48 000) to two beats after the change (192 000).
        handle.set_loop(Some((1_920.0, 5_760.0)));
        let out = {
            handle.play(1_920.0);
            let mut out = vec![0.0; (3 * 144_000 + master_latency()) * 2];
            for chunk in out.chunks_mut(512) {
                player.process(chunk, 2);
            }
            out.drain(..master_latency() * 2);
            out
        };
        let loud = |from: usize, to: usize| out[from * 2..to * 2].iter().any(|s| s.abs() > 1e-3);
        for pass in 0..3 {
            let hit = pass * 144_000 + 96_000;
            assert!(
                !loud(pass * 144_000 + 1_000, hit - 100),
                "pass {pass}: quiet before"
            );
            assert!(loud(hit, hit + 2_400), "pass {pass}: the hit at {hit}");
        }
    }

    #[test]
    fn master_automation_fades_the_mix_live_as_in_an_export() {
        let mut project = demo();
        let quarter = justice_core::TICKS_PER_QUARTER;
        let mut volume = justice_core::AutomationLane::new(justice_core::Param::MasterVolume);
        volume.put(0, 0.0);
        volume.put_curved(quarter * 4, -50.0, None);
        volume.points[0].curve = 0.5;
        let mut limiter = justice_core::AutomationLane::new(justice_core::Param::MasterLimiter);
        limiter.put(0, 1.0);
        limiter.put(quarter * 2, 0.0);
        project.master_automation = vec![volume, limiter];
        project.validate().expect("valid");
        let frames = 48_000 * 2;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let rms = |from: usize, to: usize| {
            let part = &offline[from * 2..to * 2];
            (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt()
        };
        let (early, late) = (rms(0, 12_000), rms(84_000, 96_000));
        assert!(late < early * 0.05, "early {early}, late {late}");
        for buffer in [37, 64, 256, 1_000] {
            let live = play(&project, frames, buffer);
            assert_eq!(live, offline, "buffer {buffer}");
        }
    }

    #[test]
    fn the_limiters_ceiling_holds_live_as_in_an_export_and_can_be_automated() {
        use justice_core::Param;
        let mut project = demo();
        project.master.volume_db = 18.0;
        let frames = 48_000;
        let export = |project: &Project| {
            project.validate().expect("valid");
            Renderer::new(project, frames as u64)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let peak = |part: &[f32]| part.iter().fold(0.0_f32, |most, s| most.max(s.abs()));
        let usual = peak(&export(&project));
        assert!(
            usual <= db_to_linear(-1.0) && usual > db_to_linear(-3.0),
            "{usual}"
        );
        project.master.limiter_ceiling_db = -9.0;
        let low = export(&project);
        assert!(peak(&low) <= db_to_linear(-9.0) + 1.0e-6);
        assert_eq!(play(&project, frames, 256), low);
        // From the first quarter on, lower still.
        let mut lane = justice_core::AutomationLane::new(Param::MasterCeiling);
        lane.put(0, -2.0);
        lane.put(justice_core::TICKS_PER_QUARTER / 2, -12.0);
        project.master_automation = vec![lane];
        let moved = export(&project);
        assert!(peak(&moved[frames..]) <= db_to_linear(-12.0) + 1.0e-6);
        for buffer in [37, 256] {
            assert_eq!(play(&project, frames, buffer), moved, "buffer {buffer}");
        }
    }

    #[test]
    fn master_effects_shape_the_mix_live_as_in_an_export() {
        use justice_core::{Effect, EffectId, EffectKind, EffectParam, Param, TrackId};
        let plain = demo();
        let mut project = plain.clone();
        let echo = EffectId::new(project.alloc_id());
        let drive = EffectId::new(project.alloc_id());
        project.master.effects = vec![
            Effect::new(
                echo,
                EffectKind::Delay(justice_core::DelaySettings::default()),
            ),
            Effect::new(
                drive,
                EffectKind::Saturation(justice_core::SaturationSettings::default()),
            ),
        ];
        let param = Param::Effect(TrackId::MASTER, drive, EffectParam::SaturationDrive);
        let mut lane = justice_core::AutomationLane::new(param);
        lane.put(0, 0.0);
        lane.put(justice_core::TICKS_PER_QUARTER * 4, 18.0);
        project.master_automation = vec![lane];
        project.validate().expect("valid");
        let frames = 48_000 * 2;
        let export = |project: &Project| {
            Renderer::new(project, frames as u64)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let offline = export(&project);
        assert_ne!(offline, export(&plain));
        for buffer in [37, 64, 256, 1_000] {
            let live = play(&project, frames, buffer);
            assert_eq!(live, offline, "buffer {buffer}");
        }

        // An edit elsewhere keeps the echo's tail; taking the effects away ends it.
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        play_from(&mut handle, &mut player, 48_000, 256);
        project.name = "Edited".to_owned();
        handle.set_project(&project);
        let mut out = vec![0.0; 512];
        player.process(&mut out, 2);
        assert!(player.state.keep_master_chain && player.state.master_chain.is_some());
        handle.set_project(&plain);
        player.process(&mut out, 2);
        assert!(player.state.master_chain.is_none());
    }

    #[test]
    fn a_group_carries_its_members_live_as_in_an_export() {
        use justice_core::{Effect, EffectId, EffectKind, Track, TrackId};
        let plain = demo();
        let frames = 48_000;
        let export = |project: &Project| {
            project.validate().expect("valid");
            Renderer::new(project, frames as u64)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let rms = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        let outer = TrackId::new(200);
        let inner = TrackId::new(201);
        let mut project = plain.clone();
        project.master.limiter_enabled = false;
        let ungrouped = export(&project);
        for (id, output) in [(outer, None), (inner, Some(outer))] {
            let mut group = Track::new(id, "Group", TrackKind::Group);
            group.output = output;
            project.tracks.insert(0, Arc::new(group));
        }
        project.next_id = 300;
        for track in &mut project.tracks[2..4] {
            Arc::make_mut(track).output = Some(inner);
        }
        // At 0 dB in the centre groups change nothing.
        let grouped = export(&project);
        let far = |a: &[f32], b: &[f32]| {
            let off: Vec<f32> = a.iter().zip(b).map(|(a, b)| a - b).collect();
            rms(&off) / rms(b)
        };
        assert!(far(&grouped, &ungrouped) < 1.0e-4);
        // A send on a group gives what the same send on each member does.
        let sending = |ids: &[TrackId]| {
            let mut project = project.clone();
            let bus = TrackId::new(260);
            for track in &mut project.tracks {
                Arc::make_mut(track).pan = 0.0;
            }
            let back = Track::new(bus, "Return", TrackKind::Bus);
            project.tracks.push(Arc::new(back));
            for id in ids {
                let send = justice_core::TrackSend {
                    to: bus,
                    level_db: -6.0,
                    pre_fader: false,
                };
                project.track_mut(*id).expect("track").sends.push(send);
            }
            export(&project)
        };
        let members = [project.tracks[2].id, project.tracks[3].id];
        let (on_group, on_members) = (sending(&[inner]), sending(&members));
        assert!(far(&on_group, &on_members) < 1.0e-4);
        assert!(far(&on_group, &sending(&[])) > 0.1, "the return sounds");

        // Its effect, volume and mute act on the members together, live as exported.
        let mut shaped = project.clone();
        {
            let group = shaped.track_mut(inner).expect("group");
            group.volume_db = -6.0;
            group.effects.push(Effect::new(
                EffectId::new(250),
                EffectKind::Saturation(justice_core::SaturationSettings::default()),
            ));
        }
        let offline = export(&shaped);
        assert_ne!(offline, grouped);
        for buffer in [37, 256] {
            assert_eq!(play(&shaped, frames, buffer), offline, "buffer {buffer}");
        }
        shaped.track_mut(outer).expect("group").mute = true;
        let mut rest = plain.clone();
        rest.master.limiter_enabled = false;
        for track in &mut rest.tracks[..2] {
            Arc::make_mut(track).mute = true;
        }
        assert_eq!(
            export(&shaped),
            export(&rest),
            "only the third track is left"
        );
    }

    #[test]
    fn a_lane_that_starts_quiet_is_quiet_from_the_first_sample() {
        // Faders at 0 dB under lanes at -60 dB: the track's, then the master's.
        for master in [false, true] {
            let mut project = demo();
            let loud = Renderer::new(&project, 4_800).expect("renderer").render();
            let loud = loud.expect("render").stats.peak;
            let lane = |param| {
                let mut lane = justice_core::AutomationLane::new(param);
                lane.put(0, -60.0);
                lane
            };
            if master {
                project.master_automation = vec![lane(justice_core::Param::MasterVolume)];
            } else {
                for track in &mut project.tracks {
                    let volume = justice_core::Param::TrackVolume(track.id);
                    std::sync::Arc::make_mut(track).automation = vec![lane(volume)];
                }
            }
            let quiet = Renderer::new(&project, 4_800).expect("renderer").render();
            let quiet = quiet.expect("render").stats.peak;
            assert!(loud > 0.01 && quiet < loud * 0.01, "{quiet} of {loud}");
        }
    }

    #[test]
    fn the_tap_keeps_the_picked_track_before_its_fader() {
        let mut project = demo();
        for track in &mut project.tracks {
            std::sync::Arc::make_mut(track).volume_db = -60.0;
        }
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        handle.set_project(&project);
        handle.play(0.0);
        let telemetry = handle.telemetry();
        let mut out = vec![0.0; 2 * 512];
        player.process(&mut out, 2);
        assert_eq!(telemetry.tap().written(), 0, "nothing is kept unasked");
        telemetry.tap().listen(Some(0));
        for _ in 0..40 {
            player.process(&mut out, 2);
        }
        assert_eq!(telemetry.tap().written(), 40 * 512);
        let mut latest = vec![0.0_f32; 4_096];
        telemetry.tap().read(&mut latest);
        let peak = latest.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak > 0.01, "louder than the fader lets out: {peak}");
    }

    #[test]
    fn automated_volume_fades_the_track() {
        let mut project = automated_demo();
        // The lead alone.
        project.tracks.truncate(1);
        let frames = 48_000 * 2;
        let audio = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let rms = |from: usize, to: usize| {
            let part = &audio[from * 2..to * 2];
            (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt()
        };
        let early = rms(0, 12_000);
        let late = rms(84_000, 96_000);
        assert!(late < early * 0.1, "early {early}, late {late}");
    }

    #[test]
    fn live_output_matches_the_offline_render_at_any_buffer_size() {
        let project = demo();
        let frames = 48_000 * 2;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert!(
            offline.iter().any(|s| s.abs() > 0.01),
            "the demo makes sound"
        );
        for buffer in [37, 64, 128, 256, 1_000] {
            let live = play(&project, frames, buffer);
            assert_eq!(live, offline, "buffer {buffer}");
        }
    }

    /// The demo with a reverb return: the lead sends to it after its fader (automated),
    /// the bass before.
    fn demo_with_return() -> Project {
        use justice_core::{Effect, EffectId, EffectKind, ReverbSettings, TrackKind, TrackSend};
        let mut project = demo();
        let id = TrackId::new(project.alloc_id());
        let effect = EffectId::new(project.alloc_id());
        let mut bus = justice_core::Track::new(id, "Reverb", TrackKind::Bus);
        bus.effects.push(Effect::new(
            effect,
            EffectKind::Reverb(ReverbSettings::default()),
        ));
        bus.volume_db = -3.0;
        project.tracks.push(bus.into());
        let lead = std::sync::Arc::make_mut(&mut project.tracks[0]);
        lead.sends.push(TrackSend {
            to: id,
            level_db: -6.0,
            pre_fader: false,
        });
        let mut lane = justice_core::AutomationLane::new(justice_core::Param::Send(lead.id, id));
        lane.put(0, -40.0);
        lane.put(justice_core::TICKS_PER_QUARTER * 2, 0.0);
        lead.automation.push(lane);
        let bass = std::sync::Arc::make_mut(&mut project.tracks[1]);
        bass.sends.push(TrackSend {
            to: id,
            level_db: -12.0,
            pre_fader: true,
        });
        project.validate().expect("valid");
        project
    }

    #[test]
    fn with_a_return_live_output_matches_the_offline_render_at_any_buffer_size() {
        let project = demo_with_return();
        let frames = 48_000 * 2;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let dry = Renderer::new(&demo(), frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert_ne!(offline, dry, "the return adds to the mix");
        for buffer in [37, 64, 128, 256, 1_000] {
            let live = play(&project, frames, buffer);
            assert_eq!(live, offline, "buffer {buffer}");
        }
    }

    #[test]
    fn the_metronome_clicks_on_every_beat_and_only_when_on() {
        // An empty project at 120 BPM and 48 kHz: a beat is 24 000 frames.
        let project = Project::new(
            "click",
            SampleRate::new(48_000).unwrap(),
            justice_core::Tempo::new(120.0).unwrap(),
        );
        let render = |on: bool| {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            handle.set_metronome(on);
            handle.play(0.0);
            let mut out = vec![0.0_f32; 2 * 100_000];
            for chunk in out.chunks_mut(2 * 256) {
                player.process(chunk, 2);
            }
            out.chunks(2).map(|frame| frame[0]).collect::<Vec<_>>()
        };
        assert!(render(false).iter().all(|s| *s == 0.0), "off: silent");
        let left = render(true);
        for beat in 0..4 {
            let at = beat * 24_000;
            let loud = left[at..at + 400]
                .iter()
                .fold(0.0_f32, |m, s| m.max(s.abs()));
            assert!(loud > 0.1, "beat {beat} clicks");
            let before = left[at.saturating_sub(4_000)..at]
                .iter()
                .fold(0.0_f32, |m, s| m.max(s.abs()));
            assert!(beat == 0 || before < 1.0e-3, "silence before beat {beat}");
        }
        // The first beat of the bar is the louder one.
        let peak = |at: usize| {
            left[at..at + 400]
                .iter()
                .fold(0.0_f32, |m, s| m.max(s.abs()))
        };
        assert!(peak(0) > peak(24_000));
    }

    #[test]
    fn playhead_advances_only_while_playing() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let mut out = vec![0.0; 512];
        player.process(&mut out, 2);
        assert_eq!(handle.telemetry().position(), 0);
        handle.play(960.0);
        player.process(&mut out, 2);
        let start = (960.0 * handle.frames_per_tick()).round() as u64;
        assert!(handle.telemetry().is_playing());
        assert!(handle.telemetry().position() > start);
        handle.stop();
        player.process(&mut out, 2);
        let stopped = handle.telemetry().position();
        player.process(&mut out, 2);
        assert_eq!(handle.telemetry().position(), stopped);
    }

    /// The demo with every effect on its first track and a piano on its second.
    fn demo_with_effects() -> Project {
        use justice_core::{
            ChorusSettings, CompressorSettings, DelaySettings, Effect, EffectId, EffectKind,
            EqSettings, FilterEffectSettings, FilterKind, Instrument, PianoSettings,
            ReverbSettings, SaturationSettings,
        };
        let mut project = demo();
        let first = project.next_id;
        let lead = Arc::make_mut(&mut project.tracks[0]);
        lead.effects = vec![
            Effect::new(
                EffectId::new(first),
                EffectKind::Eq(EqSettings {
                    mid_gain_db: 6.0,
                    ..EqSettings::default()
                }),
            ),
            Effect::new(
                EffectId::new(first + 1),
                EffectKind::Compressor(CompressorSettings::default()),
            ),
            Effect::new(
                EffectId::new(first + 2),
                EffectKind::Delay(DelaySettings {
                    ping_pong: true,
                    ..DelaySettings::default()
                }),
            ),
            Effect::new(
                EffectId::new(first + 3),
                EffectKind::Reverb(ReverbSettings::default()),
            ),
            Effect::new(
                EffectId::new(first + 4),
                EffectKind::Filter(FilterEffectSettings {
                    kind: FilterKind::BandPass,
                    resonance: 3.0,
                    ..FilterEffectSettings::default()
                }),
            ),
            Effect::new(
                EffectId::new(first + 5),
                EffectKind::Saturation(SaturationSettings {
                    drive_db: 18.0,
                    mix: 0.7,
                    ..SaturationSettings::default()
                }),
            ),
            Effect::new(
                EffectId::new(first + 6),
                EffectKind::Chorus(ChorusSettings::default()),
            ),
        ];
        Arc::make_mut(&mut project.tracks[1]).instrument =
            Some(Instrument::Piano(PianoSettings::default()));
        project.next_id = first + 7;
        project.validate().expect("valid");
        project
    }

    #[test]
    fn effects_and_the_piano_play_live_as_in_an_export() {
        let project = demo_with_effects();
        let frames = 48_000 * 2;
        let offline = Renderer::new(&project, frames as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert!(offline.iter().all(|s| s.is_finite()));
        // The effects change the sound, and the reverb makes the sides differ.
        assert_ne!(offline, play(&demo(), frames, 64));
        assert!(offline.chunks(2).any(|f| (f[0] - f[1]).abs() > 1.0e-3));
        for buffer in [37, 128, 1_000] {
            assert_eq!(play(&project, frames, buffer), offline, "buffer {buffer}");
        }
    }

    /// The demo with its lead played by a test plugin, and a test plugin effect on its bass;
    /// and fresh plugins for it (each run needs its own).
    fn demo_with_plugins() -> (Project, impl Fn() -> crate::plugin::PluginSlots) {
        use crate::plugin::{PluginSlot, PluginSlots, tests::SinePlugin};
        use justice_core::{Effect, EffectId, EffectKind, Instrument, PluginDevice};
        let mut project = demo();
        let effect = EffectId::new(project.next_id);
        project.next_id += 1;
        let (lead, bass) = (project.tracks[0].id, project.tracks[1].id);
        Arc::make_mut(&mut project.tracks[0]).instrument =
            Some(Instrument::Plugin(PluginDevice::new("test.sine", "Sine")));
        Arc::make_mut(&mut project.tracks[1])
            .effects
            .push(Effect::new(
                effect,
                EffectKind::Plugin(PluginDevice::new("test.sine", "Sine")),
            ));
        let slots = move || {
            let mut slots = PluginSlots::new();
            slots.insert(
                (lead, None),
                PluginSlot::new(Box::new(SinePlugin::new(48_000.0, 0.0))),
            );
            // The bass passes through at half level, with a sine for no notes: just the input.
            slots.insert(
                (bass, Some(effect)),
                PluginSlot::new(Box::new(SinePlugin::new(48_000.0, 0.5))),
            );
            slots
        };
        (project, slots)
    }

    #[test]
    fn live_notes_play_a_plugin_instrument_while_stopped() {
        let (project, slots) = demo_with_plugins();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_plugins(slots());
        handle.set_project(&project);
        let mut out = vec![0.0; 9_600];
        // Buffers of 100 ms at set times: by the real clock, a pause here would move the
        // note into the next buffer.
        let start = Instant::now();
        let at = |buffer: u32| start + std::time::Duration::from_millis(100) * buffer;
        player.process_at(&mut out, 2, at(0));
        handle.meters().take(0);
        handle.note_on_at(0, 60, 100, at(0));
        player.process_at(&mut out, 2, at(1));
        let [left, right] = handle.meters().take(0);
        assert!(
            left.max(right) > 1.0e-2,
            "the plugin sounds: {left} {right}"
        );
        handle.note_off_at(0, 60, at(1));
        player.process_at(&mut out, 2, at(2));
        handle.meters().take(0);
        player.process_at(&mut out, 2, at(3));
        let [left, right] = handle.meters().take(0);
        assert!(left.max(right) < 1.0e-4, "released: {left} {right}");
    }

    /// A plugin effect that only delays its input by `frames`, and says so.
    struct LatePlugin {
        line: std::collections::VecDeque<[f32; 2]>,
    }

    impl crate::plugin::PluginProcessor for LatePlugin {
        fn process(
            &mut self,
            _transport: &crate::plugin::Transport,
            _events: &[crate::plugin::PluginEvent],
            io: [&mut [f32]; 2],
        ) {
            let [left, right] = io;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                self.line.push_back([*l, *r]);
                let [out_l, out_r] = self.line.pop_front().unwrap_or_default();
                *l = out_l;
                *r = out_r;
            }
        }
    }

    #[test]
    fn a_late_plugin_is_compensated_live_and_in_an_export() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{Effect, EffectId, EffectKind, PluginDevice};
        const LATE: u32 = 300;
        let mut project = demo();
        project.master.limiter_enabled = false;
        let effect = EffectId::new(project.next_id);
        project.next_id += 1;
        let bass = project.tracks[1].id;
        Arc::make_mut(&mut project.tracks[1])
            .effects
            .push(Effect::new(
                effect,
                EffectKind::Plugin(PluginDevice::new("test.late", "Late")),
            ));
        let late = || {
            let slot = PluginSlot::new(Box::new(LatePlugin {
                line: std::iter::repeat_n([0.0; 2], LATE as usize).collect(),
            }));
            slot.set_latency(LATE);
            let mut slots = PluginSlots::new();
            slots.insert((bass, Some(effect)), slot);
            slots
        };
        // Without the plugin, the same notes in the same places.
        let mut plain = project.clone();
        Arc::make_mut(&mut plain.tracks[1]).effects.clear();
        let frames = 96_000;
        let expected = Renderer::new(&plain, frames)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let exported = Renderer::with_plugins(&project, frames, None, &late())
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert_eq!(exported.len(), expected.len());
        let worst = exported
            .iter()
            .zip(&expected)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1.0e-6, "the export lines up: off by {worst}");

        // Live, the whole mix is late by the plugin's latency, every track alike.
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_plugins(late());
        handle.set_project(&project);
        let live = play_from(&mut handle, &mut player, frames as usize, 256);
        let shift = LATE as usize * 2;
        assert!(live[..shift].iter().all(|s| *s == 0.0));
        let worst = live[shift..]
            .iter()
            .zip(&expected)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1.0e-6, "live lines up: off by {worst}");
    }

    #[test]
    fn a_late_plugin_in_a_group_on_it_or_on_the_master_is_compensated() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{Effect, EffectId, EffectKind, PluginDevice, Track, TrackId, TrackSend};
        const LATE: u32 = 300;
        // The second and third track in a group, the second also sending to a return.
        let mut plain = demo();
        plain.master.limiter_enabled = false;
        let (group, bus) = (TrackId::new(200), TrackId::new(201));
        for (id, kind) in [(group, TrackKind::Group), (bus, TrackKind::Bus)] {
            plain.tracks.push(Arc::new(Track::new(id, "T", kind)));
        }
        let member = plain.tracks[1].id;
        for track in &mut plain.tracks[1..3] {
            Arc::make_mut(track).output = Some(group);
        }
        plain
            .track_mut(member)
            .expect("member")
            .sends
            .push(TrackSend {
                to: bus,
                level_db: -6.0,
                pre_fader: false,
            });
        plain.next_id = 300;
        let frames = 48_000;
        let render = |project: &Project, plugins: &PluginSlots| {
            Renderer::with_plugins(project, frames, None, plugins)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let worst = |a: &[f32], b: &[f32]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max)
        };
        let expected = render(&plain, &PluginSlots::new());
        assert!(expected.iter().any(|s| s.abs() > 0.01));
        for owner in [member, group, TrackId::MASTER] {
            let effect = EffectId::new(250);
            let mut project = plain.clone();
            project.effects_mut(owner).expect("owner").push(Effect::new(
                effect,
                EffectKind::Plugin(PluginDevice::new("test.late", "Late")),
            ));
            let late = || {
                let slot = PluginSlot::new(Box::new(LatePlugin {
                    line: std::iter::repeat_n([0.0; 2], LATE as usize).collect(),
                }));
                slot.set_latency(LATE);
                let mut slots = PluginSlots::new();
                slots.insert((owner, Some(effect)), slot);
                slots
            };
            let off = worst(&render(&project, &late()), &expected);
            assert!(off < 1.0e-6, "export, on {owner}: off by {off}");
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_plugins(late());
            handle.set_project(&project);
            let live = play_from(&mut handle, &mut player, frames as usize, 256);
            let off = worst(&live[LATE as usize * 2..], &expected);
            assert!(off < 1.0e-6, "live, on {owner}: off by {off}");
        }
    }

    /// A muted kick for the first second, a held pad for two, the pad's compressor keyed by
    /// the kick (`key` as its sidechain, its id 1).
    fn ducked(key: Option<u64>) -> Project {
        use justice_core::{
            Clip, ClipId, CompressorSettings, Effect, EffectId, EffectKind, Instrument, MidiClip,
            Note, NoteId, SubtractiveSettings, Track, TrackId,
        };
        let mut project = Project::new(
            "Ducked",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.master.limiter_enabled = false;
        let track = |id: u64, length: u64| {
            let mut track = Track::instrument(
                TrackId::new(id),
                "T",
                Instrument::Subtractive(SubtractiveSettings::default()),
            );
            let mut clip = MidiClip::new(ClipId::new(id * 10), "C", 0, 3_840);
            Arc::make_mut(&mut clip.notes).push(Note::new(
                NoteId::new(id * 10 + 1),
                if id == 1 { 36 } else { 64 },
                110,
                0,
                length,
            ));
            track.clips.push(Clip::Midi(clip));
            track
        };
        // The trigger is heard nowhere: muted, it still keys.
        let mut kick = track(1, 1_920);
        kick.mute = true;
        let mut pad = track(2, 3_840);
        pad.effects.push(Effect::new(
            EffectId::new(30),
            EffectKind::Compressor(CompressorSettings {
                threshold_db: -50.0,
                ratio: 20.0,
                attack_ms: 0.1,
                release_ms: 5.0,
                makeup_db: 0.0,
                sidechain: key.map(TrackId::new),
            }),
        ));
        project.tracks = vec![Arc::new(kick), Arc::new(pad)];
        project.next_id = 100;
        project
    }

    fn export(project: &Project, plugins: &crate::plugin::PluginSlots) -> Vec<f32> {
        Renderer::with_plugins(project, 96_000, None, plugins)
            .expect("renderer")
            .render()
            .expect("render")
            .samples
    }

    fn rms(samples: &[f32], (from, to): (usize, usize)) -> f32 {
        let part = &samples[from * 2..to * 2];
        (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt()
    }

    #[test]
    fn a_sidechain_turns_a_track_down_while_its_muted_source_sounds() {
        let plugins = crate::plugin::PluginSlots::new();
        // Keyed by the kick: the pad is down while the kick plays, back after it.
        let keyed = export(&ducked(Some(1)), &plugins);
        let (with, after) = (rms(&keyed, (12_000, 43_000)), rms(&keyed, (60_000, 91_000)));
        assert!(with < after * 0.5, "ducked {with} against {after}");
        // On its own sound, the pad is turned down alike all along.
        let own = export(&ducked(None), &plugins);
        let (first, second) = (rms(&own, (12_000, 43_000)), rms(&own, (60_000, 91_000)));
        assert!(
            (first / second - 1.0).abs() < 0.25,
            "{first} against {second}"
        );
        // A source that is gone is no sidechain: bit for bit the track's own.
        assert_eq!(export(&ducked(Some(99)), &plugins), own);
    }

    #[test]
    fn tracks_keying_each_other_play_live_as_in_an_export() {
        use justice_core::{CompressorSettings, Effect, EffectId, EffectKind, TrackId};
        let mut project = ducked(Some(1));
        Arc::make_mut(&mut project.tracks[0])
            .effects
            .push(Effect::new(
                EffectId::new(40),
                EffectKind::Compressor(CompressorSettings {
                    sidechain: Some(TrackId::new(2)),
                    ..CompressorSettings::default()
                }),
            ));
        let plugins = crate::plugin::PluginSlots::new();
        let exported = export(&project, &plugins);
        assert!(exported.iter().all(|s| s.is_finite()));
        assert!(exported.iter().any(|s| s.abs() > 0.01));
        let total = crate::latency::compensation(&project, &plugins).total as usize;
        let live = play(&project, 96_000 + total, 256);
        let worst = live[total * 2..]
            .iter()
            .zip(&exported)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1.0e-6, "live lines up: off by {worst}");
    }

    #[test]
    fn a_late_source_or_a_late_reader_lines_the_key_up_live_and_in_an_export() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{Effect, EffectId, EffectKind, PluginDevice};
        const LATE: u32 = 300;
        let plain = ducked(Some(1));
        let expected = export(&plain, &PluginSlots::new());
        // From 0.1 s on: a compressor that waits starts its settings' glide earlier, in the
        // silence before its sound, as any compressor behind a late plug-in does.
        const FROM: usize = 4_800 * 2;
        for on_source in [true, false] {
            // A plug-in that only delays: on the kick, or on the pad before its compressor.
            let mut project = plain.clone();
            let at = usize::from(!on_source);
            let effect = EffectId::new(50);
            Arc::make_mut(&mut project.tracks[at]).effects.insert(
                0,
                Effect::new(
                    effect,
                    EffectKind::Plugin(PluginDevice::new("test.late", "Late")),
                ),
            );
            let late = || {
                let slot = PluginSlot::new(Box::new(LatePlugin {
                    line: std::iter::repeat_n([0.0; 2], LATE as usize).collect(),
                }));
                slot.set_latency(LATE);
                let mut slots = PluginSlots::new();
                slots.insert((project.tracks[at].id, Some(effect)), slot);
                slots
            };
            let exported = export(&project, &late());
            let worst = exported[FROM..]
                .iter()
                .zip(&expected[FROM..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(
                worst < 1.0e-5,
                "source late {on_source}: the export is off by {worst}"
            );
            let total = crate::latency::compensation(&project, &late()).total as usize;
            assert_eq!(total, LATE as usize);
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_plugins(late());
            handle.set_project(&project);
            let live = play_from(&mut handle, &mut player, 96_000 + total, 256);
            let worst = live[total * 2 + FROM..]
                .iter()
                .zip(&expected[FROM..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(
                worst < 1.0e-5,
                "source late {on_source}: live is off by {worst}"
            );
        }
    }

    /// Hears its key: what comes out is the sidechain's sound alone.
    struct KeyOnly {
        key: [Vec<f32>; 2],
    }

    impl crate::plugin::PluginProcessor for KeyOnly {
        fn process(
            &mut self,
            _transport: &crate::plugin::Transport,
            _events: &[crate::plugin::PluginEvent],
            io: [&mut [f32]; 2],
        ) {
            for (out, key) in io.into_iter().zip(&mut self.key) {
                let frames = out.len();
                out.copy_from_slice(&key[..frames]);
                key.fill(0.0);
            }
        }

        fn key(&mut self, sound: [&[f32]; 2]) {
            for (kept, given) in self.key.iter_mut().zip(sound) {
                kept[..given.len()].copy_from_slice(given);
            }
        }
    }

    #[test]
    fn a_plug_in_hears_its_sidechain_live_and_in_an_export() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{Effect, EffectId, EffectKind, PluginDevice, TrackId};
        let build = |source: Option<u64>| {
            let mut project = ducked(None);
            let mut device = PluginDevice::new("test.key", "Key");
            device.sidechain = source.map(TrackId::new);
            Arc::make_mut(&mut project.tracks[1]).effects =
                vec![Effect::new(EffectId::new(60), EffectKind::Plugin(device))];
            project
        };
        let slots = |project: &Project| {
            let mut slots = PluginSlots::new();
            slots.insert(
                (project.tracks[1].id, Some(EffectId::new(60))),
                PluginSlot::new(Box::new(KeyOnly {
                    key: [
                        vec![0.0; INTERNAL_BLOCK_FRAMES],
                        vec![0.0; INTERNAL_BLOCK_FRAMES],
                    ],
                })),
            );
            slots
        };
        // The muted kick is heard only through the plug-in that listens to it.
        let (off, on) = (build(None), build(Some(1)));
        let peak = |sound: &[f32]| sound.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak(&export(&off, &slots(&off))) < f32::EPSILON);
        let keyed = export(&on, &slots(&on));
        assert!(peak(&keyed) > 0.01);
        let (mut handle, mut player) = EngineHandle::new(on.sample_rate);
        handle.set_plugins(slots(&on));
        handle.set_project(&on);
        let live = play_from(&mut handle, &mut player, 96_000, 256);
        let worst = live
            .iter()
            .zip(&keyed)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1.0e-5, "live is off by {worst}");
    }

    /// The engine's cost with 16 tracks, keyed or not, printed: a measurement to run by hand
    /// (`cargo test -- --ignored --nocapture sixteen`), with no limit a busy machine could
    /// fail.
    #[test]
    #[ignore = "a measurement, run by hand"]
    fn sixteen_tracks_cost_about_the_same_with_sidechains() {
        use justice_core::{CompressorSettings, Effect, EffectId, EffectKind, TrackId};
        let base = ducked(None);
        let build = |keyed: bool| {
            let mut project = base.clone();
            let pad = (*project.tracks[1]).clone();
            project.tracks.truncate(1);
            for n in 0..15_u64 {
                let mut track = pad.clone();
                track.id = TrackId::new(200 + n);
                for clip in &mut track.clips {
                    if let justice_core::Clip::Midi(midi) = clip {
                        midi.id = justice_core::ClipId::new(400 + n * 10);
                        for note in Arc::make_mut(&mut midi.notes) {
                            note.id = justice_core::NoteId::new(401 + n * 10);
                        }
                    }
                }
                track.effects = vec![Effect::new(
                    EffectId::new(300 + n),
                    EffectKind::Compressor(CompressorSettings {
                        sidechain: keyed.then_some(TrackId::new(1)),
                        ..CompressorSettings::default()
                    }),
                )];
                project.tracks.push(Arc::new(track));
            }
            project.next_id = 1_000;
            project
        };
        let time = |project: &Project| {
            let start = std::time::Instant::now();
            for _ in 0..3 {
                let _ = export(project, &crate::plugin::PluginSlots::new());
            }
            start.elapsed().as_secs_f64() / 3.0
        };
        let (plain, keyed) = (time(&build(false)), time(&build(true)));
        eprintln!("16 tracks, 2 s: {plain:.4} s without sidechains, {keyed:.4} s with");
    }

    /// A plugin effect whose gain is its parameter 7, set by parameter events at their
    /// frames.
    struct GainPlugin {
        gain: f32,
    }

    impl crate::plugin::PluginProcessor for GainPlugin {
        fn process(
            &mut self,
            _transport: &crate::plugin::Transport,
            events: &[crate::plugin::PluginEvent],
            io: [&mut [f32]; 2],
        ) {
            let [left, right] = io;
            for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                for event in events {
                    if let crate::plugin::PluginEvent::Param {
                        frame,
                        id: 7,
                        value,
                    } = *event
                        && frame as usize == index
                    {
                        self.gain = value as f32;
                    }
                }
                *l *= self.gain;
                *r *= self.gain;
            }
        }
    }

    #[test]
    fn plugin_parameter_automation_plays_live_as_in_an_export() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{AutomationLane, Effect, EffectId, EffectKind, Param, PluginDevice};
        let mut project = demo();
        project.master.limiter_enabled = false;
        let effect = EffectId::new(project.alloc_id());
        let bass = project.tracks[1].id;
        let track = Arc::make_mut(&mut project.tracks[1]);
        track.effects.push(Effect::new(
            effect,
            EffectKind::Plugin(PluginDevice::new("test.gain", "Gain")),
        ));
        let steady = project.clone();
        let mut lane = AutomationLane::new(Param::Plugin(bass, Some(effect), 7));
        lane.put(0, 0.0);
        lane.put(justice_core::TICKS_PER_QUARTER * 4, 1.0);
        Arc::make_mut(&mut project.tracks[1]).automation.push(lane);
        project.validate().expect("valid");
        let slots = || {
            let mut slots = PluginSlots::new();
            slots.insert(
                (bass, Some(effect)),
                PluginSlot::new(Box::new(GainPlugin { gain: 1.0 })),
            );
            slots
        };
        let frames = 48_000 * 2;
        let export = |project: &Project| {
            Renderer::with_plugins(project, frames as u64, None, &slots())
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let offline = export(&project);
        assert_ne!(offline, export(&steady), "the automation is heard");
        for buffer in [37, 64, 128, 1_000] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_plugins(slots());
            handle.set_project(&project);
            let out = play_from(&mut handle, &mut player, frames, buffer);
            assert_eq!(out, offline, "buffer {buffer}");
        }
    }

    /// A plugin effect following the song: a tremolo synced to the beat, silent unless the
    /// transport plays at the project's tempo and metre.
    struct BeatPlugin {
        tempo: f64,
    }

    impl crate::plugin::PluginProcessor for BeatPlugin {
        fn process(
            &mut self,
            transport: &crate::plugin::Transport,
            _events: &[crate::plugin::PluginEvent],
            io: [&mut [f32]; 2],
        ) {
            let [left, right] = io;
            let follows = transport.is_playing()
                && transport.tempo == self.tempo
                && (transport.numerator, transport.denominator) == (3, 4);
            for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                let beat = transport.beats_at(transport.frame + index as i64);
                let gain = if follows { beat.fract() as f32 } else { 0.0 };
                *l *= gain;
                *r *= gain;
            }
        }
    }

    #[test]
    fn plugins_follow_the_song_live_as_in_an_export() {
        use crate::plugin::{PluginSlot, PluginSlots};
        use justice_core::{Effect, EffectId, EffectKind, PluginDevice, Tempo, TimeSignature};
        let mut project = demo();
        project.master.limiter_enabled = false;
        project.tempo = Tempo::new(97.0).expect("tempo");
        project.time_signature = TimeSignature::new(3, 4).expect("metre");
        let effect = EffectId::new(project.alloc_id());
        let bass = project.tracks[1].id;
        Arc::make_mut(&mut project.tracks[1])
            .effects
            .push(Effect::new(
                effect,
                EffectKind::Plugin(PluginDevice::new("test.beat", "Beat")),
            ));
        project.validate().expect("valid");
        let slots = |tempo: f64| {
            let mut slots = PluginSlots::new();
            slots.insert(
                (bass, Some(effect)),
                PluginSlot::new(Box::new(BeatPlugin { tempo })),
            );
            slots
        };
        let frames = 48_000 * 2;
        let export = |slots: &PluginSlots| {
            Renderer::with_plugins(&project, frames as u64, None, slots)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        let offline = export(&slots(97.0));
        // The plugin heard 97 BPM in 3/4 while playing: a different tempo silences it.
        assert_ne!(
            offline,
            export(&slots(120.0)),
            "the plugin follows the song"
        );
        for buffer in [37, 64, 128, 1_000] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_plugins(slots(97.0));
            handle.set_project(&project);
            let out = play_from(&mut handle, &mut player, frames, buffer);
            assert_eq!(out, offline, "buffer {buffer}");
        }
    }

    #[test]
    fn plugins_play_live_as_in_an_export() {
        let (project, slots) = demo_with_plugins();
        let frames = 48_000 * 2;
        let offline = Renderer::with_plugins(&project, frames as u64, None, &slots())
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        assert!(offline.iter().all(|s| s.is_finite()));
        // The plugin is heard: the lead is a different sound from the demo's.
        assert_ne!(offline, play(&demo(), frames, 64));
        for buffer in [37, 128, 1_000] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_plugins(slots());
            handle.set_project(&project);
            let out = play_from(&mut handle, &mut player, frames, buffer);
            // A plugin instrument plays a block late: live, the whole mix waits for it;
            // the export trims that wait off.
            let late = crate::plugin::INSTRUMENT_LATENCY as usize * 2;
            assert!(out[..late].iter().all(|s| *s == 0.0), "buffer {buffer}");
            assert_eq!(
                out[late..],
                offline[..offline.len() - late],
                "buffer {buffer}"
            );
        }
    }

    #[test]
    fn a_plugin_without_a_slot_is_silent_and_an_edit_keeps_its_slot() {
        let (mut project, slots) = demo_with_plugins();
        // Only the lead plays, through no plugin at all: silence.
        for track in project.tracks.iter_mut().skip(1) {
            Arc::make_mut(track).mute = true;
        }
        assert!(play(&project, 4_800, 64).iter().all(|s| *s == 0.0));

        // With its plugin, the lead sounds; a volume change keeps the same player, so the
        // note goes on instead of restarting.
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_plugins(slots());
        handle.set_project(&project);
        handle.play(0.0);
        let mut out = vec![0.0; 2 * 4_800];
        player.process(&mut out, 2);
        assert!(out.iter().any(|s| s.abs() > 1.0e-3));
        Arc::make_mut(&mut project.tracks[0]).volume_db -= 1.0;
        handle.set_project(&project);
        let mut after = vec![0.0; 2 * 64];
        player.process(&mut after, 2);
        assert!(after.iter().any(|s| s.abs() > 1.0e-3));
    }

    #[test]
    fn an_instrument_taken_away_while_playing_falls_silent_and_comes_back() {
        let mut project = demo();
        for track in project.tracks.iter_mut().skip(1) {
            Arc::make_mut(track).mute = true;
        }
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut out = vec![0.0; 2 * 4_800];
        player.process(&mut out, 2);
        assert!(out.iter().any(|s| s.abs() > 1.0e-3));
        let instrument = Arc::make_mut(&mut project.tracks[0]).instrument.take();
        project.validate().expect("a track may have no instrument");
        handle.set_project(&project);
        // Past the fade over the change, nothing sounds, not even a note that was on.
        player.process(&mut out, 2);
        out.fill(1.0);
        player.process(&mut out, 2);
        assert!(out.iter().all(|s| s.abs() < 1.0e-6));
        // As after Ctrl+Z.
        Arc::make_mut(&mut project.tracks[0]).instrument = instrument;
        handle.set_project(&project);
        let mut out = vec![0.0; 2 * 48_000];
        player.process(&mut out, 2);
        assert!(out.iter().any(|s| s.abs() > 1.0e-3));
    }

    #[test]
    fn a_reverb_rings_on_after_a_knob_change_and_after_stopping() {
        let mut project = demo_with_effects();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut out = vec![0.0; 48_000];
        player.process(&mut out, 2);

        // A knob on the reverb keeps its tail: the chain is updated, not rebuilt.
        let track = project.tracks[0].id;
        let reverb = project.tracks[0].effects[3].id;
        Param::Effect(track, reverb, justice_core::EffectParam::ReverbMix)
            .set(&mut project, 0.6)
            .expect("mix");
        handle.set_project(&project);
        handle.stop();
        // Stopped: the notes are released, but echoes and reverb still sound half a second
        // later, when the synth's own release is long over.
        let tail = |player: &mut LivePlayer| {
            let mut out = vec![0.0; 2 * 36_000];
            player.process(&mut out, 2);
            out[2 * 24_000..]
                .iter()
                .fold(0.0_f32, |m, s| m.max(s.abs()))
        };
        let wet = tail(&mut player);

        let dry = demo();
        let (mut handle, mut player) = EngineHandle::new(dry.sample_rate);
        handle.set_project(&dry);
        handle.play(0.0);
        let mut out = vec![0.0; 48_000];
        player.process(&mut out, 2);
        handle.stop();
        let dry = tail(&mut player);
        assert!(wet > dry * 4.0 && wet > 1.0e-3, "{wet} vs {dry}");
    }

    #[test]
    fn a_knob_change_keeps_notes_sounding_and_changes_the_sound() {
        let mut project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut before = vec![0.0; 4_096];
        player.process(&mut before, 2);

        let track = project.tracks[0].id;
        Param::Synth(track, SynthParam::Cutoff)
            .set(&mut project, 200.0)
            .expect("cutoff");
        handle.set_project(&project);
        let mut after = vec![0.0; 4_096];
        player.process(&mut after, 2);

        // Not released: the lead is still sounding right after the change.
        assert!(after[..256].iter().any(|s| s.abs() > 1e-3));
        // And it sounds different from an unchanged run.
        let unchanged = play(&demo(), 4_096, 2_048);
        assert_ne!(&after[..], &unchanged[4_096..8_192]);
    }

    #[test]
    fn the_playhead_shows_a_requested_position_until_the_engine_applies_it() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(1_920.0);
        assert!(!handle.is_caught_up());
        assert!((handle.position_ticks() - 1_920.0).abs() < 1.0);
        let mut out = vec![0.0; 128];
        player.process(&mut out, 2);
        assert!(handle.is_caught_up());
        assert!(handle.position_ticks() > 1_920.0);
    }

    fn play_looped(buffer: usize, total: usize) -> (Vec<f32>, u64) {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // One bar at 120 BPM in 4/4: two seconds.
        let bar = project.ticks_per_bar() as f64;
        handle.set_loop(Some((bar, 2.0 * bar)));
        handle.play(bar);
        let mut out = vec![0.0; total * 2];
        for chunk in out.chunks_mut(buffer * 2) {
            player.process(chunk, 2);
        }
        (out, handle.telemetry().position())
    }

    #[test]
    fn a_loop_wraps_at_its_end_and_does_not_depend_on_the_buffer_size() {
        let rate = demo().sample_rate.get() as usize;
        // Two and a half passes through a two-second loop.
        let (reference, position) = play_looped(64, 5 * rate);
        let start = (2 * rate) as u64;
        assert!((start..2 * start).contains(&position), "{position}");
        assert!(
            (position - start) as usize == rate,
            "half way through the third pass"
        );
        for buffer in [37, 256, 1000] {
            let (out, _) = play_looped(buffer, 5 * rate);
            assert_eq!(out, reference, "buffer {buffer}");
        }
        // The second pass starts like the first: same notes from the same synth settings.
        let pass = 2 * rate * 2;
        let audible = |slice: &[f32]| slice.iter().any(|sample| sample.abs() > 1.0e-3);
        assert!(audible(&reference[pass..pass + 4_800]));
    }

    #[test]
    fn a_hit_swung_past_the_loop_end_plays_once_each_pass() {
        use justice_core::{
            Clip, ClipId, DrumSettings, DrumSound, Instrument, MidiClip, Note, NoteId, Swing,
            Track, TrackId,
        };
        let mut project = Project::new("Swing", demo().sample_rate, Tempo::new(120.0).unwrap());
        let rim = DrumSound::Rim.pitch();
        let mut track = Track::instrument(
            TrackId::new(1),
            "Drums",
            Instrument::Drums(DrumSettings::default()),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Beat", 0, 3_840);
        clip.swing = Swing {
            amount: 0.75,
            ..Swing::default()
        };
        // The last sixteenth, on the grid at 3600, plays at 3780: past a loop ending at 3700.
        Arc::make_mut(&mut clip.notes).push(Note::new(NoteId::new(3), rim, 127, 3_600, 240));
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(Arc::new(track));
        project.next_id = 4;
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.set_loop(Some((0.0, 3_700.0)));
        // 25 frames a tick: a pass is 92 500 frames.
        let pass = 92_500;
        let out = play_from(&mut handle, &mut player, 3 * pass, 256);
        let loud = |from: usize, to: usize| out[from * 2..to * 2].iter().any(|s| s.abs() > 1e-3);
        assert!(!loud(0, pass - 2_400), "nothing before the first wrap");
        for wrap in [pass, 2 * pass] {
            assert!(
                loud(wrap - 100, wrap + 2_400),
                "a hit at the wrap at {wrap}"
            );
            assert!(!loud(wrap + 12_000, wrap + pass - 2_400), "once only");
        }
    }

    #[test]
    fn a_step_with_a_chance_differs_by_pass_and_exports_as_the_first() {
        use justice_core::{
            Clip, ClipId, DrumSettings, DrumSound, Instrument, MidiClip, Note, NoteId, Track,
            TrackId, notes::steps::sounds,
        };
        let mut project = Project::new("Chance", demo().sample_rate, Tempo::new(120.0).unwrap());
        let mut track = Track::instrument(
            TrackId::new(1),
            "Drums",
            Instrument::Drums(DrumSettings::default()),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Beat", 0, 3_840);
        let mut note = Note::new(NoteId::new(3), DrumSound::Rim.pitch(), 127, 960, 240);
        note.chance = 50;
        // Belongs to the bar after the loop, nudged to before its end: never heard in it.
        let mut next = Note::new(NoteId::new(4), DrumSound::Rim.pitch(), 127, 2_880, 240);
        next.offset = -240;
        Arc::make_mut(&mut clip.notes).extend([note, next]);
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(Arc::new(track));
        project.next_id = 5;
        project.validate().expect("valid");
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.set_loop(Some((0.0, 2_880.0)));
        let pass = 72_000;
        let out = play_from(&mut handle, &mut player, 16 * pass, 256);
        let loud = |from: usize, to: usize| out[from * 2..to * 2].iter().any(|s| s.abs() > 1e-3);
        let expected: Vec<bool> = (0..16).map(|n| sounds(2, 3, 50, n)).collect();
        let heard: Vec<bool> = (0..16)
            .map(|n| loud(n * pass + 24_000, n * pass + 30_000))
            .collect();
        assert_eq!(heard, expected);
        assert!(expected.contains(&true) && expected.contains(&false));
        assert!((0..16).all(|n| !loud(n * pass + 65_000, (n + 1) * pass)));
        let export = Renderer::new(&project, pass as u64)
            .expect("renderer")
            .render()
            .expect("render")
            .samples;
        let first = export[24_000 * 2..30_000 * 2]
            .iter()
            .any(|s| s.abs() > 1e-3);
        assert_eq!(first, expected[0]);
    }

    #[test]
    fn playback_after_the_loop_end_plays_on() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let bar = project.ticks_per_bar() as f64;
        handle.set_loop(Some((0.0, bar)));
        handle.play(2.0 * bar);
        let mut out = vec![0.0; 9_600];
        player.process(&mut out, 2);
        assert!(handle.position_ticks() > 2.0 * bar);
    }

    /// Index of the demo's pad track, whose one long chord starts at tick 0.
    const PAD: usize = 2;

    #[test]
    fn playing_from_inside_a_held_note_sounds_it() {
        let project = demo();
        assert_eq!(project.tracks[PAD].name, "Pad");
        // The pad's attack is 600 ms: listen for half a second from each start.
        let pad_peak = |from: f64| {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            handle.play(from);
            let mut out = vec![0.0; 48_000];
            player.process(&mut out, 2);
            let [left, right] = handle.meters().take(PAD);
            left.max(right)
        };
        let from_start = pad_peak(0.0);
        let mid_note = pad_peak(project.ticks_per_bar() as f64);
        assert!(from_start > 1.0e-2, "{from_start}");
        assert!(
            mid_note > 0.8 * from_start,
            "the held chord is chased: {mid_note} vs {from_start}"
        );
    }

    #[test]
    fn an_edit_that_releases_notes_chases_them_back() {
        let mut project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut out = vec![0.0; 48_000];
        player.process(&mut out, 2);
        // A tempo change releases every note and remaps the playhead.
        project.tempo = Tempo::new(100.0).expect("tempo");
        handle.set_project(&project);
        player.process(&mut out, 2);
        handle.meters().take(PAD);
        // A second later the released chord has faded well down; a chased one is back.
        let mut later = vec![0.0; 48_000];
        player.process(&mut later, 2);
        handle.meters().take(PAD);
        player.process(&mut later, 2);
        let [left, right] = handle.meters().take(PAD);
        assert!(left.max(right) > 1.0e-3, "{left} {right}");
    }

    #[test]
    fn live_notes_sound_while_stopped_and_release_on_note_off() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let mut out = vec![0.0; 9_600];
        // At set times, as above: a pause here must not move the note.
        let start = Instant::now();
        player.process_at(&mut out, 2, start);
        handle.meters().take(0);
        handle.note_on_at(0, 60, 100, start);
        player.process_at(&mut out, 2, start + std::time::Duration::from_millis(100));
        let [left, right] = handle.meters().take(0);
        assert!(left.max(right) > 1.0e-2, "the lead sounds: {left} {right}");
        assert!(
            !handle.telemetry().is_playing(),
            "without starting playback"
        );
        handle.note_off(0, 60);
        // The lead's release is 220 ms to -60 dB: a second later it is silent.
        let mut later = vec![0.0; 96_000];
        player.process(&mut later, 2);
        handle.meters().take(0);
        player.process(&mut out, 2);
        let [left, right] = handle.meters().take(0);
        assert!(left.max(right) < 1.0e-4, "released: {left} {right}");
    }

    #[test]
    fn the_playhead_is_known_between_and_inside_buffers() {
        use std::time::Duration;
        let project = demo();
        let rate = project.sample_rate.as_f64();
        for buffer in [64_usize, 100, 512, 2_048] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            let start = Instant::now();
            let at = |frame: f64| start + Duration::from_secs_f64(frame / rate);
            let mut out = vec![0.0_f32; buffer * 2];
            player.process_at(&mut out, 2, at(0.0));
            handle.play(0.0);
            assert_eq!(handle.playhead_at(at(0.0)), None, "not playing yet");
            let mut first = None;
            for callback in 1..40_u32 {
                let began = f64::from(callback) * buffer as f64;
                player.process_at(&mut out, 2, at(began));
                for into in [-0.5, 0.0, 0.7] {
                    let when = began + into * buffer as f64;
                    let frame =
                        handle.playhead_at(at(when)).expect("playing") * handle.frames_per_tick();
                    // The song moves on with the clock, whatever the buffer or the block.
                    let origin = *first.get_or_insert(when - frame);
                    assert!((when - frame - origin).abs() < 0.01, "{buffer}: {frame}");
                    // Playing began with the first callback after it, a block later at most.
                    assert!(
                        (-0.01..=INTERNAL_BLOCK_FRAMES as f64 + 0.01)
                            .contains(&(origin - buffer as f64))
                    );
                }
            }
        }
    }

    /// Plays 16 notes arriving at spread-out moments between 256-frame callbacks and returns
    /// how late each starts, in frames, after it arrived. `stamped`: with the time it
    /// arrived; otherwise stamped as if it arrived when the next callback started (what
    /// applying it at the callback gives).
    fn live_note_delays(stamped: bool) -> Vec<i64> {
        use std::time::Duration;
        let project = demo();
        let rate = project.sample_rate.as_f64();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        const BUFFER: usize = 256;
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_secs_f64(frame as f64 / rate);
        let mut out = vec![0.0_f32; BUFFER * 2];
        let mut left = Vec::new();
        let mut callback = 0_u64;
        let mut run = |player: &mut LivePlayer, buffers: usize, left: &mut Vec<f32>| {
            for _ in 0..buffers {
                player.process_at(&mut out, 2, at(callback * BUFFER as u64));
                left.extend(out.chunks_exact(2).map(|frame| frame[0]));
                callback += 1;
            }
        };
        run(&mut player, 8, &mut left);
        let mut delays = Vec::new();
        for k in 0..16_u64 {
            // Into the window before the next callback, at a different point each time.
            let next = left.len() as u64;
            let arrival = next - BUFFER as u64 + (k * 97) % BUFFER as u64;
            let stamp = if stamped { at(arrival) } else { at(next) };
            handle.note_on_at(0, 60, 100, stamp);
            run(&mut player, 8, &mut left);
            handle.note_off_at(0, 60, at(left.len() as u64));
            run(&mut player, 90, &mut left);
            let onset = left[next as usize..]
                .iter()
                .position(|sample| sample.abs() > 1.0e-3)
                .expect("the note sounds") as u64
                + next;
            delays.push(onset as i64 - arrival as i64);
        }
        delays
    }

    #[test]
    fn live_notes_keep_their_timing_inside_a_buffer() {
        let spread = |delays: &[i64]| delays.iter().max().unwrap() - delays.iter().min().unwrap();
        let stamped = live_note_delays(true);
        let untimed = live_note_delays(false);
        println!(
            "jitter: stamped {} frames, untimed {} frames",
            spread(&stamped),
            spread(&untimed)
        );
        // Applied when the callback starts, a note is late by however long before it the key
        // went down: up to a whole buffer.
        assert!(spread(&untimed) > 200, "untimed {untimed:?}");
        // Stamped, every note is late by the same buffer and block.
        assert!(spread(&stamped) <= 2, "stamped {stamped:?}");
        // A buffer and a block, then the master limiter's look-ahead and the attack (both
        // the same for written notes).
        let latency = stamped[0];
        assert!((256 + 64..2 * 256).contains(&latency), "latency {latency}");
    }

    #[test]
    fn a_held_key_survives_an_edit_to_its_track() {
        let mut project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let mut out = vec![0.0; 9_600];
        handle.note_on(0, 60, 100);
        player.process(&mut out, 2);
        // Change the lead's notes: the schedule is new, the key is still down.
        edit_lead(&mut project, |notes| {
            notes.pop();
        });
        handle.set_project(&project);
        let mut later = vec![0.0; 96_000];
        player.process(&mut later, 2);
        handle.meters().take(0);
        player.process(&mut out, 2);
        let [left, right] = handle.meters().take(0);
        assert!(left.max(right) > 1.0e-2, "still sounding: {left} {right}");
    }

    #[test]
    fn editing_a_later_note_does_not_restart_the_sounding_ones() {
        let render = |edit: bool| {
            let mut project = demo();
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            // Into the first lead note, which is held when the edit lands.
            handle.play(120.0);
            let mut out = vec![0.0; 2 * 2_048];
            player.process(&mut out, 2);
            if edit {
                // The last lead note, bars away, an octave up.
                edit_lead(&mut project, |notes| {
                    notes.last_mut().expect("lead notes").pitch += 12;
                });
                handle.set_project(&project);
            }
            let mut after = vec![0.0; 2 * 4_800];
            player.process(&mut after, 2);
            after
        };
        assert_eq!(
            render(true),
            render(false),
            "the edit is inaudible until the note it moved"
        );
    }

    /// Edits the lead's first clip as the UI does: a new note list, so a new pointer.
    fn edit_lead(project: &mut Project, edit: impl FnOnce(&mut Vec<justice_core::Note>)) {
        let track = std::sync::Arc::make_mut(&mut project.tracks[0]);
        let justice_core::Clip::Midi(clip) = &mut track.clips[0] else {
            panic!("the lead's first clip is MIDI");
        };
        let mut notes = clip.notes.as_ref().clone();
        edit(&mut notes);
        clip.notes = std::sync::Arc::new(notes);
    }

    #[test]
    fn a_preview_plays_in_stereo_while_stopped_then_ends() {
        let project = Project::new(
            "Empty",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let sample = Arc::new(SampleBuffer::stereo(vec![0.5; 1_000], vec![-0.25; 1_000]));
        handle.preview(Some(sample.clone()));
        let mut out = vec![0.0; 2 * 2_048];
        player.process(&mut out, 2);
        let (left, right): (Vec<f32>, Vec<f32>) = out
            .chunks_exact(2)
            .map(|frame| (frame[0], frame[1]))
            .unzip();
        // Through the preview's limiter: as loud as a centred track at the master's volume,
        // late by the limiter's look-ahead.
        let late = justice_dsp::limiter::latency_at(48_000.0);
        let middle = late + 100..late + 900;
        let gain = PREVIEW_GAIN * justice_dsp::math::db_to_linear(project.master.volume_db);
        assert!(
            left[middle.clone()]
                .iter()
                .all(|s| (s - 0.5 * gain).abs() < 1e-4)
        );
        assert!(right[middle].iter().all(|s| (s + 0.25 * gain).abs() < 1e-4));
        assert!(
            left[late + 1_000..].iter().all(|s| s.abs() < 1e-6),
            "it ends with the file"
        );
        // The audio thread let go of it; the UI thread frees it.
        handle.collect_garbage();
        assert_eq!(Arc::strong_count(&sample), 1);
    }

    #[test]
    fn a_file_louder_than_full_scale_previews_limited_not_clipped() {
        let project = Project::new(
            "Empty",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // A float file peaking at +15.5 dB, like some drum kits' kicks.
        let hot: Vec<f32> = (0..4_800).map(|n| 6.0 * (n as f32 * 0.02).sin()).collect();
        handle.preview(Some(Arc::new(SampleBuffer::mono(hot))));
        let mut out = vec![0.0; 2 * 6_000];
        player.process(&mut out, 2);
        let peak = out.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak <= 1.0, "peak {peak}");
        assert!(peak > 0.8, "still loud: {peak}");
    }

    #[test]
    fn a_click_sounds_at_once_while_stopped_then_ends() {
        let project = Project::new(
            "Empty",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let mut out = vec![0.0; 2 * 4_096];
        player.process(&mut out, 2);
        assert!(out.iter().all(|sample| *sample == 0.0));
        handle.click(true);
        player.process(&mut out, 2);
        let peak = out.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        assert!(peak > 0.2 && peak <= 0.36, "peak {peak}");
        // About 40 ms later it has faded away.
        player.process(&mut out, 2);
        assert!(out.iter().all(|sample| sample.abs() < 1.0e-3));
    }

    /// A project with one audio track hearing the input as `monitor` says, and the master
    /// limiter off so levels read exactly.
    fn monitoring_project(monitor: justice_core::Monitor) -> Project {
        let mut project = Project::new(
            "Monitoring",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.master.limiter_enabled = false;
        project.master.volume_db = 0.0;
        let mut track = justice_core::Track::new(
            justice_core::TrackId::new(1),
            "Voice",
            justice_core::TrackKind::Audio,
        );
        track.monitor = monitor;
        project.tracks.push(Arc::new(track));
        project
    }

    /// Runs `blocks` engine blocks, pushing `per_block` frames of `level` into the input
    /// before each, as an input device on the output's clock would. Returns the last
    /// block's left channel.
    fn monitor_blocks(
        player: &mut LivePlayer,
        input: &mut rtrb::Producer<f32>,
        blocks: usize,
        per_block: usize,
        level: f32,
    ) -> Vec<f32> {
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        for _ in 0..blocks {
            for _ in 0..per_block {
                let _ = input.push(level);
            }
            player.process(&mut out, 2);
        }
        out.iter().step_by(2).copied().collect()
    }

    #[test]
    fn a_monitored_track_plays_the_input_and_lag_stays_bounded() {
        use justice_core::Monitor;
        let centre = equal_power_pan(0.0).0;
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        handle.set_project(&monitoring_project(Monitor::On));
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        let target = 4 * INTERNAL_BLOCK_FRAMES;
        handle.set_input(Some(InputFeed::new(ring, 1, target)));

        // A steady input reaches the master through the track, at its pan.
        let left = monitor_blocks(&mut player, &mut input, 200, INTERNAL_BLOCK_FRAMES, 0.5);
        for sample in left {
            assert!((sample - 0.5 * centre).abs() < 1e-4, "{sample}");
        }
        let telemetry = handle.telemetry();
        assert_eq!(
            telemetry.input_short_blocks(),
            0,
            "a steady input never runs dry"
        );
        assert_eq!(telemetry.input_skipped_frames(), 0);
        // Lag: what waits in the ring is the target, give or take a block.
        assert!(48_000 - input.slots() <= target + INTERNAL_BLOCK_FRAMES);

        // Short: the input stops. Silence, counted once, never stale samples.
        let left = monitor_blocks(&mut player, &mut input, 50, 0, 0.5);
        assert!(left.iter().all(|sample| sample.abs() < 1e-6));
        assert_eq!(telemetry.input_short_blocks(), 1);

        // Long: a pile-up past twice the target is skipped back to it in one block.
        for _ in 0..10_000 {
            let _ = input.push(0.25);
        }
        monitor_blocks(&mut player, &mut input, 1, 0, 0.0);
        assert!(telemetry.input_skipped_frames() > 0);
        assert!(
            48_000 - input.slots() <= target,
            "{}",
            48_000 - input.slots()
        );

        // Off: the same input is not heard.
        handle.set_project(&monitoring_project(Monitor::Off));
        let left = monitor_blocks(&mut player, &mut input, 50, INTERNAL_BLOCK_FRAMES, 0.5);
        assert!(left.iter().all(|sample| sample.abs() < 1e-6), "{left:?}");
        // Auto hears it only while armed.
        let mut armed = monitoring_project(Monitor::Auto);
        handle.set_project(&armed);
        let left = monitor_blocks(&mut player, &mut input, 50, INTERNAL_BLOCK_FRAMES, 0.5);
        assert!(left.iter().all(|sample| sample.abs() < 1e-6));
        Arc::make_mut(&mut armed.tracks[0]).armed = true;
        handle.set_project(&armed);
        let left = monitor_blocks(&mut player, &mut input, 50, INTERNAL_BLOCK_FRAMES, 0.5);
        assert!((left[0] - 0.5 * centre).abs() < 1e-3, "{}", left[0]);

        // Taking the input away silences it, and the old feed comes back to be freed.
        handle.set_input(None);
        let left = monitor_blocks(&mut player, &mut input, 50, INTERNAL_BLOCK_FRAMES, 0.5);
        assert!(left.iter().all(|sample| sample.abs() < 1e-3));
        handle.collect_garbage();
    }

    /// Renders `frames` frames, the output's delay taken off.
    fn run(player: &mut LivePlayer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        for chunk in out.chunks_mut(2 * 256) {
            player.process(chunk, 2);
        }
        out
    }

    #[test]
    fn after_a_count_in_the_song_plays_as_without_one() {
        // At 120 BPM a bar of 4/4 is two seconds: 96 000 frames, whole blocks.
        const COUNT: usize = 96_000;
        // Not with automation from the middle: a plain play glides to where it has the
        // levels there, which a count-in leaves the time for.
        for (from, project) in [(0.0, automated_demo()), (1_000.0, demo())] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            handle.play(from);
            let plain = run(&mut player, 48_000);

            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            handle.play_counted(from, 1);
            let counted = run(&mut player, COUNT + 48_000);
            assert!(counted[2 * COUNT..] == plain, "not the same from {from}");
            // Four clicks with the metronome off, the first the highest, and only those.
            let starts = clicks(&counted[..2 * COUNT]);
            assert_eq!(starts.len(), 4, "{starts:?}");
            for (beat, start) in starts.iter().enumerate() {
                let due = beat * 24_000 + master_latency();
                assert!(start.abs_diff(due) < 8, "{starts:?}");
            }
        }
    }

    #[test]
    fn the_bars_before_a_punch_play_with_clicks_up_to_it() {
        // An empty song: only clicks sound. A beat is half a second, a bar 3 840 ticks.
        let mut project = demo();
        project.tempo = Tempo::new(120.0).expect("tempo");
        project.tracks.clear();
        // By punch and song start, in beats; the last three lack song before the punch.
        for (punch, bars, from) in [(8, 1, 4), (4, 2, 0), (2, 1, 0), (0, 1, 0)] {
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            assert_eq!(handle.play_to_punch(punch * 960, bars), from * 960);
            let sound = run(&mut player, 24_000 * (4 * bars as usize + 4));
            let starts = clicks(&sound);
            // As many bars as asked for, and none from the punch on.
            assert_eq!(starts.len(), 4 * bars as usize, "punch {punch}: {starts:?}");
            for (beat, start) in starts.iter().enumerate() {
                let due = beat * 24_000 + master_latency();
                assert!(start.abs_diff(due) < 8, "punch {punch}: {starts:?}");
            }
            assert!(handle.telemetry().is_playing());
            // The next plain play does not click.
            handle.play(0.0);
            run(&mut player, 9_600);
            assert!(clicks(&run(&mut player, 48_000)).is_empty());
        }
    }

    #[test]
    fn a_song_just_opened_plays_its_stretched_clip_once_it_is_made() {
        let folder = tempfile::tempdir().expect("folder");
        let file = folder.path().join("tone.wav");
        crate::write_mono_wav(&file, 48_000, &vec![0.5; 48_000]).expect("write");
        let mut project = demo();
        project.tempo = Tempo::new(120.0).expect("tempo");
        let mut track = justice_core::Track::new(TrackId::new(900), "Loop", TrackKind::Audio);
        let mut clip = justice_core::AudioClip::new(
            justice_core::ClipId::new(901),
            "Loop",
            0,
            1_920,
            "tone.wav",
        );
        clip.stretch = 1.25;
        track.clips.push(Clip::Audio(clip));
        project.tracks = vec![track.into()];
        let peak = |sound: &[f32]| sound.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_sample_folder(Some(folder.path().to_path_buf()));
        handle.set_project(&project);
        handle.play(0.0);
        assert!(peak(&run(&mut player, 24_000)) < 1.0e-4, "not made yet");
        assert!(handle.make_wanted(), "it waits for its file");
        handle.set_project(&project);
        handle.play(0.0);
        assert!(peak(&run(&mut player, 24_000)) > 0.1, "it plays");
        assert!(!handle.make_wanted(), "nothing more to make");
    }

    #[test]
    fn a_count_in_seconds_clicks_each_second_whatever_the_tempo() {
        let mut project = demo();
        project.tempo = Tempo::new(97.0).expect("tempo");
        project.tracks.clear();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play_counted_seconds(0.0, 3);
        let sound = run(&mut player, 48_000 * 5);
        let starts = clicks(&sound);
        assert_eq!(starts.len(), 3, "{starts:?}");
        for (second, start) in starts.iter().enumerate() {
            assert!(start.abs_diff(second * 48_000 + master_latency()) < 72);
        }
        assert!(handle.telemetry().is_playing());
        // Before a punch the song plays; what it lacks is counted, in whole seconds.
        project.tempo = Tempo::new(120.0).expect("tempo");
        handle.set_project(&project);
        let bar = 3_840.0;
        assert!((handle.play_to_punch_seconds(11_520, 3) - 1.5 * bar).abs() < 1e-3);
        // At 1.5 s only one second of song fits: it starts at 0.5 s, two are counted.
        assert!((handle.play_to_punch_seconds(2_880, 3) - 960.0).abs() < 1e-3);
        let starts = clicks(&run(&mut player, 48_000 * 2 - 9_600));
        assert_eq!(starts.len(), 2, "{starts:?}");
    }

    /// Where clicks start in stereo sound, by the quiet before them.
    fn clicks(sound: &[f32]) -> Vec<usize> {
        let (mut starts, mut quiet) = (Vec::new(), 1_000);
        for (at, frame) in sound.chunks_exact(2).enumerate() {
            if frame[0].abs() > 1.0e-3 {
                if quiet >= 1_000 {
                    starts.push(at);
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        starts
    }

    #[test]
    fn a_count_in_follows_the_signature_where_the_song_starts() {
        let mut project = demo();
        project.tempo = Tempo::new(120.0).expect("tempo");
        project.signature_changes = vec![justice_core::SignatureChange {
            bar: 1,
            signature: justice_core::TimeSignature::new(7, 8).expect("signature"),
        }];
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // Seven eighths of a quarter second each.
        handle.play_counted(3_840.0, 2);
        let counted = run(&mut player, 2 * 7 * 12_000);
        let starts = clicks(&counted);
        assert_eq!(starts.len(), 14, "{starts:?}");
        let apart = starts.windows(2).map(|pair| pair[1] - pair[0]);
        assert!(apart.clone().all(|apart| apart.abs_diff(12_000) < 8));
    }

    #[test]
    fn a_count_in_is_told_by_the_clock_and_ends_with_a_stop() {
        let mut project = demo();
        project.tempo = Tempo::new(120.0).expect("tempo");
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play_counted(960.0, 1);
        let zero = Instant::now();
        let at = |seconds: f64| zero + std::time::Duration::from_secs_f64(seconds);
        let mut out = vec![0.0; 2 * 480];
        // Callbacks of 10 ms, on time.
        for callback in 0..250 {
            let now = f64::from(callback) * 0.01;
            player.process_at(&mut out, 2, at(now));
            let left = handle.count_left_at(at(now + 0.004));
            let playhead = handle.playhead_at(at(now + 0.004)).expect("applied");
            let due = 2.0 - (now + 0.004);
            if due > 0.0 {
                assert!((left.expect("counting") - due).abs() < 0.002, "at {now}");
                assert!((playhead - 960.0).abs() < 1.0e-6, "waits: {playhead}");
            } else {
                assert_eq!(left, None);
                assert!(
                    (playhead - (960.0 - due * 1_920.0)).abs() < 4.0,
                    "{playhead}"
                );
                // A key struck just before the song started, told afterwards.
                if due > -0.02 {
                    let early = handle.count_left_at(at(1.97)).expect("counting then");
                    assert!((early - 0.03).abs() < 0.002, "{early}");
                }
            }
            if callback < 199 {
                assert!(!handle.telemetry().is_playing());
            }
        }
        assert!(handle.telemetry().is_playing());
        handle.play_counted(0.0, 1);
        player.process(&mut out, 2);
        assert!(handle.count_left_at(Instant::now()).is_some());
        assert!(!handle.telemetry().is_playing());
        // A change of the song leaves the count alone; a stop ends it.
        handle.set_project(&demo());
        player.process(&mut out, 2);
        assert!(handle.count_left_at(Instant::now()).is_some());
        handle.stop();
        let after = run(&mut player, 144_000);
        assert!(!handle.telemetry().is_playing());
        assert_eq!(handle.count_left_at(Instant::now()), None);
        // The last second of three: the song's notes have rung out.
        let loudest = after[2 * 96_000..]
            .iter()
            .fold(0.0_f32, |l, s| l.max(s.abs()));
        assert!(loudest < 1.0e-4, "{loudest}");
    }

    #[test]
    fn a_take_begins_when_the_count_in_is_through() {
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        let mut project = monitoring_project(justice_core::Monitor::Off);
        project.tempo = Tempo::new(120.0).expect("tempo");
        handle.set_project(&project);
        let (mut input, ring) = rtrb::RingBuffer::new(200_000);
        for _ in 0..1_024 {
            input.push(0.5).expect("room");
        }
        handle.set_input(Some(InputFeed::new(ring, 1, INTERNAL_BLOCK_FRAMES)));
        let (take_ring, take) = rtrb::RingBuffer::new(200_000);
        handle.record(Some(Recorder::new(take_ring, 1)));
        handle.play_counted(960.0, 1);
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        let count = 96_000 / INTERNAL_BLOCK_FRAMES;
        for block in 0..count + 10 {
            for _ in 0..INTERNAL_BLOCK_FRAMES {
                let _ = input.push(0.5);
            }
            player.process(&mut out, 2);
            let recorded = (block + 1).saturating_sub(count) * INTERNAL_BLOCK_FRAMES;
            assert_eq!(take.slots(), recorded, "block {block}");
        }
        // Tick 960 is half a second in.
        assert_eq!(handle.telemetry().record_start(), Some(24_000));
    }

    #[test]
    fn a_recorded_click_lands_on_its_beat_once_compensated() {
        // A loopback: the output comes back into the input `ROUND_TRIP` frames later, as a
        // cable from the output to the input of a card would bring it.
        const ROUND_TRIP: usize = 300;
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        let mut project = monitoring_project(justice_core::Monitor::Off);
        project.master.limiter_enabled = true;
        handle.set_project(&project);
        handle.set_metronome(true);
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        handle.set_input(Some(InputFeed::new(ring, 1, 4 * INTERNAL_BLOCK_FRAMES)));
        let (take_ring, mut take) = rtrb::RingBuffer::new(48_000 * 2);
        handle.record(Some(Recorder::new(take_ring, 1)));
        handle.play(0.0);

        let mut cable = std::collections::VecDeque::from(vec![0.0_f32; ROUND_TRIP]);
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        let mut recorded = Vec::new();
        for _ in 0..(48_000 / INTERNAL_BLOCK_FRAMES) {
            player.process(&mut out, 2);
            for frame in out.chunks_exact(2) {
                cable.push_back(frame[0]);
                let _ = input.push(cable.pop_front().unwrap_or(0.0));
            }
            while let Ok(sample) = take.pop() {
                recorded.push(sample);
            }
        }
        let telemetry = handle.telemetry();
        let start = telemetry.record_start().expect("recorded") as f64;
        let lag = telemetry.record_lag();
        let delay = telemetry.output_delay() as f64;
        assert_eq!(telemetry.record_dropped(), 0);
        // Where the take begins in the song, with the round trip the devices would report.
        let take_start = start - lag - delay - ROUND_TRIP as f64;
        let click = recorded
            .iter()
            .position(|sample| sample.abs() > 1.0e-3)
            .expect("the click was recorded") as f64;
        // The first click is on beat one, frame 0 of the song.
        let lands = take_start + click;
        assert!(lands.abs() <= 1.0, "the click lands at frame {lands}");
    }

    #[test]
    fn a_loopback_measurement_finds_the_round_trip_recording_compensates() {
        // The cable of the recording test: what the measurement finds, less the input's
        // lag, must be the round trip a take is placed with.
        for round_trip in [300_usize, 1_789] {
            let (mut handle, mut player) =
                EngineHandle::new(SampleRate::new(48_000).expect("rate"));
            handle.set_project(&monitoring_project(justice_core::Monitor::Off));
            let (mut input, ring) = rtrb::RingBuffer::new(48_000);
            handle.set_input(Some(InputFeed::new(ring, 1, 4 * INTERNAL_BLOCK_FRAMES)));
            let frames = crate::loopback::recording_frames(48_000);
            let (heard, mut back) = rtrb::RingBuffer::new(frames + 1_024);
            handle.measure(Some(Measurer::new(crate::loopback::signal(48_000), heard)));
            let mut cable = std::collections::VecDeque::from(vec![0.0_f32; round_trip]);
            let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
            let mut recorded = Vec::new();
            while recorded.len() < frames {
                player.process(&mut out, 2);
                for frame in out.chunks_exact(2) {
                    cable.push_back(frame[0]);
                    let _ = input.push(cable.pop_front().unwrap_or(0.0));
                }
                while let Ok(sample) = back.pop() {
                    recorded.push(sample);
                }
            }
            let found = crate::loopback::find_chirps(&recorded, 48_000);
            let crate::loopback::RoundTrip::Found { frames, .. } =
                crate::loopback::round_trip(&found, 48.0)
            else {
                panic!("not found: {found:?}");
            };
            let measured = frames - handle.telemetry().measure_lag();
            assert!(
                (measured - round_trip as f64).abs() <= 1.0,
                "{measured} vs {round_trip}"
            );
            handle.measure(None);
        }
    }

    /// Drives a feed for `callbacks` output callbacks of 512 frames whose input bursts are
    /// due just before each. `land` says after how many blocks burst `n` turns up (0:
    /// before the callback, 8 or more: after it). Returns the mark after each callback; a
    /// burst on time is 512 frames ahead.
    fn marks(callbacks: usize, target: usize, land: impl Fn(usize) -> usize) -> Vec<f64> {
        const BURST: usize = 512;
        let telemetry = Telemetry::default();
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        let mut feed = InputFeed::new(ring, 1, target);
        let mut late = 0;
        let mut marks = Vec::with_capacity(callbacks);
        for n in 0..callbacks {
            let mut deliver = |bursts: usize| {
                for _ in 0..bursts * BURST {
                    let _ = input.push(0.1);
                }
            };
            deliver(std::mem::take(&mut late));
            let at = land(n);
            if at == 0 {
                deliver(1);
            }
            feed.start_callback(0);
            for block in 1..=BURST / INTERNAL_BLOCK_FRAMES {
                feed.pull(&telemetry);
                if at == block && block < BURST / INTERNAL_BLOCK_FRAMES {
                    deliver(1);
                }
            }
            late = usize::from(at >= BURST / INTERNAL_BLOCK_FRAMES);
            marks.push(feed.ahead.unwrap_or(0.0));
        }
        marks
    }

    #[test]
    fn the_input_lag_is_the_same_in_every_session_and_does_not_drift() {
        // Two and a half minutes each, after two seconds to settle. The input's thread and
        // the output's wake together, so a burst can land while the callback renders.
        let noise = |n: usize| (n as u32).wrapping_mul(2_654_435_761) >> 16;
        type Land = Box<dyn Fn(usize) -> usize>;
        let sessions: [(&str, Land); 6] = [
            ("always before", Box::new(|_| 0)),
            ("always during", Box::new(|_| 1)),
            (
                "anywhere during",
                Box::new(move |n| 1 + noise(n) as usize % 7),
            ),
            (
                "during, rarely before",
                Box::new(|n| usize::from(n % 3_000 != 100)),
            ),
            (
                "during or after",
                Box::new(move |n| if noise(n) % 10 < 3 { 8 } else { 2 }),
            ),
            ("before, then during", Box::new(|n| usize::from(n > 1_000))),
        ];
        for (name, land) in sessions {
            for target in [512, 1_536] {
                let marks = marks(14_000, target, &land);
                let settled = &marks[200..];
                let low = settled.iter().copied().fold(f64::MAX, f64::min);
                let high = settled.iter().copied().fold(f64::MIN, f64::max);
                assert!(
                    (low - 512.0).abs() < 1.0 && (high - 512.0).abs() < 1.0,
                    "{name}, target {target}: {low} to {high}"
                );
            }
        }
    }

    /// A loopback whose input arrives in bursts of a callback's length, each landing
    /// before or after the next output callback as `before` decides: what is waiting then
    /// jumps by a burst, though every frame comes back exactly `round_trip` late.
    struct BurstyCable {
        cable: std::collections::VecDeque<f32>,
        held: Vec<f32>,
        noise: u32,
    }

    impl BurstyCable {
        fn new(round_trip: usize) -> Self {
            Self {
                cable: std::collections::VecDeque::from(vec![0.0; round_trip]),
                held: Vec::new(),
                noise: 7,
            }
        }

        /// One output callback of `out.len() / 2` frames, the input delivered around it.
        fn cycle(
            &mut self,
            player: &mut LivePlayer,
            input: &mut rtrb::Producer<f32>,
            out: &mut [f32],
            before: f64,
        ) {
            self.noise = self
                .noise
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let early = f64::from(self.noise >> 8) / f64::from(1_u32 << 24) < before;
            if early {
                for sample in self.held.drain(..) {
                    let _ = input.push(sample);
                }
            }
            player.process(out, 2);
            for frame in out.chunks_exact(2) {
                self.cable.push_back(frame[0]);
                self.held.push(self.cable.pop_front().unwrap_or(0.0));
            }
            if !early && self.held.len() >= 2 * out.len() / 2 {
                // Two bursts held: the older goes in now, late.
                let burst = out.len() / 2;
                for sample in self.held.drain(..burst) {
                    let _ = input.push(sample);
                }
            }
        }
    }

    #[test]
    fn bursty_input_places_every_take_like_the_measurement() {
        const ROUND_TRIP: usize = 1_000;
        const CALLBACK: usize = 512;
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        let mut project = monitoring_project(justice_core::Monitor::Off);
        project.master.limiter_enabled = true;
        handle.set_project(&project);
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        handle.set_input(Some(InputFeed::new(ring, 1, 3 * CALLBACK)));
        let mut cable = BurstyCable::new(ROUND_TRIP);
        let mut out = vec![0.0; 2 * CALLBACK];
        // Settle, then measure with most bursts early.
        for _ in 0..200 {
            cable.cycle(&mut player, &mut input, &mut out, 0.9);
        }
        let frames = crate::loopback::recording_frames(48_000);
        let (heard, mut back) = rtrb::RingBuffer::new(frames + 4_096);
        handle.measure(Some(Measurer::new(crate::loopback::signal(48_000), heard)));
        let mut recorded = Vec::new();
        while recorded.len() < frames {
            cable.cycle(&mut player, &mut input, &mut out, 0.9);
            while let Ok(sample) = back.pop() {
                recorded.push(sample);
            }
        }
        let crate::loopback::RoundTrip::Found { frames: found, .. } =
            crate::loopback::round_trip(&crate::loopback::find_chirps(&recorded, 48_000), 48.0)
        else {
            panic!("the chirps were not found");
        };
        let measured = found - handle.telemetry().measure_lag();
        handle.measure(None);

        // Takes with the bursts falling otherwise: mostly late, then evenly.
        handle.set_metronome(true);
        for before in [0.1, 0.5, 0.9, 0.02, 0.0] {
            for _ in 0..100 {
                cable.cycle(&mut player, &mut input, &mut out, before);
            }
            let (take_ring, mut take) = rtrb::RingBuffer::new(48_000 * 4);
            handle.record(Some(Recorder::new(take_ring, 1)));
            handle.play(0.0);
            let mut recorded = Vec::new();
            for _ in 0..(48_000 / CALLBACK) {
                cable.cycle(&mut player, &mut input, &mut out, before);
                while let Ok(sample) = take.pop() {
                    recorded.push(sample);
                }
            }
            let telemetry = handle.telemetry();
            let start = telemetry.record_start().expect("recorded") as f64;
            let take_start =
                start - telemetry.record_lag() - telemetry.output_delay() as f64 - measured;
            let click = recorded
                .iter()
                .position(|sample| sample.abs() > 1.0e-3)
                .expect("the click was recorded") as f64;
            let lands = take_start + click;
            assert!(
                lands.abs() <= 8.0,
                "bursts early {before}: the click lands at {lands}"
            );
            handle.record(None);
            handle.stop();
            for _ in 0..20 {
                cable.cycle(&mut player, &mut input, &mut out, before);
            }
            handle.collect_garbage();
        }
    }

    #[test]
    fn a_looping_take_wraps_and_each_pass_lines_up_with_the_loop() {
        // The loopback of the test above, over a half-beat loop (12000 frames) entered
        // mid-way: the click on beat one comes round once a pass.
        const ROUND_TRIP: usize = 300;
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        let project = monitoring_project(justice_core::Monitor::Off);
        handle.set_project(&project);
        handle.set_metronome(true);
        handle.set_loop(Some((0.0, (TICKS_PER_QUARTER / 2) as f64)));
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        handle.set_input(Some(InputFeed::new(ring, 1, 4 * INTERNAL_BLOCK_FRAMES)));
        let (take_ring, mut take) = rtrb::RingBuffer::new(48_000 * 2);
        handle.record(Some(Recorder::new(take_ring, 1).looping()));
        handle.play((TICKS_PER_QUARTER / 4) as f64);

        let mut cable = std::collections::VecDeque::from(vec![0.0_f32; ROUND_TRIP]);
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        let mut recorded = Vec::new();
        for _ in 0..(48_000 / INTERNAL_BLOCK_FRAMES) {
            player.process(&mut out, 2);
            for frame in out.chunks_exact(2) {
                cable.push_back(frame[0]);
                let _ = input.push(cable.pop_front().unwrap_or(0.0));
            }
            while let Ok(sample) = take.pop() {
                recorded.push(sample);
            }
        }
        let telemetry = handle.telemetry();
        let start = telemetry.record_start().expect("recorded") as f64;
        assert_eq!(start, 6_000.0);
        let take_start =
            start - telemetry.record_lag() - telemetry.output_delay() as f64 - ROUND_TRIP as f64;
        // Each click begins a run of sound: where the first sample of each run is.
        let mut clicks = Vec::new();
        let mut quiet = usize::MAX;
        for (index, sample) in recorded.iter().enumerate() {
            if sample.abs() > 1.0e-3 {
                if quiet > 2_000 {
                    clicks.push(index as f64);
                }
                quiet = 0;
            } else {
                quiet = quiet.saturating_add(1);
            }
        }
        assert!(clicks.len() >= 3, "a click a pass: {clicks:?}");
        for (pass, click) in clicks.iter().enumerate() {
            // Pass k + 1 has the loop's start at (start of loop - take start) + k·length + length.
            let expected = (0.0 - take_start) + (pass as f64 + 1.0) * 12_000.0;
            assert!(
                (click - expected).abs() <= 1.0,
                "pass {pass}: {click} vs {expected}"
            );
        }
    }

    /// What a take holds of a counting input whose burst at callback `gap` comes one callback
    /// later, or never with `lost`.
    fn take_with_a_gap(gap: usize, lost: bool) -> Vec<f32> {
        let project = monitoring_project(justice_core::Monitor::Off);
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let (mut device, ring) = rtrb::RingBuffer::new(48_000);
        handle.set_input(Some(InputFeed::new(ring, 1, INTERNAL_BLOCK_FRAMES)));
        let (file, mut take) = rtrb::RingBuffer::new(1 << 20);
        handle.record(Some(Recorder::new(file, 1)));
        handle.play(0.0);
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        let mut next = 0.0_f32;
        let mut owed = false;
        for callback in 0..8_000 {
            let bursts = match callback {
                _ if callback == gap => 0,
                _ => 1 + usize::from(std::mem::take(&mut owed)),
            };
            for _ in 0..bursts * INTERNAL_BLOCK_FRAMES {
                next += 1.0;
                let _ = device.push(next);
            }
            if callback == gap {
                if lost {
                    next += INTERNAL_BLOCK_FRAMES as f32;
                } else {
                    owed = true;
                }
            }
            player.process(&mut out, 2);
        }
        std::iter::from_fn(|| take.pop().ok()).collect()
    }

    #[test]
    fn a_late_burst_leaves_no_silence_in_a_take() {
        for gap in [1_000, 4_000] {
            let take = take_with_a_gap(gap, false);
            let sound: Vec<f32> = take.into_iter().skip_while(|s| *s == 0.0).collect();
            assert!(sound.len() > 7_900 * INTERNAL_BLOCK_FRAMES);
            for pair in sound.windows(2) {
                assert!((pair[1] - pair[0] - 1.0).abs() < 1e-3, "{gap}: {pair:?}");
            }
        }
    }

    #[test]
    fn frames_the_input_lost_keep_their_time_in_a_take() {
        // While the feed first learns how far ahead the input runs, and after.
        for gap in [1_000, 4_000] {
            let take = take_with_a_gap(gap, true);
            let first = take.iter().position(|s| *s != 0.0).expect("sound");
            // At the end each sample is where it was played: silence stands for the lost.
            let passed = (take.len() - 1 - first) as f32;
            let played = take[take.len() - 1] - take[first];
            assert!((passed - played).abs() < 1.0, "{gap}: {passed} {played}");
            let silent = take[first..].iter().filter(|s| **s == 0.0).count();
            assert_eq!(silent, INTERNAL_BLOCK_FRAMES, "{gap}");
        }
    }

    #[test]
    fn tracks_hear_and_record_their_own_inputs_in_step() {
        let mut project = monitoring_project(justice_core::Monitor::On);
        let of = |id, input| {
            let id = justice_core::TrackId::new(id);
            let mut track = justice_core::Track::new(id, "In", justice_core::TrackKind::Audio);
            track.monitor = justice_core::Monitor::On;
            track.input = input;
            Arc::new(track)
        };
        let level = equal_power_pan(0.0).0;
        // Four channels at 0.1, 0.2, 0.3 and 0.4; the settings choose the second.
        for (input, heard) in [
            (None, [0.2, 0.2]),
            (Some(TrackInput::Off), [0.0, 0.0]),
            (Some(TrackInput::Mono(3)), [0.4, 0.4]),
            (Some(TrackInput::Stereo(2)), [0.3, 0.4]),
            (Some(TrackInput::Stereo(3)), [0.0, 0.0]),
        ] {
            project.tracks = vec![of(1, input)];
            let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
            handle.set_project(&project);
            let (mut device, ring) = rtrb::RingBuffer::new(48_000);
            let feed = InputFeed::new(ring, 4, INTERNAL_BLOCK_FRAMES);
            handle.set_input(Some(feed.hearing(TrackInput::Mono(1))));
            let (one, mut first) = rtrb::RingBuffer::new(48_000);
            let (two, mut second) = rtrb::RingBuffer::new(48_000);
            handle.record(Some(Recorder::onto(vec![
                (one, input, 2),
                (two, Some(TrackInput::Mono(0)), 1),
            ])));
            handle.play(0.0);
            let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
            for _ in 0..100 {
                for _ in 0..INTERNAL_BLOCK_FRAMES {
                    for sample in [0.1, 0.2, 0.3, 0.4] {
                        let _ = device.push(sample);
                    }
                }
                player.process(&mut out, 2);
            }
            for side in 0..2 {
                let wanted = heard[side] * level;
                assert!((out[side] - wanted).abs() < 1e-4, "{input:?}: {out:?}");
            }
            // As many frames in both files, each its own channels.
            assert_eq!(first.slots(), 2 * second.slots(), "{input:?}");
            let last = |ring: &mut rtrb::Consumer<f32>| {
                let all: Vec<f32> = std::iter::from_fn(|| ring.pop().ok()).collect();
                all[all.len() - 2..].to_vec()
            };
            assert_eq!(last(&mut first), heard, "{input:?}");
            assert_eq!(last(&mut second), [0.1, 0.1], "{input:?}");
        }
    }

    #[test]
    fn a_stereo_input_keeps_its_sides() {
        let (mut handle, mut player) = EngineHandle::new(SampleRate::new(48_000).expect("rate"));
        handle.set_project(&monitoring_project(justice_core::Monitor::On));
        let (mut input, ring) = rtrb::RingBuffer::new(48_000);
        handle.set_input(Some(InputFeed::new(ring, 2, INTERNAL_BLOCK_FRAMES)));
        let mut out = vec![0.0; 2 * INTERNAL_BLOCK_FRAMES];
        for _ in 0..100 {
            for _ in 0..INTERNAL_BLOCK_FRAMES {
                let _ = input.push(0.4);
                let _ = input.push(-0.2);
            }
            player.process(&mut out, 2);
        }
        let centre = equal_power_pan(0.0).0;
        assert!((out[0] - 0.4 * centre).abs() < 1e-4, "{}", out[0]);
        assert!((out[1] + 0.2 * centre).abs() < 1e-4, "{}", out[1]);
    }

    #[test]
    fn a_preview_follows_the_master_volume_like_a_track() {
        let mut project = Project::new(
            "Quiet master",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.master.volume_db = -6.0;
        project.master.limiter_enabled = false;
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        // Let the master's volume glide to -6 dB first.
        let mut out = vec![0.0; 2 * 48_000];
        player.process(&mut out, 2);
        handle.preview(Some(Arc::new(SampleBuffer::mono(vec![2.0; 4_000]))));
        let mut out = vec![0.0; 2 * 4_096];
        player.process(&mut out, 2);
        let late = justice_dsp::limiter::latency_at(48_000.0);
        let expected = 2.0 * PREVIEW_GAIN * justice_dsp::math::db_to_linear(-6.0);
        let left = out[2 * (late + 1_000)];
        // Over full scale, as on a track with the limiter off.
        assert!((left - expected).abs() < 1e-3, "{left} vs {expected}");
    }

    #[test]
    fn a_new_preview_replaces_the_one_playing() {
        let project = Project::new(
            "Empty",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        let first = Arc::new(SampleBuffer::mono(vec![0.5; 48_000]));
        handle.preview(Some(first.clone()));
        let mut out = vec![0.0; 2 * 256];
        player.process(&mut out, 2);
        handle.preview(None);
        player.process(&mut out, 2);
        // The first block after stopping may hold what was already rendered.
        player.process(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.0), "stopped");
        handle.collect_garbage();
        assert_eq!(Arc::strong_count(&first), 1);
    }

    #[test]
    fn replaced_programs_are_freed_on_the_ui_thread() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        let mut out = vec![0.0; 128];
        for _ in 0..10 {
            handle.set_project(&project);
            player.process(&mut out, 2);
        }
        assert!(handle.garbage.slots() < GARBAGE_CAPACITY);
        handle.collect_garbage();
        assert!(handle.garbage.is_empty());
    }

    #[test]
    fn meters_report_each_track() {
        let project = demo();
        let (mut handle, mut player) = EngineHandle::new(project.sample_rate);
        handle.set_project(&project);
        handle.play(0.0);
        let mut out = vec![0.0; 48_000];
        player.process(&mut out, 2);
        // The demo's lead is panned left.
        let [left, right] = handle.meters().take(0);
        assert!(left > right && right > 0.0, "{left} {right}");
        assert_eq!(handle.meters().take(0), [0.0; 2], "taking resets the peak");
        assert!(handle.telemetry().take_master_peak()[0] > 0.0);
        assert!(handle.telemetry().take_load() > 0.0);
    }
}
