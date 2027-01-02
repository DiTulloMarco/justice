//! Standard MIDI files: bytes in, bytes out.
//!
//! [`read`] takes formats 0, 1 and 2 and gives one [`Part`] for each channel of each of the
//! file's tracks that has notes, with all times in Justice's ticks. [`write`] gives a format 1
//! file: a track with the tempo and the time signatures, then one for each part. [`of_song`]
//! and [`of_clip`] say what is exported.
//!
//! Pitch bend and controllers come along as lanes ([`ControlLane`]). In a file they jump from
//! value to value; a lane goes in straight lines, so a value that was still for a while gets a
//! point right before the next, and a line is written as small steps.

use crate::controls::{Control, ControlLane};
use crate::{
    Clip, MidiClip, NoteId, Project, SignatureChange, SongTime, TICKS_PER_QUARTER, Tempo,
    TempoChange, TempoMap, TimeSignature, Track, TrackKind,
};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// The channel of drums in General MIDI, counted from 0.
pub const DRUM_CHANNEL: u8 = 9;
/// The most parts read from one file: far more than any song, few enough to show.
pub const MAX_PARTS: usize = 256;
/// The latest tick read: 1000 hours at 120 BPM. What a file claims beyond it is damage.
const LAST_TICK: u64 = 1_000 * 3_600 * 2 * TICKS_PER_QUARTER;
/// The longest name kept, in characters.
const LONGEST_NAME: usize = 80;
/// The largest number a file writes in its variable-length form.
const LARGEST_DELTA: u64 = 0x0FFF_FFFF;

/// A control still for longer than this stays where it is until it moves, instead of going
/// there in a line, ticks: a 32nd.
const STILL: u64 = TICKS_PER_QUARTER / 8;
/// How far from the file's values a lane may be, of 1: less than half a controller's step.
const CLOSE: f32 = 0.003;
/// The shortest step a line is written in, ticks.
const STEP: u64 = 10;

/// Why a file could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MidiFileError {
    /// It does not start as a MIDI file does.
    #[error("this is not a MIDI file")]
    NotMidi,
    /// It ends in the middle of something.
    #[error("the MIDI file is cut short")]
    Truncated,
    /// Its bytes make no sense as MIDI.
    #[error("the MIDI file is damaged")]
    Damaged,
    /// More than [`MAX_PARTS`].
    #[error("the MIDI file has too many parts")]
    TooManyParts,
}

/// A note of a part, in ticks from the file's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileNote {
    pub pitch: u8,
    /// 1..=127.
    pub velocity: u8,
    pub start: u64,
    /// At least 1.
    pub length: u64,
}

/// What one channel of one of the file's tracks plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// The track's name; empty when the file has none.
    pub name: String,
    /// 0..=15; [`DRUM_CHANNEL`] is drums.
    pub channel: u8,
    /// By start, then pitch.
    pub notes: Vec<FileNote>,
    /// Pitch bend and controllers, in ticks from the file's start.
    pub controls: Vec<ControlLane>,
}

impl Part {
    /// Where its last note ends.
    #[must_use]
    pub fn end(&self) -> u64 {
        self.notes
            .iter()
            .map(|note| note.start + note.length)
            .max()
            .unwrap_or(0)
    }
}

/// A MIDI file's contents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MidiFile {
    pub parts: Vec<Part>,
    /// The tempo from each tick on, in order; empty when the file says none.
    pub tempos: Vec<(u64, Tempo)>,
    /// The time signature from each tick on, in order; empty when the file says none.
    pub signatures: Vec<(u64, TimeSignature)>,
}

impl MidiFile {
    /// The file's tempo and time signatures as a song's; 120 BPM and 4/4 where it says none.
    /// A signature that starts inside a bar starts at the next bar line.
    #[must_use]
    pub fn song_time(&self) -> SongTime {
        let mut time = SongTime {
            tempo: Tempo::default(),
            time_signature: TimeSignature::default(),
            tempo_changes: Vec::new(),
            signature_changes: Vec::new(),
        };
        for &(tick, tempo) in &self.tempos {
            if tick == 0 {
                time.tempo = tempo;
            } else if time
                .tempo_changes
                .last()
                .map_or(time.tempo, |last| last.tempo)
                != tempo
            {
                time.tempo_changes.push(TempoChange { tick, tempo });
            }
        }
        // The bar and tick where the signature that holds began.
        let (mut bar, mut from, mut holds) = (0, 0, TimeSignature::default());
        for &(tick, signature) in &self.signatures {
            // Of two in one bar, the later takes the place of the first.
            let bars = tick.saturating_sub(from).div_ceil(holds.ticks_per_bar());
            let next = bar + bars;
            if next == 0 {
                time.time_signature = signature;
            } else if signature != holds {
                match time.signature_changes.last_mut() {
                    Some(last) if last.bar == next => last.signature = signature,
                    _ => time.signature_changes.push(SignatureChange {
                        bar: next,
                        signature,
                    }),
                }
            }
            from += bars * holds.ticks_per_bar();
            (bar, holds) = (next, signature);
        }
        time
    }
}

/// Reads a MIDI file. A damaged or truncated one gives an error, never part of a song.
pub fn read(bytes: &[u8]) -> Result<MidiFile, MidiFileError> {
    let mut input = Input(bytes);
    if input.take(4) != Ok(b"MThd") {
        return Err(MidiFileError::NotMidi);
    }
    let length = input.u32()? as usize;
    let mut header = Input(input.take(length)?);
    let _format = header.u16()?;
    let tracks = header.u16()?;
    let scale = TickScale::new(header.u16()?)?;

    let mut file = MidiFile::default();
    let mut read = 0;
    while read < tracks {
        let kind = input.take(4)?;
        let length = input.u32()? as usize;
        let chunk = input.take(length)?;
        // Other kinds of chunk are to be skipped, says the standard.
        if kind == b"MTrk" {
            read_track(Input(chunk), scale, &mut file)?;
            read += 1;
        }
    }
    file.tempos.sort_by_key(|(tick, _)| *tick);
    keep_last(&mut file.tempos);
    file.signatures.sort_by_key(|(tick, _)| *tick);
    keep_last(&mut file.signatures);
    Ok(file)
}

/// Of several values on one tick, keeps the last.
fn keep_last<T: Copy>(list: &mut Vec<(u64, T)>) {
    list.dedup_by(|later, kept| {
        let same = later.0 == kept.0;
        if same {
            kept.1 = later.1;
        }
        same
    });
}

/// How a file's ticks become Justice's.
#[derive(Clone, Copy)]
struct TickScale {
    per_quarter: u64,
}

impl TickScale {
    fn new(division: u16) -> Result<Self, MidiFileError> {
        let per_quarter = if division & 0x8000 == 0 {
            u64::from(division)
        } else {
            // Film time: frames a second (negated) and ticks a frame. At 120 BPM a quarter
            // note is half a second.
            let [frames, ticks] = division.to_be_bytes();
            u64::from(frames.wrapping_neg()) * u64::from(ticks) / 2
        };
        if per_quarter == 0 {
            return Err(MidiFileError::Damaged);
        }
        Ok(Self { per_quarter })
    }

    fn ticks(self, file_ticks: u64) -> Result<u64, MidiFileError> {
        let ticks = (u128::from(file_ticks) * u128::from(TICKS_PER_QUARTER)
            + u128::from(self.per_quarter / 2))
            / u128::from(self.per_quarter);
        u64::try_from(ticks)
            .ok()
            .filter(|ticks| *ticks <= LAST_TICK)
            .ok_or(MidiFileError::Damaged)
    }
}

/// The bytes still to read.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], MidiFileError> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(MidiFileError::Truncated)?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, MidiFileError> {
        Ok(self.take(1)?[0])
    }

    /// A byte of an event's data, whose top bit is never set.
    fn data(&mut self) -> Result<u8, MidiFileError> {
        let byte = self.byte()?;
        if byte < 0x80 {
            Ok(byte)
        } else {
            Err(MidiFileError::Damaged)
        }
    }

    fn u16(&mut self) -> Result<u16, MidiFileError> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, MidiFileError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// A number of one to four bytes, seven bits in each.
    fn variable(&mut self) -> Result<u32, MidiFileError> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = self.byte()?;
            value = value << 7 | u32::from(byte & 0x7F);
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(MidiFileError::Damaged)
    }
}

/// The notes sounding, by channel and pitch: where each began and how hard.
type Sounding = HashMap<(u8, u8), VecDeque<(u64, u8)>>;

/// Ends the first note of `key` still sounding, if there is one.
fn end_note(channels: &mut [Vec<FileNote>; 16], sounding: &mut Sounding, key: (u8, u8), at: u64) {
    if let Some((start, velocity)) = sounding.get_mut(&key).and_then(VecDeque::pop_front) {
        channels[usize::from(key.0)].push(FileNote {
            pitch: key.1,
            velocity,
            start,
            length: (at - start).max(1),
        });
    }
}

/// Whether a controller's moves are kept: not the bank and the parameter numbers, which choose
/// sounds and settings.
fn is_kept(number: u8) -> bool {
    !matches!(number, 0 | 6 | 32 | 38 | 96..)
}

/// Moves one of a part's controls to `value` at `at`.
fn move_control(lanes: &mut BTreeMap<Control, ControlLane>, control: Control, at: u64, value: f32) {
    let lane = lanes
        .entry(control)
        .or_insert_with(|| ControlLane::new(control));
    let last = lane.points.last().copied();
    // Before its first move a control rests.
    let (since, was) = last.map_or((0, control.rest()), |last| (last.tick, last.value));
    if at > 0 && last.is_none() {
        lane.put(0, was);
    }
    // A pedal is down or up, never on its way.
    if at > since + 1 && (at - since > STILL || control == Control::SUSTAIN) {
        lane.put(at - 1, was);
    }
    lane.put(at, value);
}

/// Reads one of the file's tracks: its tempos and signatures join the file's, and each channel
/// with notes becomes a part.
fn read_track(
    mut input: Input<'_>,
    scale: TickScale,
    file: &mut MidiFile,
) -> Result<(), MidiFileError> {
    let mut name = String::new();
    let mut channels: [Vec<FileNote>; 16] = Default::default();
    let mut controls: [BTreeMap<Control, ControlLane>; 16] = Default::default();
    // Of two notes on one pitch, the first to begin is the first to end.
    let mut sounding = Sounding::new();
    let mut file_tick = 0_u64;
    let mut now = 0;
    // The last channel event's first byte, which the next may leave out.
    let mut running = None;
    while !input.0.is_empty() {
        file_tick += u64::from(input.variable()?);
        now = scale.ticks(file_tick)?;
        let first = input.0.first().copied().ok_or(MidiFileError::Truncated)?;
        let status = if first < 0x80 {
            running.ok_or(MidiFileError::Damaged)?
        } else {
            input.byte()?
        };
        let channel = status & 0x0F;
        match status {
            0x80..=0x8F => {
                let (pitch, _) = (input.data()?, input.data()?);
                end_note(&mut channels, &mut sounding, (channel, pitch), now);
            }
            0x90..=0x9F => {
                let (pitch, velocity) = (input.data()?, input.data()?);
                if velocity == 0 {
                    end_note(&mut channels, &mut sounding, (channel, pitch), now);
                } else {
                    sounding
                        .entry((channel, pitch))
                        .or_default()
                        .push_back((now, velocity));
                }
            }
            0xB0..=0xBF => {
                let (number, value) = (input.data()?, input.data()?);
                if is_kept(number) {
                    let lanes = &mut controls[usize::from(channel)];
                    let value = f32::from(value) / 127.0;
                    move_control(lanes, Control::Cc(number), now, value);
                }
            }
            0xE0..=0xEF => {
                let (low, high) = (input.data()?, input.data()?);
                let wheel = (u16::from(high) << 7 | u16::from(low)) as f32 - 8192.0;
                let value = wheel / if wheel > 0.0 { 8191.0 } else { 8192.0 };
                let lanes = &mut controls[usize::from(channel)];
                move_control(lanes, Control::PitchBend, now, value);
            }
            // Not kept: a key's pressure, a program, a channel's pressure.
            0xA0..=0xAF => {
                input.data()?;
                input.data()?;
            }
            0xC0..=0xDF => {
                input.data()?;
            }
            // A device's own message.
            0xF0 | 0xF7 => {
                let length = input.variable()?;
                input.take(length as usize)?;
            }
            0xFF => {
                let kind = input.byte()?;
                let length = input.variable()?;
                let data = input.take(length as usize)?;
                match (kind, data) {
                    (0x03, text) if name.is_empty() => name = read_name(text),
                    (0x2F, _) => break,
                    (0x51, &[a, b, c]) => {
                        let micros = u32::from_be_bytes([0, a, b, c]);
                        // One out of Justice's range is brought to its nearest end.
                        let bpm = 60_000_000.0 / f64::from(micros.max(1));
                        // A tempo's whole microseconds make 128 BPM 128.0002.
                        let bpm = (bpm * 100.0).round() / 100.0;
                        if let Ok(tempo) = Tempo::new(bpm.clamp(Tempo::MIN, Tempo::MAX)) {
                            file.tempos.push((now, tempo));
                        }
                    }
                    (0x58, &[numerator, power, ..]) => {
                        let denominator = 1_u8.checked_shl(u32::from(power)).unwrap_or(0);
                        if let Ok(signature) = TimeSignature::new(numerator, denominator) {
                            file.signatures.push((now, signature));
                        }
                    }
                    _ => {}
                }
            }
            _ => return Err(MidiFileError::Damaged),
        }
        if status < 0xF0 {
            running = Some(status);
        }
    }
    // A note that never ends, ends with the track.
    let open: Vec<((u8, u8), usize)> = sounding
        .iter()
        .map(|(key, notes)| (*key, notes.len()))
        .collect();
    for (key, count) in open {
        for _ in 0..count {
            end_note(&mut channels, &mut sounding, key, now);
        }
    }
    for (channel, (mut notes, lanes)) in channels.into_iter().zip(controls).enumerate() {
        if notes.is_empty() {
            continue;
        }
        if file.parts.len() == MAX_PARTS {
            return Err(MidiFileError::TooManyParts);
        }
        notes.sort_by_key(|note| (note.start, note.pitch, note.length));
        file.parts.push(Part {
            name: name.clone(),
            channel: channel as u8,
            notes,
            controls: lanes
                .into_values()
                .filter(|lane| {
                    let rest = lane.control.rest();
                    lane.points.iter().any(|point| point.value != rest)
                })
                .map(|mut lane| {
                    lane.thin(CLOSE);
                    lane
                })
                .collect(),
        });
    }
    Ok(())
}

/// A name as files write them: UTF-8, or else the Latin alphabet of older programs.
fn read_name(bytes: &[u8]) -> String {
    let text = std::str::from_utf8(bytes).map_or_else(
        |_| bytes.iter().map(|byte| char::from(*byte)).collect(),
        str::to_owned,
    );
    let shown: String = text
        .chars()
        .filter(|letter| !letter.is_control())
        .take(LONGEST_NAME)
        .collect();
    shown.trim().to_owned()
}

/// Writes a format 1 file in Justice's own ticks.
#[must_use]
pub fn write(file: &MidiFile) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(b"MThd");
    out.extend(6_u32.to_be_bytes());
    out.extend(1_u16.to_be_bytes());
    let parts = &file.parts[..file.parts.len().min(MAX_PARTS)];
    out.extend((parts.len() as u16 + 1).to_be_bytes());
    out.extend((TICKS_PER_QUARTER as u16).to_be_bytes());

    let mut time: Vec<(u64, Vec<u8>)> = Vec::new();
    for (tick, tempo) in &file.tempos {
        let micros = (60_000_000.0 / tempo.bpm()).round() as u32;
        let [_, a, b, c] = micros.to_be_bytes();
        time.push((*tick, vec![0xFF, 0x51, 3, a, b, c]));
    }
    for (tick, signature) in &file.signatures {
        let power = signature.denominator().trailing_zeros() as u8;
        // 24 MIDI clocks a quarter note: the metronome clicks once a beat.
        let clocks = (96 / signature.denominator()).max(1);
        time.push((
            *tick,
            vec![0xFF, 0x58, 4, signature.numerator(), power, clocks, 8],
        ));
    }
    time.sort_by_key(|(tick, _)| *tick);
    write_track(&mut out, "", time);
    for part in parts {
        write_track(&mut out, &part.name, part_events(part));
    }
    out
}

/// A part's events, in order.
fn part_events(part: &Part) -> Vec<(u64, Vec<u8>)> {
    let channel = part.channel & 0x0F;
    let mut events = Vec::with_capacity(part.notes.len() * 2);
    for note in &part.notes {
        let pitch = note.pitch.min(127);
        events.push((
            note.start,
            vec![0x90 | channel, pitch, note.velocity.clamp(1, 127)],
        ));
        events.push((
            note.start + note.length.max(1),
            vec![0x80 | channel, pitch, 0x40],
        ));
    }
    for lane in &part.controls {
        events.extend(control_events(lane, channel));
    }
    // On one tick, notes end before others begin: a repeated note is struck again, with the
    // controls already where they belong.
    events.sort_by_key(|(tick, event)| {
        let order = match event[0] & 0xF0 {
            0x80 => 0,
            0x90 => 2,
            _ => 1,
        };
        (*tick, order)
    });
    events
}

/// A lane as the values a file holds, a line in steps.
fn control_events(lane: &ControlLane, channel: u8) -> Vec<(u64, Vec<u8>)> {
    let event = |value: f32| match lane.control {
        Control::PitchBend => {
            let wheel = value * if value > 0.0 { 8191.0 } else { 8192.0 };
            let wheel = (wheel.round() + 8192.0).clamp(0.0, 16_383.0) as u16;
            vec![0xE0 | channel, (wheel & 0x7F) as u8, (wheel >> 7) as u8]
        }
        Control::Cc(number) => {
            let value = (value * 127.0).round().clamp(0.0, 127.0) as u8;
            vec![0xB0 | channel, number.min(127), value]
        }
    };
    // As fine as it is heard: a controller's own steps, and 256 to each side of the wheel.
    let fine = match lane.control {
        Control::PitchBend => 256.0,
        Control::Cc(_) => 127.0,
    };
    let mut events: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut add = |tick: u64, value: f32| {
        let event = event(value);
        if events.last().is_none_or(|(_, last)| *last != event) {
            events.push((tick, event));
        }
    };
    if let Some(first) = lane.points.first() {
        add(first.tick, first.value);
    }
    for pair in lane.points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let apart = to.tick - from.tick;
        let steps = ((to.value - from.value).abs() * fine).ceil() as u64;
        let steps = steps.clamp(1, (apart / STEP).max(1));
        for step in 1..=steps {
            let along = step as f32 / steps as f32;
            add(
                from.tick + apart * step / steps,
                from.value + (to.value - from.value) * along,
            );
        }
    }
    events
}

fn write_track(out: &mut Vec<u8>, name: &str, events: Vec<(u64, Vec<u8>)>) {
    let mut track = Vec::new();
    if !name.is_empty() {
        track.extend([0, 0xFF, 0x03]);
        write_variable(&mut track, name.len() as u64);
        track.extend(name.as_bytes());
    }
    let mut at = 0;
    for (tick, event) in events {
        let mut wait = tick - at;
        // Longer than a file can wait at once: an empty text in between.
        while wait > LARGEST_DELTA {
            write_variable(&mut track, LARGEST_DELTA);
            track.extend([0xFF, 0x01, 0]);
            wait -= LARGEST_DELTA;
        }
        write_variable(&mut track, wait);
        track.extend(event);
        at = tick;
    }
    track.extend([0, 0xFF, 0x2F, 0]);
    out.extend(b"MTrk");
    out.extend((track.len() as u32).to_be_bytes());
    out.extend(track);
}

fn write_variable(out: &mut Vec<u8>, value: u64) {
    let value = value.min(LARGEST_DELTA);
    for shift in [21, 14, 7] {
        if value >> shift != 0 {
            out.push((value >> shift) as u8 & 0x7F | 0x80);
        }
    }
    out.push(value as u8 & 0x7F);
}

/// The song as a MIDI file: a part for each track with notes, in the tracks' order, and the
/// tempo and signatures all along.
#[must_use]
pub fn of_song(project: &Project) -> MidiFile {
    let map = TempoMap::of(project);
    let mut file = MidiFile {
        tempos: std::iter::once(0)
            .chain(map.tempo_change_ticks())
            .map(|tick| (tick, map.tempo_at(tick as f64)))
            .collect(),
        signatures: map
            .meter_spans(0, u64::MAX)
            .into_iter()
            .map(|(tick, _, signature)| (tick, signature))
            .collect(),
        parts: Vec::new(),
    };
    for track in &project.tracks {
        if track.kind != TrackKind::Instrument {
            continue;
        }
        let notes = track
            .clips
            .iter()
            .filter_map(|clip| match clip {
                Clip::Midi(clip) if !clip.muted => Some(heard(clip, clip.start_tick)),
                _ => None,
            })
            .flatten()
            .collect();
        add_part(&mut file, track, notes, song_controls(track));
    }
    file
}

/// One clip of `track` as a MIDI file, from its own start, with the tempo and signature there.
#[must_use]
pub fn of_clip(project: &Project, track: &Track, clip: &MidiClip) -> MidiFile {
    let map = TempoMap::of(project);
    let mut file = MidiFile {
        tempos: vec![(0, map.tempo_at(clip.start_tick as f64))],
        signatures: vec![(0, map.signature_at(clip.start_tick))],
        parts: Vec::new(),
    };
    let controls = clip
        .controls
        .iter()
        .map(|lane| lane.between(0, clip.length_ticks))
        .collect();
    add_part(&mut file, track, heard(clip, 0), controls);
    file
}

/// What the clips of `track` do to its controls, along the song: each rests where no clip moves
/// it.
fn song_controls(track: &Track) -> Vec<ControlLane> {
    let mut clips: Vec<&MidiClip> = track
        .clips
        .iter()
        .filter_map(|clip| match clip {
            Clip::Midi(clip) if !clip.muted => Some(clip),
            _ => None,
        })
        .collect();
    clips.sort_by_key(|clip| clip.start_tick);
    // Each control's lane, and where the last clip that moves it ends.
    let mut lanes: BTreeMap<Control, (ControlLane, u64)> = BTreeMap::new();
    for clip in clips {
        for moves in clip.controls.iter().filter(|lane| !lane.points.is_empty()) {
            let control = moves.control;
            let (lane, end) = lanes
                .entry(control)
                .or_insert_with(|| (ControlLane::new(control), 0));
            let start = clip.start_tick;
            if start > *end {
                if *end == 0 {
                    lane.put(0, control.rest());
                }
                lane.put(start - 1, control.rest());
            }
            let moves = moves.between(0, clip.length_ticks);
            for point in &moves.points {
                lane.put(start + point.tick, point.value);
            }
            *end = start + clip.length_ticks;
            // It holds to the clip's end, and rests at once after it.
            if let (Some(last), Some(tick)) = (moves.points.last(), end.checked_sub(1)) {
                lane.put(tick, last.value);
            }
            lane.put(*end, control.rest());
        }
    }
    lanes.into_values().map(|(lane, _)| lane).collect()
}

/// Adds `track`'s notes: drums on their own channel, each other part on the next one.
fn add_part(
    file: &mut MidiFile,
    track: &Track,
    mut notes: Vec<FileNote>,
    controls: Vec<ControlLane>,
) {
    if notes.is_empty() {
        return;
    }
    notes.sort_by_key(|note| (note.start, note.pitch, note.length));
    let channel = if matches!(track.instrument, Some(crate::Instrument::Drums(_))) {
        DRUM_CHANNEL
    } else {
        let others = file
            .parts
            .iter()
            .filter(|part| part.channel != DRUM_CHANNEL)
            .count();
        let channel = (others % 15) as u8;
        channel + u8::from(channel >= DRUM_CHANNEL)
    };
    file.parts.push(Part {
        name: track.name.clone(),
        channel,
        notes,
        controls,
    });
}

/// The notes of `clip` as they sound, the clip starting at `from`: inside its length, with its
/// swing, and each note's repeats and offset. Muted notes are left out; a note with a chance is
/// written, as if it played.
fn heard(clip: &MidiClip, from: u64) -> Vec<FileNote> {
    let length = clip.length_ticks;
    let mut notes = Vec::new();
    for note in clip.notes.iter().filter(|note| note.start_tick < length) {
        let mut first = true;
        for hit in crate::notes::steps::hits_of(note) {
            // As playback does: nudged past the clip's end a note still plays, its repeats
            // do not.
            let at = if std::mem::take(&mut first) {
                hit.start_tick.min(length - 1)
            } else {
                hit.start_tick
            };
            if at >= length {
                break;
            }
            let end = at + hit.duration_ticks.min(length - at);
            let (start, end) = if clip.swing.is_straight() {
                (at, end)
            } else {
                let start = clip.swing.at(at).min(length - 1);
                (start, clip.swing.at(end).min(length).max(start + 1))
            };
            notes.push(FileNote {
                pitch: note.pitch,
                velocity: hit.velocity,
                start: from + start,
                length: end - start,
            });
        }
    }
    notes
}

/// `part`'s notes in `from..`, as a clip's notes from there, with identifiers from `next_id`.
#[must_use]
pub fn clip_notes(part: &Part, from: u64, next_id: &mut u64) -> Vec<crate::Note> {
    part.notes
        .iter()
        .filter(|note| note.start >= from)
        .map(|note| {
            let id = NoteId::new(*next_id);
            *next_id += 1;
            crate::Note::new(
                id,
                note.pitch,
                note.velocity,
                note.start - from,
                note.length,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClipId, Note, SampleRate, Swing, SwingStep};
    use std::sync::Arc;

    /// A file of `tracks`, each the bytes of its events, at 480 ticks a quarter note.
    fn file(format: u8, tracks: &[&[u8]]) -> Vec<u8> {
        let mut out = b"MThd\0\0\0\x06\0".to_vec();
        out.extend([format, 0, tracks.len() as u8, 0x01, 0xE0]);
        for track in tracks {
            out.extend(b"MTrk");
            out.extend((track.len() as u32).to_be_bytes());
            out.extend(*track);
        }
        out
    }

    fn note(pitch: u8, velocity: u8, start: u64, length: u64) -> FileNote {
        FileNote {
            pitch,
            velocity,
            start,
            length,
        }
    }

    fn song() -> Project {
        crate::demo_project(
            "Song",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(128.0).expect("tempo"),
        )
    }

    #[test]
    fn what_is_written_is_read_back() {
        let signature = |a, b| TimeSignature::new(a, b).expect("signature");
        let whole = MidiFile {
            parts: vec![
                Part {
                    name: "Mélodie ♪".to_owned(),
                    channel: 0,
                    // Repeated at once, a chord, one 300 days into the song's far end.
                    notes: vec![
                        note(60, 1, 0, 240),
                        note(60, 127, 240, 1),
                        note(64, 90, 240, 960),
                        note(127, 64, 1_000_000_000, 77),
                    ],
                    controls: Vec::new(),
                },
                Part {
                    name: String::new(),
                    channel: DRUM_CHANNEL,
                    notes: vec![note(36, 100, 7, 3)],
                    controls: Vec::new(),
                },
            ],
            tempos: vec![
                (0, Tempo::new(128.0).expect("tempo")),
                (3_840, Tempo::new(97.35).expect("tempo")),
            ],
            signatures: vec![(0, signature(4, 4)), (7_680, signature(7, 8))],
        };
        assert_eq!(read(&write(&whole)), Ok(whole));
    }

    #[test]
    fn the_demo_song_keeps_its_notes_names_tempo_and_signature() {
        let project = song();
        let back = read(&write(&of_song(&project))).expect("readable");
        let time = back.song_time();
        assert_eq!(time, SongTime::of(&project));
        let playing: Vec<&Arc<Track>> = project
            .tracks
            .iter()
            .filter(|track| track.clips.iter().any(|clip| matches!(clip, Clip::Midi(_))))
            .collect();
        assert_eq!(back.parts.len(), playing.len());
        for (part, track) in back.parts.iter().zip(playing) {
            assert_eq!(part.name, track.name);
            let notes: usize = track
                .clips
                .iter()
                .map(|clip| match clip {
                    Clip::Midi(clip) => clip.notes.len(),
                    Clip::Audio(_) => 0,
                })
                .sum();
            assert_eq!(part.notes.len(), notes);
        }
    }

    #[test]
    fn running_status_and_a_note_on_without_velocity() {
        // On 60, on 64 (status left out), a name in between, both ended by velocity 0.
        let bytes = file(
            1,
            &[&[
                0, 0x90, 60, 100, 0, 64, 90, 0, 0xFF, 3, 2, b'H', b'i', 0x83, 0x60, 60, 0, 0, 64,
                0, 0, 0xFF, 0x2F, 0,
            ]],
        );
        let read = read(&bytes).expect("readable");
        assert_eq!(
            read.parts,
            vec![Part {
                name: "Hi".to_owned(),
                channel: 0,
                notes: vec![note(60, 100, 0, 960), note(64, 90, 0, 960)],
                controls: Vec::new(),
            }]
        );
        assert_eq!(read.song_time().tempo, Tempo::default());
    }

    #[test]
    fn format_0_is_split_by_channel() {
        let bytes = file(
            0,
            &[&[
                0, 0x90, 60, 100, 0, 0x99, 36, 110, 0, 0xB0, 7, 100, 0, 0xC0, 5, 0, 0xE0, 0, 64,
                0x83, 0x60, 0x80, 60, 0, 0, 0x89, 36, 0, 0, 0xFF, 0x2F, 0,
            ]],
        );
        let parts = read(&bytes).expect("readable").parts;
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].channel, parts[0].notes[0].pitch), (0, 60));
        assert_eq!((parts[1].channel, parts[1].notes[0].pitch), (9, 36));
    }

    /// A lane and its copy from a file agree all along, to a controller's step.
    fn assert_same(was: &ControlLane, is: &ControlLane, to: u64) {
        assert_eq!(was.control, is.control);
        for tick in (0..to).step_by(7) {
            let (a, b) = (was.value_at(tick as f64), is.value_at(tick as f64));
            let (a, b) = (a.expect("a value"), b.expect("a value"));
            assert!(
                (a - b).abs() < 0.02,
                "{:?} at {tick}: {a}, {b}",
                was.control
            );
        }
    }

    #[test]
    fn pitch_bend_and_controllers_are_read_back() {
        let lane = |control, points: &[(u64, f32)]| {
            let mut lane = ControlLane::new(control);
            for &(tick, value) in points {
                lane.put(tick, value);
            }
            lane
        };
        // A bend up and back, long still and then at once down; a swell; a pedal.
        let controls = vec![
            lane(
                Control::PitchBend,
                &[
                    (0, 0.0),
                    (480, 1.0),
                    (960, 0.0),
                    (5_999, 0.0),
                    (6_000, -1.0),
                ],
            ),
            lane(Control::EXPRESSION, &[(0, 0.1), (3_840, 0.9)]),
            lane(
                Control::SUSTAIN,
                &[(0, 0.0), (99, 0.0), (100, 1.0), (199, 1.0), (200, 0.0)],
            ),
        ];
        let file = MidiFile {
            parts: vec![Part {
                name: "Lead".to_owned(),
                channel: 0,
                notes: vec![note(60, 100, 0, 7_000)],
                controls: controls.clone(),
            }],
            ..MidiFile::default()
        };
        let back = read(&write(&file))
            .expect("readable")
            .parts
            .remove(0)
            .controls;
        assert_eq!(back.len(), 3);
        for (was, is) in controls.iter().zip(&back) {
            assert_same(was, is, 7_000);
            assert!(is.points.len() < 20, "{} points", is.points.len());
        }
    }

    #[test]
    fn a_control_that_never_leaves_its_rest_is_left_out() {
        let bytes = file(
            1,
            &[&[
                0, 0xE0, 0, 64, 0, 0xB0, 1, 0, 0, 0xB0, 0, 5, 0, 0x90, 60, 100, 0x83, 0x60, 60, 0,
                0, 0xFF, 0x2F, 0,
            ]],
        );
        assert!(read(&bytes).expect("readable").parts[0].controls.is_empty());
    }

    #[test]
    fn between_clips_a_control_rests_in_the_file() {
        let mut project = song();
        let track = Arc::make_mut(&mut project.tracks[0]);
        track.clips.clear();
        for (id, start) in [(900, 3_840), (901, 11_520)] {
            let mut clip = MidiClip::new(ClipId::new(id), "Clip", start, 3_840);
            clip.notes = Arc::new(vec![Note::new(NoteId::new(id + 10), 60, 100, 0, 960)]);
            let mut lane = ControlLane::new(Control::PitchBend);
            lane.put(0, 0.5);
            clip.controls = vec![lane];
            track.clips.push(Clip::Midi(clip));
        }
        let back = read(&write(&of_song(&project))).expect("readable");
        let lane = &back.parts[0].controls[0];
        let at = |tick: u64| lane.value_at(tick as f64).expect("a value");
        for (tick, value) in [
            (0, 0.0),
            (3_838, 0.0),
            (3_840, 0.5),
            (7_679, 0.5),
            (7_680, 0.0),
            (11_518, 0.0),
            (15_359, 0.5),
            (15_360, 0.0),
        ] {
            assert!((at(tick) - value).abs() < 0.01, "{tick}: {}", at(tick));
        }
    }

    #[test]
    fn a_note_left_sounding_ends_with_its_track() {
        let bytes = file(1, &[&[0, 0x90, 60, 100, 0x83, 0x60, 0xFF, 0x2F, 0]]);
        let parts = read(&bytes).expect("readable").parts;
        assert_eq!(parts[0].notes, vec![note(60, 100, 0, 960)]);
    }

    #[test]
    fn a_signature_inside_a_bar_waits_for_the_next() {
        let signature = |a, b| TimeSignature::new(a, b).expect("signature");
        let time = MidiFile {
            signatures: vec![
                (0, signature(4, 4)),
                (4_000, signature(3, 4)),
                (4_100, signature(5, 4)),
                // Bar 2 starts at 7680, in 5/4 (4800 ticks).
                (12_480, signature(4, 4)),
            ],
            ..MidiFile::default()
        }
        .song_time();
        let changes: Vec<(u64, TimeSignature)> = time
            .signature_changes
            .iter()
            .map(|change| (change.bar, change.signature))
            .collect();
        assert_eq!(changes, [(2, signature(5, 4)), (3, signature(4, 4))]);
    }

    #[test]
    fn a_clip_is_written_as_it_sounds_from_its_own_start() {
        let project = song();
        let mut clip = MidiClip::new(ClipId::new(900), "Clip", 7_680, 1_920);
        let plain =
            |id, pitch, start, length| Note::new(crate::NoteId::new(id), pitch, 100, start, length);
        let mut rolled = plain(1, 38, 480, 240);
        rolled.ratchet = 2;
        let mut nudged = plain(2, 40, 960, 240);
        nudged.offset = -20;
        let mut silent = plain(3, 41, 0, 240);
        silent.muted = true;
        // Crosses the clip's end; and one past it.
        let long = plain(4, 43, 1_800, 960);
        let hidden = plain(5, 45, 1_920, 240);
        clip.notes = Arc::new(vec![rolled, nudged, silent, long, hidden]);
        let file = of_clip(&project, &project.tracks[0], &clip);
        assert_eq!(
            file.parts[0].notes,
            vec![
                note(38, 100, 480, 120),
                note(38, 100, 600, 120),
                note(40, 100, 940, 240),
                note(43, 100, 1_800, 120),
            ]
        );
        clip.swing = Swing {
            amount: 0.5,
            step: SwingStep::Sixteenth,
        };
        clip.notes = Arc::new(vec![plain(1, 38, 240, 240)]);
        let swung = of_clip(&project, &project.tracks[0], &clip).parts[0].notes[0];
        assert_eq!(swung.start, clip.swing.at(240));
        assert!(swung.start > 240);
    }

    #[test]
    fn other_files_and_damaged_ones_are_refused() {
        assert_eq!(read(b""), Err(MidiFileError::NotMidi));
        assert_eq!(read(b"RIFF1234WAVE"), Err(MidiFileError::NotMidi));
        // Data where a status belongs, and a data byte with its top bit set.
        let damaged = Err(MidiFileError::Damaged);
        assert_eq!(read(&file(1, &[&[0, 60, 100]])), damaged);
        assert_eq!(read(&file(1, &[&[0, 0x90, 60, 200]])), damaged);
        // No ticks a quarter note.
        let mut still = file(1, &[]);
        (still[12], still[13]) = (0, 0);
        assert_eq!(read(&still), damaged);
    }

    /// Cut anywhere, a file is an error; changed anywhere, it is read or refused. Never a panic.
    #[test]
    fn no_file_makes_it_panic() {
        let good = write(&of_song(&song()));
        for end in 0..good.len() {
            assert!(read(&good[..end]).is_err(), "cut at {end}");
        }
        let mut random = 0x2545_F491_4F6C_DD1D_u64;
        for _ in 0..20_000 {
            let mut bytes = good.clone();
            for _ in 0..3 {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                let place = (random >> 8) as usize % bytes.len().min(400);
                bytes[place] = random as u8;
            }
            if let Ok(file) = read(&bytes) {
                let _ = file.song_time();
                let _ = write(&file);
            }
        }
    }
}
