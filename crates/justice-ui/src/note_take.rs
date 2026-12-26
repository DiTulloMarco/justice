//! Recording played notes: while a take runs, what the computer keyboard and MIDI keyboards
//! play on an armed instrument track is kept, and at its end goes into the track's clips.
//! Nothing already there is replaced: notes over a clip join it, the rest get clips of
//! their own, so recording over a loop builds a part up pass by pass.

use crate::app::Workspace;
use gpui::Context;
use justice_core::{
    Clip, ClipId, Coalesce, MidiClip, Note, NoteId, Track, TrackId, TrackKind, arrange,
};
use justice_i18n::{msg, tr, tr_plural};
use std::{sync::Arc, time::Instant};

/// A note played this shortly before the loop comes round and held into it was meant for
/// its first beat, seconds.
const EARLY: f64 = 0.06;
/// The undo step of recorded notes; audio recorded with them joins it.
pub(crate) const RECORD_NOTES: &str = msg("Record Notes");
/// Buffers between a block's rendering and its sound. The callback runs outside the sound
/// server's own thread, so its block leaves in the next cycle and is heard in the one after:
/// measured on PipeWire, the same at 64, 512 and 2048 frames.
const DEVICE_BUFFERS: f64 = 2.0;
/// The shortest note recorded, ticks.
const SHORTEST: u64 = 10;

/// Played notes being recorded.
pub(crate) struct NoteTake {
    /// The armed instrument tracks.
    pub tracks: Vec<TrackId>,
    notes: Vec<Played>,
    /// When it began, and where the playhead was.
    begun: Instant,
    pub start: f64,
    /// The loop it goes round, ticks; `None` plays straight on.
    pub looped: Option<(f64, f64)>,
    pub punch: Option<(u64, u64)>,
}

/// A key pressed during the take.
#[derive(Clone, Copy, Debug)]
struct Played {
    track: TrackId,
    pitch: u8,
    velocity: u8,
    /// Where in the song it was heard, ticks.
    start: f64,
    at: Instant,
    /// Seconds held; `None` while it is down.
    held: Option<f64>,
}

/// A recorded note, in the song's ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Recorded {
    pitch: u8,
    velocity: u8,
    start: u64,
    length: u64,
}

/// Where in the song a key was pressed: `lag` ticks behind the playhead at that moment, for
/// what is heard left the engine that much earlier.
/// `ran` is how far the take has played on from `start`, in ticks.
fn heard(playhead: f64, lag: f64, start: f64, ran: f64, looped: Option<(f64, f64)>) -> f64 {
    let tick = playhead - lag;
    match looped {
        // Counted on past the loop's end: round again.
        Some((from, to)) if start < to && tick >= to => from + (tick - from) % (to - from),
        // The playhead is round again, and the key belongs to the end of the last pass.
        Some((from, to)) if tick < from && start + ran >= to => tick + (to - from),
        _ => tick.max(start.min(playhead)),
    }
}

/// What a played note is as recorded: nothing outside the punch range, no longer than the
/// loop, and on the loop's first beat when it was meant for it. `length` is the ticks it was
/// held for and `early` the ticks of [`EARLY`] before the loop's end.
fn recorded(
    note: &Played,
    length: f64,
    early: f64,
    looped: Option<(f64, f64)>,
    punch: Option<(u64, u64)>,
) -> Option<Recorded> {
    let mut start = note.start;
    let mut length = length;
    if let Some((from, to)) = looped {
        let left = to - start;
        if left <= early && length > left {
            length -= left;
            start = from;
        }
        length = length.min(to - from);
    }
    let start = start.max(0.0).round() as u64;
    let mut length = (length.round() as u64).max(SHORTEST);
    if let Some((from, to)) = punch {
        if !(from..to).contains(&start) {
            return None;
        }
        length = length.min(to - start);
    }
    Some(Recorded {
        pitch: note.pitch,
        velocity: note.velocity,
        start,
        length,
    })
}

/// `track` with `notes` in it: each in the clip that plays where it starts, the others in
/// new clips of whole bars (or `span`, the loop) in the gaps between.
fn with_notes(
    track: &Track,
    notes: &[Recorded],
    map: &justice_core::TempoMap,
    span: Option<(u64, u64)>,
    mut alloc: impl FnMut() -> u64,
) -> Track {
    let mut track = track.clone();
    let mut notes = notes.to_vec();
    notes.sort_by_key(|note| (note.start, note.pitch));
    for note in notes {
        let at = track
            .clips
            .iter()
            .position(|clip| (clip.start_tick()..clip.end_tick()).contains(&note.start));
        let index = match at {
            Some(index) => index,
            None => {
                // The gap it is in, and as much of it as its bars (or the loop) take.
                let after = track
                    .clips
                    .iter()
                    .map(Clip::end_tick)
                    .filter(|end| *end <= note.start)
                    .max()
                    .unwrap_or(0);
                let before = track
                    .clips
                    .iter()
                    .map(Clip::start_tick)
                    .filter(|start| *start > note.start)
                    .min()
                    .unwrap_or(u64::MAX);
                let bars = (
                    map.bar_floor(note.start),
                    map.bar_ceil(note.start + note.length),
                );
                let (from, to) = span
                    .filter(|(from, to)| (*from..*to).contains(&note.start))
                    .unwrap_or(bars);
                let (from, to) = (from.max(after), to.min(before));
                // Bars recorded one after another are one clip.
                let grown = track.clips.iter().position(|clip| {
                    span.is_none()
                        && clip.end_tick() == from
                        && matches!(clip, Clip::Midi(midi) if midi.id.get() == u64::MAX)
                });
                match grown {
                    Some(index) => {
                        if let Clip::Midi(midi) = &mut track.clips[index] {
                            midi.length_ticks = to - midi.start_tick;
                        }
                        index
                    }
                    None => {
                        track.clips.push(Clip::Midi(MidiClip::new(
                            ClipId::new(u64::MAX),
                            track.name.clone(),
                            from,
                            to - from,
                        )));
                        track.clips.len() - 1
                    }
                }
            }
        };
        // A new clip holds its notes whole, to the bar line after each; a clip that was
        // there keeps its length.
        let (from, end) = (
            track.clips[index].start_tick(),
            track.clips[index].end_tick(),
        );
        let next = track
            .clips
            .iter()
            .map(Clip::start_tick)
            .filter(|start| *start > from)
            .min()
            .unwrap_or(u64::MAX);
        if let Clip::Midi(midi) = &mut track.clips[index]
            && midi.id.get() == u64::MAX
            && span.is_none()
        {
            let needs = map.bar_ceil(note.start + note.length);
            midi.length_ticks = end.max(needs.min(next)) - from;
        }
        if let Clip::Midi(midi) = &mut track.clips[index] {
            let mut added = Note::new(
                NoteId::new(alloc()),
                note.pitch,
                note.velocity,
                note.start - midi.start_tick,
                note.length,
            );
            added.muted = false;
            Arc::make_mut(&mut midi.notes).push(added);
        }
    }
    for clip in &mut track.clips {
        if let Clip::Midi(midi) = clip
            && midi.id.get() == u64::MAX
        {
            midi.id = ClipId::new(alloc());
        }
    }
    track
        .clips
        .sort_by_key(|clip| (clip.start_tick(), clip.id()));
    track
}

impl Workspace {
    /// The instrument tracks armed for recording.
    pub(crate) fn armed_for_notes(&self) -> Vec<TrackId> {
        self.project
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Instrument && track.armed)
            .map(|track| track.id)
            .collect()
    }

    /// Starts recording what is played on `tracks`. The keyboards play the selected track:
    /// when that is not one of them, the first is selected. `start` is where the take
    /// begins to play.
    pub(crate) fn begin_note_take(
        &mut self,
        tracks: Vec<TrackId>,
        start: f64,
        cx: &mut Context<'_, Self>,
    ) {
        let position = |id: &TrackId| self.project.tracks.iter().position(|track| track.id == *id);
        let indices: Vec<usize> = tracks.iter().filter_map(position).collect();
        if let Some(&first) = indices.first()
            && !self
                .selected_track
                .is_some_and(|index| indices.contains(&index))
        {
            self.select_to_play(first, cx);
        }
        let looped = self
            .transport
            .loop_range
            .filter(|_| self.looping && self.loop_takes);
        self.transport.play_straight(looped.is_none());
        self.note_take = Some(NoteTake {
            tracks,
            notes: Vec::new(),
            begun: Instant::now(),
            start,
            looped,
            punch: self.project.punch,
        });
    }

    /// A key that moved at `at` on a track (velocity 0: up), for the take, if one records it.
    pub(crate) fn record_key(&mut self, track: usize, pitch: u8, velocity: u8, at: Instant) {
        if self.note_take.is_none() {
            return;
        }
        let map = Arc::clone(self.transport.map());
        let playing = self.transport.is_playing();
        // Exactly, at the moment of the press: the playhead on screen may be off by most of a
        // buffer, for a whole take.
        let playhead = self
            .transport
            .audio()
            .and_then(|audio| audio.engine.playhead_at(at))
            .unwrap_or_else(|| map.advance(self.transport.position(), -at.elapsed().as_secs_f64()));
        // The playhead is what the engine renders; it is heard after the plug-ins' and the
        // limiter's delay and the device's buffers.
        let output = self.transport.audio().map_or(0.0, |audio| {
            (audio.engine.telemetry().output_delay() as f64
                + DEVICE_BUFFERS * f64::from(audio.stream.config.buffer_frames))
                / f64::from(audio.stream.config.sample_rate.get())
        });
        let Some(id) = self.project.tracks.get(track).map(|track| track.id) else {
            return;
        };
        let Some(take) = self.note_take.as_mut() else {
            return;
        };
        // The key was down already: it ends here.
        for note in take
            .notes
            .iter_mut()
            .filter(|note| note.held.is_none() && note.track == id && note.pitch == pitch)
        {
            note.held = Some(at.saturating_duration_since(note.at).as_secs_f64());
        }
        if velocity == 0 || !playing || !take.tracks.contains(&id) {
            return;
        }
        let lag = playhead - map.advance(playhead, -output);
        let ran = map.advance(
            take.start,
            at.saturating_duration_since(take.begun).as_secs_f64(),
        ) - take.start;
        take.notes.push(Played {
            track: id,
            pitch,
            velocity: velocity.min(127),
            start: heard(playhead, lag, take.start, ran, take.looped),
            at,
            held: None,
        });
    }

    /// Ends the take: its notes go into their tracks' clips, as one undo step. Returns
    /// whether there were any.
    pub(crate) fn end_note_take(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(take) = self.note_take.take() else {
            return false;
        };
        self.transport.play_straight(false);
        let now = Instant::now();
        let map = Arc::clone(self.transport.map());
        let whole = |(from, to): (f64, f64)| (from.round() as u64, to.round() as u64);
        let span = take.looped.map(whole);
        let mut tracks = self.project.tracks.clone();
        let total = |track: &Track| -> usize {
            let notes = track.clips.iter().filter_map(Clip::notes);
            notes.map(|notes| notes.len()).sum()
        };
        let (mut count, mut lost) = (0, 0);
        for id in &take.tracks {
            let notes: Vec<Recorded> = take
                .notes
                .iter()
                .filter(|note| note.track == *id)
                .filter_map(|note| {
                    let held = note
                        .held
                        .unwrap_or_else(|| now.saturating_duration_since(note.at).as_secs_f64());
                    let length = map.advance(note.start, held) - note.start;
                    let early = take
                        .looped
                        .map_or(0.0, |(_, to)| to - map.advance(to, -EARLY));
                    recorded(note, length, early, take.looped, take.punch)
                })
                .collect();
            let Some(index) = tracks.iter().position(|track| track.id == *id) else {
                continue;
            };
            if notes.is_empty() {
                continue;
            }
            let with = with_notes(&tracks[index], &notes, &map, span, || self.alloc_id());
            let placed = total(&with) - total(&tracks[index]);
            count += placed;
            lost += notes.len() - placed;
            tracks[index] = Arc::new(with);
        }
        if lost > 0 {
            self.notify_user(
                tr_plural!(
                    "{n} note played over an audio clip was left out.",
                    "{n} notes played over an audio clip were left out.",
                    lost
                ),
                cx,
            );
        } else if count == 0 {
            self.notify_user(
                tr(
                    "No notes were recorded: play the armed track with a MIDI keyboard, or turn \
                     the computer keyboard on (Ctrl+M).",
                ),
                cx,
            );
        }
        if count > 0 {
            arrange::returns_last(&mut tracks);
            let before = self.project.tracks.clone();
            // As an audio take's: the clips that got the notes are selected, so Delete takes
            // them and not the track; unless a time range has the keys. A clip that was there
            // before is not: Delete would take its older notes too.
            if self.set_tracks(tracks, RECORD_NOTES, Coalesce::No, cx) && !self.range_active {
                self.clips.selection = Arc::new(new_clips(&before, &self.project.tracks).collect());
            }
        }
        cx.notify();
        count > 0
    }
}

/// The clips of `after` that are not in `before`.
fn new_clips<'a>(
    before: &'a [Arc<Track>],
    after: &'a [Arc<Track>],
) -> impl Iterator<Item = justice_core::ClipId> + 'a {
    after.iter().flat_map(move |track| {
        let old = before.iter().find(|old| old.id == track.id);
        track
            .clips
            .iter()
            .map(Clip::id)
            .filter(move |id| !old.is_some_and(|old| old.clips.iter().any(|clip| clip.id() == *id)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_selects_only_the_clips_it_made() {
        let clip = |id, start| {
            let id = justice_core::ClipId::new(id);
            Clip::Midi(justice_core::MidiClip::new(id, "Notes", start, 3840))
        };
        let mut track = Track::new(TrackId::new(1), "Lead", TrackKind::Instrument);
        track.clips = vec![clip(2, 0), clip(3, 3840)];
        let before = vec![Arc::new(track.clone())];
        if let Clip::Midi(midi) = &mut track.clips[1] {
            midi.name = "Changed".into();
        }
        track.clips.push(clip(4, 7680));
        let after = vec![Arc::new(track)];
        let ids: Vec<_> = new_clips(&before, &after).collect();
        assert_eq!(ids, [justice_core::ClipId::new(4)]);
        assert_eq!(new_clips(&after, &after).count(), 0);
    }

    fn note(start: u64, length: u64, pitch: u8) -> Recorded {
        Recorded {
            pitch,
            velocity: 100,
            start,
            length,
        }
    }

    fn played(start: f64) -> Played {
        Played {
            track: TrackId::new(1),
            pitch: 60,
            velocity: 100,
            start,
            at: Instant::now(),
            held: None,
        }
    }

    fn spans(track: &Track) -> Vec<(u64, u64, usize)> {
        track
            .clips
            .iter()
            .map(|clip| {
                let notes = clip.notes().map_or(0, |notes| notes.len());
                (clip.start_tick(), clip.end_tick(), notes)
            })
            .collect()
    }

    fn empty_track() -> Track {
        let project = justice_core::demo_project(
            "Notes",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let mut track = project.tracks[0].as_ref().clone();
        track.clips.clear();
        track
    }

    fn four_four() -> justice_core::TempoMap {
        justice_core::TempoMap::from_changes(&[], &[])
    }

    #[test]
    fn a_take_in_a_bar_of_another_signature_gets_that_bar() {
        // 4/4, then 3/4 from bar 2 (tick 7680): a note in bar 3 gets 7680..10560.
        let map = justice_core::TempoMap::from_changes(
            &[],
            &[
                (
                    0,
                    justice_core::TimeSignature::new(4, 4).expect("signature"),
                ),
                (
                    2,
                    justice_core::TimeSignature::new(3, 4).expect("signature"),
                ),
            ],
        );
        let notes = [Recorded {
            pitch: 60,
            velocity: 100,
            start: 8_000,
            length: 200,
        }];
        let track = with_notes(&empty_track(), &notes, &map, None, || 1_500);
        assert_eq!(
            (track.clips[0].start_tick(), track.clips[0].end_tick()),
            (7_680, 10_560)
        );
    }

    #[test]
    fn a_key_lands_where_it_was_heard() {
        // Straight on: the lag back from the playhead, never before the take's start.
        assert_eq!(heard(1_000.0, 40.0, 0.0, 1_000.0, None), 960.0);
        assert_eq!(heard(20.0, 40.0, 0.0, 20.0, None), 0.0);
        // Round the loop: the end of the last pass, but not on the first one.
        let looped = Some((960.0, 1_920.0));
        assert_eq!(heard(970.0, 40.0, 960.0, 970.0, looped), 1_890.0);
        assert_eq!(heard(970.0, 40.0, 960.0, 10.0, looped), 960.0);
        assert_eq!(heard(1_990.0, 40.0, 960.0, 1_030.0, looped), 990.0);
    }

    #[test]
    fn loops_and_punches_shape_what_is_kept() {
        let looped = Some((0.0, 1_920.0));
        // 20 ms early and held over: the first beat. Let go before it: where it was.
        let early = recorded(&played(1_900.0), 500.0, 60.0, looped, None).expect("note");
        assert_eq!((early.start, early.length), (0, 480));
        let short = recorded(&played(1_900.0), 15.0, 60.0, looped, None).expect("note");
        assert_eq!((short.start, short.length), (1_900, 15));
        // Held for rounds: one round.
        let long = recorded(&played(0.0), 9_000.0, 60.0, looped, None).expect("note");
        assert_eq!(long.length, 1_920);
        let punch = Some((100, 300));
        assert!(recorded(&played(50.0), 100.0, 60.0, None, punch).is_none());
        let cut = recorded(&played(250.0), 500.0, 60.0, None, punch).expect("note");
        assert_eq!(cut.length, 50);
    }

    #[test]
    fn notes_join_clips_and_fill_the_gaps_in_whole_bars() {
        let mut next = 1_000;
        let mut alloc = || {
            next += 1;
            next
        };
        // An empty track: one clip over the bars played, the empty lead-in left out.
        let notes = [note(4_000, 200, 60), note(7_700, 200, 62)];
        let track = with_notes(&empty_track(), &notes, &four_four(), None, &mut alloc);
        assert_eq!(spans(&track), [(3_840, 11_520, 2)]);
        // A long note after a short one in the same bar is not cut at the bar line.
        let held = [note(100, 100, 60), note(1_639, 3_867, 62)];
        let whole = with_notes(&empty_track(), &held, &four_four(), None, &mut alloc);
        assert_eq!(spans(&whole), [(0, 7_680, 2)]);
        // Again over it, and past its end: the clip keeps its length.
        let more = [note(5_000, 100, 64), note(12_000, 100, 65)];
        let track = with_notes(&track, &more, &four_four(), None, &mut alloc);
        assert_eq!(spans(&track), [(3_840, 11_520, 3), (11_520, 15_360, 1)]);
        // Over a loop, the clip is the loop.
        let track = with_notes(
            &empty_track(),
            &[note(2_000, 100, 60)],
            &four_four(),
            Some((1_920, 9_600)),
            &mut alloc,
        );
        assert_eq!(spans(&track), [(1_920, 9_600, 1)]);
        let mut ids: Vec<u64> = track.clips.iter().map(|clip| clip.id().get()).collect();
        ids.dedup();
        assert!(ids.iter().all(|id| *id > 1_000 && *id < 2_000));
    }
}
