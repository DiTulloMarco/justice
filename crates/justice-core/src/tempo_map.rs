//! The song's time: where each tick falls in seconds and frames, its tempo, and its bars.
//!
//! A [`TempoMap`] is built once (it may allocate) and then only read: its look-ups are binary
//! searches over sorted segments, with no allocation and no lock, so the audio thread can use
//! them. Today a project has one tempo and one signature, so its map has one segment of
//! each; with one tempo segment the conversions give exactly what [`crate::ticks_to_frames`]
//! and [`crate::frames_to_ticks`] give.

use crate::{Project, SampleRate, TICKS_PER_QUARTER, Tempo, TimeSignature};

/// A tempo change along the song, saved with the project.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TempoChange {
    /// Where the new tempo starts, after 0.
    pub tick: u64,
    pub tempo: Tempo,
}

/// A time-signature change, on a bar line, saved with the project.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureChange {
    /// The bar it starts at, counted from 0 and after 0.
    pub bar: u64,
    pub signature: TimeSignature,
}

/// Everything that sets the song's time, as one value an edit swaps: the first tempo and
/// signature and the changes after them.
#[derive(Clone, Debug, PartialEq)]
pub struct SongTime {
    pub tempo: Tempo,
    pub time_signature: TimeSignature,
    pub tempo_changes: Vec<TempoChange>,
    pub signature_changes: Vec<SignatureChange>,
}

impl SongTime {
    /// A project's.
    #[must_use]
    pub fn of(project: &Project) -> Self {
        Self {
            tempo: project.tempo,
            time_signature: project.time_signature,
            tempo_changes: project.tempo_changes.clone(),
            signature_changes: project.signature_changes.clone(),
        }
    }

    /// Puts it in a project.
    pub fn put(&self, project: &mut Project) {
        project.tempo = self.tempo;
        project.time_signature = self.time_signature;
        project.tempo_changes.clone_from(&self.tempo_changes);
        project
            .signature_changes
            .clone_from(&self.signature_changes);
    }

    /// Its map.
    #[must_use]
    pub fn map(&self) -> TempoMap {
        let tempos: Vec<(u64, Tempo)> = std::iter::once((0, self.tempo))
            .chain(
                self.tempo_changes
                    .iter()
                    .map(|change| (change.tick, change.tempo)),
            )
            .collect();
        let meters: Vec<(u64, TimeSignature)> = std::iter::once((0, self.time_signature))
            .chain(
                self.signature_changes
                    .iter()
                    .map(|change| (change.bar, change.signature)),
            )
            .collect();
        TempoMap::from_changes(&tempos, &meters)
    }

    /// The changes in order, each after the one before and after the start, the later of
    /// two on one place kept: what repair keeps of a damaged list.
    pub fn tidy(&mut self) {
        self.tempo_changes.sort_by_key(|change| change.tick);
        self.tempo_changes.reverse();
        self.tempo_changes.dedup_by_key(|change| change.tick);
        self.tempo_changes.reverse();
        self.tempo_changes.retain(|change| change.tick > 0);
        self.signature_changes.sort_by_key(|change| change.bar);
        self.signature_changes.reverse();
        self.signature_changes.dedup_by_key(|change| change.bar);
        self.signature_changes.reverse();
        self.signature_changes.retain(|change| change.bar > 0);
    }

    /// Whether the changes are in order, each after the one before and after the start.
    #[must_use]
    pub fn is_tidy(&self) -> bool {
        let mut tidy = self.clone();
        tidy.tidy();
        tidy == *self
    }
}

/// Edits of one change at a time, as the tempo lane and the top bar make them. A segment is
/// `None` for the song's first (its `tempo` or `time_signature`), `Some(i)` for change `i`.
impl SongTime {
    /// The tempo segment `tick` is in.
    #[must_use]
    pub fn tempo_segment_at(&self, tick: u64) -> Option<usize> {
        self.tempo_changes
            .partition_point(|change| change.tick <= tick)
            .checked_sub(1)
    }

    /// A tempo segment's tempo.
    #[must_use]
    pub fn tempo_of(&self, segment: Option<usize>) -> Tempo {
        segment
            .and_then(|index| self.tempo_changes.get(index))
            .map_or(self.tempo, |change| change.tempo)
    }

    /// With a tempo segment set to `tempo`.
    #[must_use]
    pub fn with_tempo(&self, segment: Option<usize>, tempo: Tempo) -> Self {
        let mut after = self.clone();
        match segment.and_then(|index| after.tempo_changes.get_mut(index)) {
            Some(change) => change.tempo = tempo,
            None => after.tempo = tempo,
        }
        after
    }

    /// With a tempo change added at `tick`, keeping the tempo in force there, and its index;
    /// `None` at the start or where a change is already.
    #[must_use]
    pub fn with_tempo_added(&self, tick: u64) -> Option<(Self, usize)> {
        if tick == 0 || self.tempo_changes.iter().any(|change| change.tick == tick) {
            return None;
        }
        let tempo = self.tempo_of(self.tempo_segment_at(tick));
        let mut after = self.clone();
        let index = after
            .tempo_changes
            .partition_point(|change| change.tick < tick);
        after
            .tempo_changes
            .insert(index, TempoChange { tick, tempo });
        Some((after, index))
    }

    /// With tempo change `index` moved to `to`, kept `gap` ticks from its neighbours and
    /// from the start: it never passes or replaces another.
    #[must_use]
    pub fn with_tempo_moved(&self, index: usize, to: u64, gap: u64) -> Self {
        let gap = gap.max(1);
        let mut after = self.clone();
        let low = index
            .checked_sub(1)
            .map_or(0, |before| self.tempo_changes[before].tick)
            + gap;
        let high = self
            .tempo_changes
            .get(index + 1)
            .map_or(u64::MAX, |next| next.tick.saturating_sub(gap));
        if let Some(change) = after.tempo_changes.get_mut(index)
            && low <= high
        {
            change.tick = to.clamp(low, high);
        }
        after
    }

    /// Without tempo change `index`.
    #[must_use]
    pub fn without_tempo(&self, index: usize) -> Self {
        let mut after = self.clone();
        if index < after.tempo_changes.len() {
            after.tempo_changes.remove(index);
        }
        after
    }

    /// The signature segment bar `bar` is in.
    #[must_use]
    pub fn signature_segment_at(&self, bar: u64) -> Option<usize> {
        self.signature_changes
            .partition_point(|change| change.bar <= bar)
            .checked_sub(1)
    }

    /// A signature segment's signature.
    #[must_use]
    pub fn signature_of(&self, segment: Option<usize>) -> TimeSignature {
        segment
            .and_then(|index| self.signature_changes.get(index))
            .map_or(self.time_signature, |change| change.signature)
    }

    /// With a signature segment set to `signature`. Later changes keep their bar numbers,
    /// so they stay on bar lines.
    #[must_use]
    pub fn with_signature(&self, segment: Option<usize>, signature: TimeSignature) -> Self {
        let mut after = self.clone();
        match segment.and_then(|index| after.signature_changes.get_mut(index)) {
            Some(change) => change.signature = signature,
            None => after.time_signature = signature,
        }
        after
    }

    /// With a signature change added at bar `bar`, keeping the signature in force there,
    /// and its index; `None` at bar 0 or where a change is already.
    #[must_use]
    pub fn with_signature_added(&self, bar: u64) -> Option<(Self, usize)> {
        if bar == 0
            || self
                .signature_changes
                .iter()
                .any(|change| change.bar == bar)
        {
            return None;
        }
        let signature = self.signature_of(self.signature_segment_at(bar));
        let mut after = self.clone();
        let index = after
            .signature_changes
            .partition_point(|change| change.bar < bar);
        after
            .signature_changes
            .insert(index, SignatureChange { bar, signature });
        Some((after, index))
    }

    /// With signature change `index` moved to bar `to`, a bar from its neighbours and the
    /// start at least. Later changes keep their bar numbers.
    #[must_use]
    pub fn with_signature_moved(&self, index: usize, to: u64) -> Self {
        let mut after = self.clone();
        let low = index
            .checked_sub(1)
            .map_or(0, |before| self.signature_changes[before].bar)
            + 1;
        let high = self
            .signature_changes
            .get(index + 1)
            .map_or(u64::MAX, |next| next.bar.saturating_sub(1));
        if let Some(change) = after.signature_changes.get_mut(index)
            && low <= high
        {
            change.bar = to.clamp(low, high);
        }
        after
    }

    /// Without signature change `index`.
    #[must_use]
    pub fn without_signature(&self, index: usize) -> Self {
        let mut after = self.clone();
        if index < after.signature_changes.len() {
            after.signature_changes.remove(index);
        }
        after
    }
}

/// What a section edit does to a list of (tick, value) changes, the start's included.
#[derive(Clone, Copy, Debug)]
enum Section {
    Insert { at: u64, length: u64 },
    Delete { from: u64, to: u64 },
    Duplicate { from: u64, to: u64 },
}

impl Section {
    fn apply<V: Copy + PartialEq>(self, list: &[(u64, V)]) -> Vec<(u64, V)> {
        let value_at = |tick: u64| {
            list.iter()
                .rev()
                .find(|(at, _)| *at <= tick)
                .map(|(_, value)| *value)
        };
        let mut out: Vec<(u64, V)> = Vec::with_capacity(list.len() + 2);
        match self {
            Self::Insert { at, length } => {
                for &(tick, value) in list {
                    let moved = tick > 0 && tick >= at;
                    out.push((if moved { tick + length } else { tick }, value));
                }
            }
            Self::Delete { from, to } => {
                let length = to - from;
                for &(tick, value) in list {
                    if tick < from || tick == 0 {
                        out.push((tick, value));
                    } else if tick < to {
                        // Inside: the last one survives at the cut, what follows was heard in it.
                        out.retain(|(at, _)| *at != from);
                        out.push((from, value));
                    } else {
                        out.push((tick - length, value));
                    }
                }
            }
            Self::Duplicate { from, to } => {
                let length = to - from;
                out.extend(list.iter().copied().filter(|(tick, _)| *tick < to));
                if let Some(first) = value_at(from) {
                    out.push((to, first));
                }
                out.extend(
                    list.iter()
                        .filter(|(tick, _)| *tick > from && *tick < to)
                        .map(|&(tick, value)| (tick + length, value)),
                );
                if let Some(after) = value_at(to) {
                    out.push((to + length, after));
                }
                out.extend(
                    list.iter()
                        .filter(|(tick, _)| *tick >= to && *tick > 0)
                        .map(|&(tick, value)| (tick + length, value)),
                );
                // What the copy made that changes nothing goes.
                let mut kept: Vec<(u64, V)> = Vec::with_capacity(out.len());
                for (tick, value) in out {
                    match kept.last_mut() {
                        Some(last) if last.0 == tick => last.1 = value,
                        Some(last) if last.1 == value => {}
                        _ => kept.push((tick, value)),
                    }
                }
                return kept;
            }
        }
        out
    }
}

impl SongTime {
    /// After Insert Time: changes from `at` on move later by `length`.
    #[must_use]
    pub fn insert_time(&self, at: u64, length: u64) -> Self {
        self.through(Section::Insert { at, length })
    }

    /// After Delete Time: changes after the range move earlier; of those inside it the last
    /// one survives at the cut.
    #[must_use]
    pub fn delete_time(&self, from: u64, to: u64) -> Self {
        self.through(Section::Delete { from, to })
    }

    /// After Duplicate Time: the range's changes are copied with it, and after the copy the
    /// song goes on in the tempo and signature it had.
    #[must_use]
    pub fn duplicate_time(&self, from: u64, to: u64) -> Self {
        self.through(Section::Duplicate { from, to })
    }

    fn through(&self, section: Section) -> Self {
        if self.tempo_changes.is_empty() && self.signature_changes.is_empty() {
            return self.clone();
        }
        let map = self.map();
        let tempos: Vec<(u64, Tempo)> = std::iter::once((0, self.tempo))
            .chain(
                self.tempo_changes
                    .iter()
                    .map(|change| (change.tick, change.tempo)),
            )
            .collect();
        let tempos = section.apply(&tempos);
        let meters: Vec<(u64, TimeSignature)> = std::iter::once((0, self.time_signature))
            .chain(
                self.signature_changes
                    .iter()
                    .map(|change| (map.bar_start(change.bar), change.signature)),
            )
            .collect();
        let meters = section.apply(&meters);
        // Back to bars, each counted in the bars before it, to the nearest bar line.
        let mut signature_changes: Vec<SignatureChange> = Vec::new();
        let (mut bar, mut tick, mut signature) = (0_u64, 0_u64, self.time_signature);
        for &(at, next) in meters.iter().skip(1) {
            let length = signature.ticks_per_bar().max(1);
            bar += ((at.saturating_sub(tick)) as f64 / length as f64)
                .round()
                .max(1.0) as u64;
            tick = at;
            signature = next;
            signature_changes.push(SignatureChange {
                bar,
                signature: next,
            });
        }
        let mut time = Self {
            tempo: tempos.first().map_or(self.tempo, |(_, tempo)| *tempo),
            time_signature: meters.first().map_or(self.time_signature, |(_, s)| *s),
            tempo_changes: tempos
                .iter()
                .skip(1)
                .map(|&(tick, tempo)| TempoChange { tick, tempo })
                .collect(),
            signature_changes,
        };
        time.tidy();
        time
    }
}

/// How ticks become frames for an edit of audio clips: through the song's tempo map, or at
/// one fixed rate of frames per tick.
#[derive(Clone, Debug)]
pub struct Timing {
    map: Option<TempoMap>,
    rate: SampleRate,
    steady: f64,
}

impl Timing {
    /// Through a project's tempo map, at its sample rate.
    #[must_use]
    pub fn of(project: &Project) -> Self {
        Self {
            map: Some(project.tempo_map()),
            rate: project.sample_rate,
            steady: 0.0,
        }
    }

    /// At one rate of frames per tick, everywhere.
    #[must_use]
    pub fn steady(frames_per_tick: f64) -> Self {
        Self {
            map: None,
            rate: SampleRate::default(),
            steady: frames_per_tick,
        }
    }

    /// Through a song's time, at `rate`.
    #[must_use]
    pub fn of_time(time: &SongTime, rate: SampleRate) -> Self {
        Self {
            map: Some(time.map()),
            rate,
            steady: 0.0,
        }
    }

    /// Its tempo map; `None` at a fixed rate.
    #[must_use]
    pub fn map(&self) -> Option<&TempoMap> {
        self.map.as_ref()
    }

    /// Frames per tick at `tick`.
    #[must_use]
    pub fn frames_per_tick_at(&self, tick: u64) -> f64 {
        self.map.as_ref().map_or(self.steady, |map| {
            map.frames_per_tick_at(tick as f64, self.rate)
        })
    }

    /// Frames from tick `from` to `to`, unrounded; negative when `to` is earlier.
    #[must_use]
    pub fn frames_between(&self, from: u64, to: u64) -> f64 {
        self.map.as_ref().map_or_else(
            || (to as f64 - from as f64) * self.steady,
            |map| map.frames_exact_between(from, to, self.rate),
        )
    }

    /// About how many ticks from `from` last `ms` milliseconds (at the tempo there).
    #[must_use]
    pub fn ticks_in_ms(&self, from: u64, ms: f32) -> u64 {
        let frames = f64::from(ms.max(0.0)) / 1_000.0 * self.rate.as_f64();
        (frames / self.frames_per_tick_at(from).max(f64::MIN_POSITIVE)).round() as u64
    }

    /// Milliseconds from tick `from` to `to`.
    #[must_use]
    pub fn ms_between(&self, from: u64, to: u64) -> f32 {
        (self.frames_between(from, to) / self.rate.as_f64() * 1_000.0) as f32
    }
}

/// Where an audio clip's file runs under the song's time, in frames of the project's rate
/// before the clip's stretch: from each piece's tick into the clip on, its frame from the
/// clip's start and its frames per tick. One piece, unless the clip keeps its speed across
/// a tempo change; one that follows the tempo runs its file at its start's tempo.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipTime {
    /// (tick into the clip, frames from its start, frames per tick); the first at tick 0.
    pieces: Vec<(f64, f64, f64)>,
    /// The same before the clip's start, from the song's (negative ticks and frames): where
    /// a start dragged earlier lands. Empty when the file runs at one rate there.
    before: Vec<(f64, f64, f64)>,
}

impl ClipTime {
    /// At one rate of frames per tick.
    #[must_use]
    pub fn steady(frames_per_tick: f64) -> Self {
        Self {
            pieces: vec![(0.0, 0.0, frames_per_tick)],
            before: Vec::new(),
        }
    }

    /// The clip from `start` to `end` under `time`, following the tempo or keeping its speed.
    #[must_use]
    pub fn of(start: u64, end: u64, follow_tempo: bool, time: &Timing) -> Self {
        let first = time.frames_per_tick_at(start);
        let changes: Vec<u64> = match time.map() {
            Some(map) if !follow_tempo && !map.is_steady() => map
                .tempo_change_ticks()
                .filter(|tick| *tick > start && *tick < end)
                .collect(),
            _ => Vec::new(),
        };
        let mut pieces = vec![(0.0, 0.0, first)];
        for tick in changes {
            pieces.push((
                (tick - start) as f64,
                time.frames_between(start, tick),
                time.frames_per_tick_at(tick),
            ));
        }
        // Before a clip that keeps its speed, each tempo from the song's start.
        let before = match time.map() {
            Some(map) if !follow_tempo && !map.is_steady() => std::iter::once(0)
                .chain(map.tempo_change_ticks())
                .filter(|tick| *tick < start)
                .map(|tick| {
                    (
                        tick as f64 - start as f64,
                        time.frames_between(start, tick),
                        time.frames_per_tick_at(tick),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        Self { pieces, before }
    }

    /// The pieces: (tick into the clip, frames from its start, frames per tick).
    #[must_use]
    pub fn pieces(&self) -> &[(f64, f64, f64)] {
        &self.pieces
    }

    fn piece(&self, tick: f64) -> (f64, f64, f64) {
        if tick < 0.0 && !self.before.is_empty() {
            let after = self.before.partition_point(|piece| piece.0 <= tick);
            return self.before[after.saturating_sub(1)];
        }
        let after = self.pieces.partition_point(|piece| piece.0 <= tick);
        self.pieces[after.saturating_sub(1)]
    }

    /// Frames from the clip's start to `tick` into it.
    #[must_use]
    pub fn frame_at(&self, tick: f64) -> f64 {
        let (from, frame, per) = self.piece(tick);
        frame + (tick - from) * per
    }

    /// The tick into the clip at `frame` frames from its start.
    #[must_use]
    pub fn tick_at(&self, frame: f64) -> f64 {
        let pieces = if frame < 0.0 && !self.before.is_empty() {
            &self.before
        } else {
            &self.pieces
        };
        let after = pieces.partition_point(|piece| piece.1 <= frame);
        let (from, at, per) = pieces[after.saturating_sub(1)];
        from + (frame - at) / per
    }

    /// Frames per tick at `tick` into the clip.
    #[must_use]
    pub fn frames_per_tick_at(&self, tick: f64) -> f64 {
        self.piece(tick).2
    }

    /// Whether it runs at one rate all along.
    #[must_use]
    pub fn is_steady(&self) -> bool {
        self.pieces.len() == 1
    }
}

/// A stretch of constant tempo. Private, so ramps can be added without changing callers.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TempoSegment {
    /// Where it starts.
    tick: u64,
    tempo: Tempo,
    /// The time at its start, from the song's start.
    seconds: f64,
}

impl TempoSegment {
    /// Seconds per tick inside it.
    fn seconds_per_tick(&self) -> f64 {
        60.0 / (self.tempo.bpm() * TICKS_PER_QUARTER as f64)
    }
}

/// A stretch of bars with one time signature, starting on a bar line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MeterSegment {
    tick: u64,
    /// The bar it starts at, counted from 0.
    bar: u64,
    signature: TimeSignature,
}

/// The song's tempo and time-signature changes, ready for look-ups.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoMap {
    /// Sorted by tick, the first at 0; never empty.
    tempos: Vec<TempoSegment>,
    /// Sorted by bar, the first at bar 0; never empty.
    meters: Vec<MeterSegment>,
}

/// Where a tick is in the bars, all counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarBeat {
    pub bar: u64,
    pub beat: u64,
    /// Ticks after the beat's start.
    pub tick: u64,
}

impl TempoMap {
    /// The map of a project: its first tempo and signature and the changes after them.
    #[must_use]
    pub fn of(project: &Project) -> Self {
        if project.tempo_changes.is_empty() && project.signature_changes.is_empty() {
            return Self::from_changes(&[(0, project.tempo)], &[(0, project.time_signature)]);
        }
        SongTime::of(project).map()
    }

    /// Whether it has one tempo all along.
    #[must_use]
    pub fn is_steady(&self) -> bool {
        self.tempos.len() == 1
    }

    /// Whether it has one tempo and one signature all along.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.tempos.len() == 1 && self.meters.len() == 1
    }

    /// The ticks where the tempo changes, after the start.
    pub fn tempo_change_ticks(&self) -> impl Iterator<Item = u64> + '_ {
        self.tempos.iter().skip(1).map(|segment| segment.tick)
    }

    /// Frames from tick `from` to `to` (negative when `to` is earlier), unrounded. Within one
    /// tempo it is `(to - from) × frames per tick`, as a single tempo always computed it.
    #[must_use]
    pub fn frames_exact_between(&self, from: u64, to: u64, rate: SampleRate) -> f64 {
        let (a, b) = (
            self.tempo_segment(from as f64),
            self.tempo_segment(to as f64),
        );
        if std::ptr::eq(a, b) {
            (to as f64 - from as f64) * self.segment_frames_per_tick(a, rate)
        } else {
            self.tick_to_frame_exact(to as f64, rate) - self.tick_to_frame_exact(from as f64, rate)
        }
    }

    /// A map from tempo changes (tick, tempo) and signature changes (bar, signature), in any
    /// order. The first of each holds from the song's start whatever its place; of two on
    /// the same tick or bar, the later in the list wins. Empty lists mean 120 BPM and 4/4.
    #[must_use]
    pub fn from_changes(tempos: &[(u64, Tempo)], meters: &[(u64, TimeSignature)]) -> Self {
        let mut tempo_list = tempos.to_vec();
        tempo_list.sort_by_key(|(tick, _)| *tick);
        let mut segments: Vec<TempoSegment> = Vec::with_capacity(tempo_list.len().max(1));
        for (tick, tempo) in tempo_list {
            let tick = if segments.is_empty() { 0 } else { tick };
            match segments.last_mut() {
                Some(last) if last.tick == tick => last.tempo = tempo,
                Some(last) => {
                    let seconds =
                        last.seconds + (tick - last.tick) as f64 * last.seconds_per_tick();
                    segments.push(TempoSegment {
                        tick,
                        tempo,
                        seconds,
                    });
                }
                None => segments.push(TempoSegment {
                    tick,
                    tempo,
                    seconds: 0.0,
                }),
            }
        }
        if segments.is_empty() {
            segments.push(TempoSegment {
                tick: 0,
                tempo: Tempo::default(),
                seconds: 0.0,
            });
        }

        let mut meter_list = meters.to_vec();
        meter_list.sort_by_key(|(bar, _)| *bar);
        let mut bars: Vec<MeterSegment> = Vec::with_capacity(meter_list.len().max(1));
        for (bar, signature) in meter_list {
            let bar = if bars.is_empty() { 0 } else { bar };
            match bars.last_mut() {
                Some(last) if last.bar == bar => last.signature = signature,
                Some(last) => {
                    let tick = last.tick + (bar - last.bar) * last.signature.ticks_per_bar();
                    bars.push(MeterSegment {
                        tick,
                        bar,
                        signature,
                    });
                }
                None => bars.push(MeterSegment {
                    tick: 0,
                    bar: 0,
                    signature,
                }),
            }
        }
        if bars.is_empty() {
            bars.push(MeterSegment {
                tick: 0,
                bar: 0,
                signature: TimeSignature::default(),
            });
        }
        Self {
            tempos: segments,
            meters: bars,
        }
    }

    /// The tempo segment holding `tick`.
    fn tempo_segment(&self, tick: f64) -> &TempoSegment {
        let after = self
            .tempos
            .partition_point(|segment| segment.tick as f64 <= tick);
        &self.tempos[after.saturating_sub(1)]
    }

    /// The signature segment holding `tick`.
    fn meter_segment(&self, tick: u64) -> &MeterSegment {
        let after = self.meters.partition_point(|segment| segment.tick <= tick);
        &self.meters[after.saturating_sub(1)]
    }

    /// Seconds from the song's start to `tick` (negative ticks run at the first tempo).
    #[must_use]
    pub fn tick_to_seconds(&self, tick: f64) -> f64 {
        let segment = self.tempo_segment(tick);
        segment.seconds + (tick - segment.tick as f64) * segment.seconds_per_tick()
    }

    /// The tick `seconds` after the song's start.
    #[must_use]
    pub fn seconds_to_tick(&self, seconds: f64) -> f64 {
        let after = self
            .tempos
            .partition_point(|segment| segment.seconds <= seconds);
        let segment = &self.tempos[after.saturating_sub(1)];
        segment.tick as f64 + (seconds - segment.seconds) / segment.seconds_per_tick()
    }

    /// Where to start so that up to `seconds` whole seconds of the song play before `tick`,
    /// and the seconds the song lacks there.
    #[must_use]
    pub fn seconds_before(&self, tick: f64, seconds: u32) -> (f64, u32) {
        let end = self.tick_to_seconds(tick.max(0.0));
        // A hair short of a whole second is one.
        let song = ((end + 1e-6).floor() as u32).min(seconds);
        let from = self.seconds_to_tick((end - f64::from(song)).max(0.0));
        (from.max(0.0), seconds - song)
    }

    /// The frame `tick` falls on at `rate`, rounded as [`crate::ticks_to_frames`] does.
    #[must_use]
    pub fn tick_to_frame(&self, tick: u64, rate: SampleRate) -> u64 {
        let segment = self.tempo_segment(tick as f64);
        // The same expression as ticks_to_frames inside the segment, so one segment gives
        // the same frame.
        let local = (tick - segment.tick) as f64 * rate.as_f64() * 60.0
            / (segment.tempo.bpm() * TICKS_PER_QUARTER as f64);
        let frames = segment.seconds * rate.as_f64() + local;
        if frames.is_finite() {
            frames.round().max(0.0) as u64
        } else {
            0
        }
    }

    /// The tick at `frame` at `rate`, rounded as [`crate::frames_to_ticks`] does.
    #[must_use]
    pub fn frame_to_tick(&self, frame: u64, rate: SampleRate) -> u64 {
        let frame = frame as f64;
        let after = self
            .tempos
            .partition_point(|segment| segment.seconds * rate.as_f64() <= frame);
        let segment = &self.tempos[after.saturating_sub(1)];
        let local = (frame - segment.seconds * rate.as_f64())
            * segment.tempo.bpm()
            * TICKS_PER_QUARTER as f64
            / (rate.as_f64() * 60.0);
        let ticks = segment.tick as f64 + local;
        if ticks.is_finite() {
            ticks.round().max(0.0) as u64
        } else {
            0
        }
    }

    /// The frames `ticks` take from tick `from` on. Inside one tempo segment this is exactly
    /// [`crate::ticks_to_frames`] of `ticks` at its tempo, so offsets from a clip's start
    /// round as they always did; across a change, the difference of the two frames.
    #[must_use]
    pub fn frames_after(&self, from: u64, ticks: u64, rate: SampleRate) -> u64 {
        let to = from.saturating_add(ticks);
        let segment = self.tempo_segment(from as f64);
        if std::ptr::eq(segment, self.tempo_segment(to as f64)) {
            crate::ticks_to_frames(ticks, rate, segment.tempo)
        } else {
            self.frames_between(from, to, rate)
        }
    }

    /// The (fractional) frame `tick` falls on at `rate`.
    #[must_use]
    pub fn tick_to_frame_exact(&self, tick: f64, rate: SampleRate) -> f64 {
        let segment = self.tempo_segment(tick);
        segment.seconds * rate.as_f64()
            + (tick - segment.tick as f64) * self.segment_frames_per_tick(segment, rate)
    }

    /// The (fractional) tick at `frame` at `rate`: with one tempo, `frame / frames per tick`.
    #[must_use]
    pub fn frame_to_tick_exact(&self, frame: f64, rate: SampleRate) -> f64 {
        let after = self
            .tempos
            .partition_point(|segment| segment.seconds * rate.as_f64() <= frame);
        let segment = &self.tempos[after.saturating_sub(1)];
        segment.tick as f64
            + (frame - segment.seconds * rate.as_f64())
                / self.segment_frames_per_tick(segment, rate)
    }

    fn segment_frames_per_tick(&self, segment: &TempoSegment, rate: SampleRate) -> f64 {
        rate.as_f64() * 60.0 / (segment.tempo.bpm() * TICKS_PER_QUARTER as f64)
    }

    /// Frames from tick `from` to tick `to` (0 when `to` is not after it): for a clip that
    /// crosses a change.
    #[must_use]
    pub fn frames_between(&self, from: u64, to: u64, rate: SampleRate) -> u64 {
        self.tick_to_frame(to, rate)
            .saturating_sub(self.tick_to_frame(from, rate))
    }

    /// The tempo at `tick`.
    #[must_use]
    pub fn tempo_at(&self, tick: f64) -> Tempo {
        self.tempo_segment(tick).tempo
    }

    /// Frames per tick at `tick`, at `rate`.
    #[must_use]
    pub fn frames_per_tick_at(&self, tick: f64, rate: SampleRate) -> f64 {
        rate.as_f64() * 60.0 / (self.tempo_at(tick).bpm() * TICKS_PER_QUARTER as f64)
    }

    /// The time signature at `tick`.
    #[must_use]
    pub fn signature_at(&self, tick: u64) -> TimeSignature {
        self.meter_segment(tick).signature
    }

    /// The length of the bar `tick` is in.
    #[must_use]
    pub fn bar_length_at(&self, tick: u64) -> u64 {
        self.signature_at(tick).ticks_per_bar()
    }

    /// The length of a beat at `tick`.
    #[must_use]
    pub fn beat_length_at(&self, tick: u64) -> u64 {
        beat_length(self.signature_at(tick))
    }

    /// The first beat at or after `tick`: its tick, and whether it starts a bar.
    #[must_use]
    pub fn next_beat(&self, tick: u64) -> (u64, bool) {
        let at = self.bar_beat(tick);
        if at.tick == 0 {
            return (tick, at.beat == 0);
        }
        let next = tick - at.tick + self.beat_length_at(tick);
        let bar = self.bar_start(at.bar + 1);
        if next >= bar {
            (bar, true)
        } else {
            (next, false)
        }
    }

    /// The bar, beat and tick in the beat that `tick` is at.
    #[must_use]
    pub fn bar_beat(&self, tick: u64) -> BarBeat {
        let segment = self.meter_segment(tick);
        let (bar_ticks, beat_ticks) = (
            segment.signature.ticks_per_bar(),
            beat_length(segment.signature),
        );
        let local = tick - segment.tick;
        let in_bar = local % bar_ticks;
        BarBeat {
            bar: segment.bar + local / bar_ticks,
            beat: in_bar / beat_ticks,
            tick: in_bar % beat_ticks,
        }
    }

    /// The signatures from `from` to `to`: each as (its first tick, its first bar from 0,
    /// the signature), the first the one `from` is in. One item without changes.
    #[must_use]
    pub fn meter_spans(&self, from: u64, to: u64) -> Vec<(u64, u64, TimeSignature)> {
        let first = self
            .meters
            .partition_point(|segment| segment.tick <= from)
            .saturating_sub(1);
        self.meters[first..]
            .iter()
            .take_while(|segment| segment.tick <= to || segment.tick <= from)
            .map(|segment| (segment.tick, segment.bar, segment.signature))
            .collect()
    }

    /// The start of the bar `tick` is in.
    #[must_use]
    pub fn bar_floor(&self, tick: u64) -> u64 {
        self.bar_start(self.bar_beat(tick).bar)
    }

    /// The first bar line at or after `tick`.
    #[must_use]
    pub fn bar_ceil(&self, tick: u64) -> u64 {
        let at = self.bar_beat(tick);
        if at.beat == 0 && at.tick == 0 {
            tick
        } else {
            self.bar_start(at.bar + 1)
        }
    }

    /// The ticks `bars` bars take from `tick` on, each as long as the bar it starts in.
    #[must_use]
    pub fn bars_from(&self, tick: u64, bars: u64) -> u64 {
        if self.meters.len() == 1 {
            return bars * self.meters[0].signature.ticks_per_bar();
        }
        let mut at = tick;
        for _ in 0..bars {
            at += self.bar_length_at(at);
        }
        at - tick
    }

    /// The tick `seconds` after `tick` (before it when negative).
    #[must_use]
    pub fn advance(&self, tick: f64, seconds: f64) -> f64 {
        if self.is_steady() {
            // As one tempo always computed it.
            return tick + seconds * self.tempos[0].tempo.bpm() / 60.0 * TICKS_PER_QUARTER as f64;
        }
        self.seconds_to_tick(self.tick_to_seconds(tick) + seconds)
    }

    /// Where bar `bar` (from 0) starts.
    #[must_use]
    pub fn bar_start(&self, bar: u64) -> u64 {
        let after = self.meters.partition_point(|segment| segment.bar <= bar);
        let segment = &self.meters[after.saturating_sub(1)];
        segment.tick + (bar - segment.bar) * segment.signature.ticks_per_bar()
    }
}

/// A beat's length in ticks under `signature`.
fn beat_length(signature: TimeSignature) -> u64 {
    TICKS_PER_QUARTER * 4 / u64::from(signature.denominator())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frames_to_ticks, ticks_to_frames};
    use std::sync::Arc;

    fn tempo(bpm: f64) -> Tempo {
        Tempo::new(bpm).expect("tempo")
    }

    fn rate(hz: u32) -> SampleRate {
        SampleRate::new(hz).expect("rate")
    }

    fn signature(n: u8, d: u8) -> TimeSignature {
        TimeSignature::new(n, d).expect("signature")
    }

    #[test]
    fn one_tempo_converts_exactly_as_before() {
        let bpms = [20.0, 60.0, 93.7, 120.0, 124.0, 133.333, 174.0, 999.0];
        let rates = [8_000, 44_100, 48_000, 88_200, 96_000, 192_000, 384_000];
        let mut ticks: Vec<u64> = (0..2_000).collect();
        ticks.extend((0..2_000).map(|n| n * 9_973 + 1));
        ticks.extend([u64::from(u32::MAX), 1 << 40, 123_456_789_012]);
        for bpm in bpms {
            let map = TempoMap::from_changes(&[(0, tempo(bpm))], &[]);
            for hz in rates {
                for &tick in &ticks {
                    assert_eq!(
                        map.tick_to_frame(tick, rate(hz)),
                        ticks_to_frames(tick, rate(hz), tempo(bpm)),
                        "tick {tick} at {bpm} BPM, {hz} Hz"
                    );
                    let frame = tick.wrapping_mul(7) % (1 << 45);
                    assert_eq!(
                        map.frame_to_tick(frame, rate(hz)),
                        frames_to_ticks(frame, rate(hz), tempo(bpm)),
                        "frame {frame} at {bpm} BPM, {hz} Hz"
                    );
                }
            }
        }
    }

    #[test]
    fn a_projects_map_has_its_tempo_and_signature() {
        let mut project = crate::demo::demo_project("Map", rate(44_100), tempo(97.0));
        project.time_signature = signature(3, 4);
        let map = TempoMap::of(&project);
        assert_eq!(map.tempo_at(1e9), project.tempo);
        assert_eq!(map.signature_at(1 << 30), project.time_signature);
        assert_eq!(map.bar_length_at(0), project.ticks_per_bar());
    }

    /// 120 BPM, then 60 from bar 3 (tick 7 680), then 240 from tick 11 520.
    fn changing() -> TempoMap {
        TempoMap::from_changes(
            &[
                (11_520, tempo(240.0)),
                (0, tempo(120.0)),
                (7_680, tempo(60.0)),
            ],
            &[
                (0, signature(4, 4)),
                (2, signature(3, 4)),
                (4, signature(7, 8)),
            ],
        )
    }

    #[test]
    fn seconds_follow_each_tempo() {
        let map = changing();
        // Two bars of 4/4 at 120: 4 seconds.
        assert!((map.tick_to_seconds(7_680.0) - 4.0).abs() < 1e-9);
        // Then 3 840 ticks at 60 BPM: 4 seconds more.
        assert!((map.tick_to_seconds(11_520.0) - 8.0).abs() < 1e-9);
        // Past the last change, at 240: a quarter in a quarter second.
        assert!((map.tick_to_seconds(12_480.0) - 8.25).abs() < 1e-9);
        assert_eq!(map.tempo_at(7_679.0), tempo(120.0));
        assert_eq!(map.tempo_at(7_680.0), tempo(60.0));
        for tick in [0.0, 1.5, 7_679.9, 7_680.0, 7_680.1, 11_520.0, 1e7] {
            let back = map.seconds_to_tick(map.tick_to_seconds(tick));
            assert!((back - tick).abs() < 1e-6, "{tick} → {back}");
        }
    }

    #[test]
    fn frames_round_trip_across_changes() {
        let map = changing();
        let hz = rate(48_000);
        // Exactly on a change: 4 s and 8 s.
        assert_eq!(map.tick_to_frame(7_680, hz), 192_000);
        assert_eq!(map.tick_to_frame(11_520, hz), 384_000);
        assert_eq!(map.frame_to_tick(192_000, hz), 7_680);
        assert_eq!(map.frame_to_tick(384_000, hz), 11_520);
        for tick in (0..40_000).step_by(37) {
            assert_eq!(map.frame_to_tick(map.tick_to_frame(tick, hz), hz), tick);
        }
        // A clip over the slow change: a bar at 120 then a bar at 60.
        assert_eq!(map.frames_between(3_840, 11_520, hz), 96_000 + 192_000);
        assert_eq!(map.frames_between(11_520, 3_840, hz), 0);
        assert!((map.frames_per_tick_at(8_000.0, hz) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn bars_follow_each_signature() {
        let map = changing();
        // Bars 0–1 of 4/4 (3 840), bars 2–3 of 3/4 (2 880), then 7/8 (3 360) from 13 440.
        assert_eq!(map.bar_start(2), 7_680);
        assert_eq!(map.bar_start(4), 13_440);
        assert_eq!(map.bar_start(5), 16_800);
        assert_eq!(map.bar_length_at(7_679), 3_840);
        assert_eq!(map.bar_length_at(7_680), 2_880);
        assert_eq!(map.bar_length_at(20_000), 3_360);
        assert_eq!(
            map.bar_beat(7_680 + 2_880 + 960 + 5),
            BarBeat {
                bar: 3,
                beat: 1,
                tick: 5
            }
        );
        // An eighth-note beat in 7/8.
        assert_eq!(
            map.bar_beat(13_440 + 3_360 + 480 * 6),
            BarBeat {
                bar: 5,
                beat: 6,
                tick: 0
            }
        );
        for bar in 0..20 {
            assert_eq!(map.bar_beat(map.bar_start(bar)).bar, bar);
        }
    }

    #[test]
    fn an_empty_or_late_first_change_still_starts_the_song() {
        let map = TempoMap::from_changes(&[(960, tempo(90.0))], &[(3, signature(6, 8))]);
        assert_eq!(map.tempo_at(0.0), tempo(90.0));
        assert_eq!(map.signature_at(0), signature(6, 8));
        let empty = TempoMap::from_changes(&[], &[]);
        assert_eq!(empty.tempo_at(0.0), Tempo::default());
        assert_eq!(empty.signature_at(0), TimeSignature::default());
    }

    #[test]
    fn one_tempo_converts_as_before_to_the_bit() {
        let rate = SampleRate::new(44_100).unwrap();
        let tempo = Tempo::new(97.3).unwrap();
        let map = TempoMap::from_changes(&[(0, tempo)], &[(0, TimeSignature::new(4, 4).unwrap())]);
        let per_tick = rate.as_f64() * 60.0 / (tempo.bpm() * TICKS_PER_QUARTER as f64);
        for frame in [0.0, 1.0, 12_345.678, 9.9e8] {
            assert_eq!(
                map.frame_to_tick_exact(frame, rate).to_bits(),
                (frame / per_tick).to_bits()
            );
        }
        for (from, ticks) in [(0, 0), (3_840, 7), (1_234_567, 960_001)] {
            assert_eq!(
                map.frames_after(from, ticks, rate),
                crate::ticks_to_frames(ticks, rate, tempo)
            );
        }
        let two = TempoMap::from_changes(
            &[(0, tempo), (3_840, Tempo::new(140.0).unwrap())],
            &[(0, TimeSignature::new(4, 4).unwrap())],
        );
        assert_eq!(
            two.frames_after(3_000, 1_000, rate),
            two.tick_to_frame(4_000, rate) - two.tick_to_frame(3_000, rate)
        );
        let back = two.frame_to_tick_exact(two.tick_to_frame_exact(5_000.5, rate), rate);
        assert!((back - 5_000.5).abs() < 1e-6);
    }

    #[test]
    fn beats_are_walked_through_a_signature_change() {
        let map = TempoMap::from_changes(
            &[(0, Tempo::new(120.0).unwrap())],
            &[
                (0, TimeSignature::new(4, 4).unwrap()),
                (1, TimeSignature::new(6, 8).unwrap()),
            ],
        );
        assert_eq!(map.next_beat(0), (0, true));
        assert_eq!(map.next_beat(1), (960, false));
        assert_eq!(map.next_beat(2_881), (3_840, true));
        // Eighths in 6/8: six beats of 480 to the next bar at 3840 + 2880.
        assert_eq!(map.next_beat(3_841), (4_320, false));
        assert_eq!(map.next_beat(6_241), (6_720, true));
    }

    fn two_tempo_project() -> Project {
        let mut project = Project::new(
            "Two",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        project.tempo_changes = vec![TempoChange {
            tick: 7_680,
            tempo: Tempo::new(90.0).unwrap(),
        }];
        project.signature_changes = vec![SignatureChange {
            bar: 4,
            signature: TimeSignature::new(7, 8).unwrap(),
        }];
        project
    }

    #[test]
    fn a_song_with_one_tempo_is_written_as_before_and_changes_round_trip() {
        let plain = Project::new(
            "One",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("tempo_changes") && !json.contains("signature_changes"));
        let two = two_tempo_project();
        let json = serde_json::to_string(&two).unwrap();
        let back: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(back, two);
        assert!(back.validate().is_ok());
        let map = back.tempo_map();
        assert_eq!(map.tempo_at(7_679.0).bpm(), 120.0);
        assert_eq!(map.tempo_at(7_680.0).bpm(), 90.0);
        assert_eq!(map.bar_start(4), 4 * 3_840);
        assert_eq!(map.bar_length_at(4 * 3_840), 3_360);
    }

    #[test]
    fn untidy_changes_do_not_validate_and_tidy_mends_them() {
        let mut project = two_tempo_project();
        project.tempo_changes.push(TempoChange {
            tick: 0,
            tempo: Tempo::new(70.0).unwrap(),
        });
        assert!(project.validate().is_err());
        let mut time = SongTime::of(&project);
        time.tidy();
        time.put(&mut project);
        assert!(project.validate().is_ok());
        assert_eq!(project.tempo_changes.len(), 1);
    }

    #[test]
    fn the_tempo_map_edit_undoes_and_the_first_segment_is_the_plain_tempo() {
        let mut project = two_tempo_project();
        let before = Arc::new(SongTime::of(&project));
        let mut after = SongTime::of(&project);
        after.tempo_changes.push(TempoChange {
            tick: 15_360,
            tempo: Tempo::new(140.0).unwrap(),
        });
        let edit = crate::Edit::SetTempoMap {
            label: "Add Tempo Change",
            before: before.clone(),
            after: Arc::new(after),
            clips: None,
        };
        edit.apply(&mut project).unwrap();
        assert_eq!(project.tempo_changes.len(), 2);
        edit.revert(&mut project).unwrap();
        assert_eq!(SongTime::of(&project), *before);
        // Setting the tempo as always sets the first segment and leaves the changes.
        let set = crate::Edit::SetTempo {
            before: project.tempo,
            after: Tempo::new(100.0).unwrap(),
            clips: None,
        };
        set.apply(&mut project).unwrap();
        assert_eq!(project.tempo_map().tempo_at(0.0).bpm(), 100.0);
        assert_eq!(project.tempo_map().tempo_at(8_000.0).bpm(), 90.0);
    }

    #[test]
    fn section_edits_move_the_changes_with_the_time() {
        let time = SongTime::of(&two_tempo_project());
        let inserted = time.insert_time(3_840, 3_840);
        assert_eq!(inserted.tempo_changes[0].tick, 11_520);
        assert_eq!(inserted.signature_changes[0].bar, 5);
        // A change inside a deleted range survives at the cut.
        let deleted = time.delete_time(3_840, 11_520);
        assert_eq!(deleted.tempo_changes[0].tick, 3_840);
        assert_eq!(deleted.tempo_changes[0].tempo.bpm(), 90.0);
        // A copy of the range before the change: the song goes on at 90 after it.
        let doubled = time.duplicate_time(0, 7_680);
        let ticks: Vec<(u64, f64)> = doubled
            .tempo_changes
            .iter()
            .map(|change| (change.tick, change.tempo.bpm()))
            .collect();
        assert_eq!(ticks, [(15_360, 90.0)]);
        // A copy across the change: 120 again where the copy starts.
        let across = time.duplicate_time(3_840, 11_520);
        let ticks: Vec<(u64, f64)> = across
            .tempo_changes
            .iter()
            .map(|change| (change.tick, change.tempo.bpm()))
            .collect();
        assert_eq!(ticks, [(7_680, 90.0), (11_520, 120.0), (15_360, 90.0)]);
        assert!(across.is_tidy());
    }

    #[test]
    fn a_clip_that_keeps_its_speed_keeps_its_seconds_when_a_later_tempo_changes() {
        use crate::{AudioClip, Clip, ClipId, Track, TrackId, TrackKind};
        let project = two_tempo_project();
        let mut track = Track::new(TrackId::new(1), "Audio", TrackKind::Audio);
        let mut clip = AudioClip::new(ClipId::new(2), "Loop", 7_680, 1_920, "a.wav");
        clip.follow_tempo = false;
        track.clips.push(Clip::Audio(clip.clone()));
        let mut following = clip;
        following.id = ClipId::new(3);
        following.start_tick = 11_520;
        following.follow_tempo = true;
        track.clips.push(Clip::Audio(following));
        let tracks = vec![Arc::new(track)];
        let mut faster = SongTime::of(&project);
        faster.tempo_changes[0].tempo = Tempo::new(180.0).unwrap();
        let after = crate::arrange::follow_time(&tracks, &project.tempo_map(), &faster.map());
        let (Clip::Audio(kept), Clip::Audio(followed)) = (&after[0].clips[0], &after[0].clips[1])
        else {
            panic!("audio clips");
        };
        // 90 to 180 BPM: the same seconds are twice the ticks; the other stretches to half.
        assert_eq!(kept.length_ticks, 3_840);
        assert_eq!(followed.length_ticks, 1_920);
        assert!((followed.stretch - 0.5).abs() < 1e-9);
    }

    #[test]
    fn audio_clips_moved_or_copied_across_a_change_keep_their_sound_and_come_back_exactly() {
        use crate::{AudioClip, Clip, ClipId, Track, TrackId, TrackKind};
        // 120 BPM, then 60 from tick 3840.
        let mut project = Project::new(
            "Move",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        );
        project.tempo_changes = vec![TempoChange {
            tick: 3_840,
            tempo: Tempo::new(60.0).unwrap(),
        }];
        let time = Timing::of(&project);
        let mut track = Track::new(TrackId::new(1), "Audio", TrackKind::Audio);
        let mut kept = AudioClip::new(ClipId::new(2), "Kept", 0, 960, "samples/a.wav");
        kept.follow_tempo = false;
        let mut followed = AudioClip::new(ClipId::new(3), "Followed", 960, 960, "samples/a.wav");
        followed.follow_tempo = true;
        track.clips = vec![Clip::Audio(kept), Clip::Audio(followed)];
        let base = vec![Arc::new(track)];
        let all = std::collections::BTreeSet::from([ClipId::new(2), ClipId::new(3)]);
        let moved = crate::arrange::move_clips(&base, &all, 3_840, 0, &time);
        let audio = |tracks: &[Arc<Track>], index: usize| match &tracks[0].clips[index] {
            Clip::Audio(audio) => audio.clone(),
            Clip::Midi(_) => panic!("audio"),
        };
        // At half the tempo the same half second is half the ticks; the following one
        // plays its file half as fast, so twice as drawn out.
        assert_eq!(audio(&moved, 0).length_ticks, 480);
        assert!((audio(&moved, 1).stretch - 2.0).abs() < 1e-9);
        assert_eq!(audio(&moved, 1).length_ticks, 960);
        let back = crate::arrange::move_clips(&moved, &all, -3_840, 0, &time);
        assert_eq!(back, base, "and back, the exact clips");
        // A copy of the following clip moved to end at the change lands after it, retimed.
        let one = std::collections::BTreeSet::from([ClipId::new(3)]);
        let late = crate::arrange::move_clips(&base, &one, 1_920, 0, &time);
        let (copied, copies) = crate::arrange::duplicate_after(&late, &one, || 50, &time);
        let copy = copied[0]
            .clips
            .iter()
            .find(|clip| copies.iter().any(|(_, copy)| *copy == clip.id()))
            .expect("the copy");
        assert_eq!(copy.start_tick(), 3_840);
        let Clip::Audio(copy) = copy else {
            panic!("audio")
        };
        assert!((copy.stretch - 2.0).abs() < 1e-9);
        // Duplicate Time across the change: the copy of the clip under 120 lands under 60.
        let mut song = project.clone();
        song.tracks = base.clone();
        let mut next = 100;
        let edit = crate::sections::duplicate(&song, (0, 3_840), &mut || {
            next += 1;
            next
        })
        .unwrap();
        edit.apply(&mut song).unwrap();
        song.next_id = 200;
        // The copy starts at 3840 under 120 again (the duplicate restores it there), then
        // 60 from 7680: the kept clip's copy plays its half second in the same ticks.
        let copy = song.tracks[0]
            .clips
            .iter()
            .find(|c| c.start_tick() == 3_840)
            .expect("a copy");
        assert_eq!(copy.end_tick() - copy.start_tick(), 960);
        assert_eq!(song.validate(), Ok(()));
    }

    #[test]
    fn bars_and_seconds_are_counted_through_the_changes() {
        // 4/4 for two bars, then 3/4; 120 BPM, then 60 from tick 7680.
        let map = TempoMap::from_changes(
            &[(0, tempo(120.0)), (7_680, tempo(60.0))],
            &[(0, signature(4, 4)), (2, signature(3, 4))],
        );
        assert_eq!(map.bar_floor(8_000), 7_680);
        assert_eq!(map.bar_ceil(8_000), 10_560);
        assert_eq!(map.bar_ceil(7_680), 7_680);
        assert_eq!(map.bars_from(3_840, 2), 3_840 + 2_880);
        // Two seconds from tick 5760 (one second before the change): 1920 + 960 ticks.
        assert!((map.advance(5_760.0, 2.0) - 8_640.0).abs() < 1e-9);
        assert!((map.advance(8_640.0, -2.0) - 5_760.0).abs() < 1e-9);
        // One tempo: as it always computed it.
        let plain = TempoMap::from_changes(&[(0, tempo(120.0))], &[]);
        assert_eq!(
            plain.advance(100.0, 0.5),
            100.0 + 0.5 * 120.0 / 60.0 * 960.0
        );
        assert_eq!(plain.bars_from(10, 3), 3 * 3_840);
    }

    #[test]
    fn a_clip_that_keeps_its_speed_runs_its_file_a_piece_at_a_time() {
        let mut project = Project::new("Clip", rate(48_000), tempo(120.0));
        project.tempo_changes = vec![TempoChange {
            tick: 960,
            tempo: tempo(60.0),
        }];
        let time = Timing::of(&project);
        // 25 frames a tick at 120, 50 at 60.
        let kept = ClipTime::of(0, 1_920, false, &time);
        assert_eq!(kept.pieces().len(), 2);
        assert!((kept.frame_at(1_440.0) - (24_000.0 + 24_000.0)).abs() < 1e-6);
        assert!((kept.tick_at(48_000.0) - 1_440.0).abs() < 1e-6);
        // One that follows the tempo runs at its start's all along.
        let followed = ClipTime::of(0, 1_920, true, &time);
        assert!(followed.is_steady());
        assert!((followed.frame_at(1_440.0) - 36_000.0).abs() < 1e-6);
    }

    #[test]
    fn single_changes_are_added_moved_and_removed_within_their_neighbours() {
        let plain = SongTime {
            tempo: tempo(120.0),
            time_signature: signature(4, 4),
            tempo_changes: Vec::new(),
            signature_changes: Vec::new(),
        };
        // Added: the tempo in force; not at the start, not twice.
        let (one, index) = plain.with_tempo_added(7_680).expect("added");
        assert_eq!(
            one.tempo_changes,
            [TempoChange {
                tick: 7_680,
                tempo: tempo(120.0)
            }]
        );
        assert!(one.with_tempo_added(7_680).is_none() && plain.with_tempo_added(0).is_none());
        let (two, _) = one
            .with_tempo(Some(index), tempo(90.0))
            .with_tempo_added(15_360)
            .expect("added");
        assert_eq!(two.tempo_changes[1].tempo, tempo(90.0));
        // Moved: a step before its neighbour at most, never to the start.
        assert_eq!(two.with_tempo_moved(1, 0, 240).tempo_changes[1].tick, 7_920);
        assert_eq!(two.with_tempo_moved(0, 0, 240).tempo_changes[0].tick, 240);
        assert_eq!(
            two.with_tempo_moved(0, 99_999, 240).tempo_changes[0].tick,
            15_120
        );
        assert_eq!(two.without_tempo(0).tempo_changes.len(), 1);
        // The segment at a tick, for the top bar.
        assert_eq!(two.tempo_segment_at(100), None);
        assert_eq!(two.tempo_segment_at(8_000), Some(0));
        assert_eq!(two.tempo_of(Some(0)), tempo(90.0));
    }

    #[test]
    fn a_new_signature_keeps_later_changes_on_their_bars() {
        // 4/4, with 6/8 from bar 6; then 3/4 from bar 2: the 6/8 stays at bar 6, which now
        // starts after two bars of 4/4 and four of 3/4.
        let song = SongTime {
            tempo: tempo(120.0),
            time_signature: signature(4, 4),
            tempo_changes: Vec::new(),
            signature_changes: vec![SignatureChange {
                bar: 6,
                signature: signature(6, 8),
            }],
        };
        let (added, index) = song.with_signature_added(2).expect("added");
        let three = added.with_signature(Some(index), signature(3, 4));
        assert_eq!(three.signature_changes[1].bar, 6);
        assert_eq!(three.map().bar_start(6), 2 * 3_840 + 4 * 2_880);
        // Moved, a bar from its neighbours at most.
        assert_eq!(three.with_signature_moved(0, 9).signature_changes[0].bar, 5);
        assert_eq!(three.with_signature_moved(0, 0).signature_changes[0].bar, 1);
        assert!(three.is_tidy());
    }

    #[test]
    fn a_start_dragged_back_past_a_change_lands_where_the_audio_was() {
        // 120 BPM, then 60 from tick 960 (frame 24 000); a clip keeping its speed from 1920.
        let mut project = Project::new("Drag", rate(48_000), tempo(120.0));
        project.tempo_changes = vec![TempoChange {
            tick: 960,
            tempo: tempo(60.0),
        }];
        let time = Timing::of(&project);
        let clip = ClipTime::of(1_920, 3_840, false, &time);
        // 72 000 frames before it (1.5 s): half a second at 60 back to 960, then a second at
        // 120: tick 0.
        assert!((clip.tick_at(-48_000.0) + 960.0).abs() < 1e-6);
        assert!((clip.tick_at(-72_000.0) + 1_920.0).abs() < 1e-6);
        assert!((clip.frame_at(-1_920.0) + 72_000.0).abs() < 1e-6);
        // The clip's own pieces, for drawing, are as before.
        assert_eq!(clip.pieces(), &[(0.0, 0.0, 50.0)]);
    }
}
