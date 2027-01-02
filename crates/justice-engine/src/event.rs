//! Sample-accurate note events and the offline scheduler.

use justice_core::{Clip, NoteId, Project};

/// A scheduled event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// Start a note.
    NoteOn {
        /// Note identifier, used to match the note-off.
        note_id: NoteId,
        /// MIDI pitch.
        pitch: u8,
        /// MIDI velocity.
        velocity: u8,
    },
    /// Release a note.
    NoteOff {
        /// Note identifier.
        note_id: NoteId,
        /// MIDI pitch.
        pitch: u8,
    },
}

/// An event placed on the absolute frame timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledEvent {
    /// Absolute frame position.
    pub frame: u64,
    /// Where it lies on the grid, before swing ([`justice_core::Swing`]) and the note's own
    /// offset: the same as `frame` without either. A loop plays what lies inside it on the
    /// grid.
    pub grid: u64,
    /// Index of the track in the project.
    pub track_index: usize,
    /// How likely its note sounds on a pass, percent, and its clip's seed for that
    /// ([`ScheduledEvent::sounds`]).
    pub chance: u8,
    /// See `chance`.
    pub seed: u64,
    /// Event payload.
    pub kind: EventKind,
}

impl ScheduledEvent {
    /// Whether its note sounds on `pass`: 0 in an export and the first time round a loop.
    #[must_use]
    pub const fn sounds(self, pass: u64) -> bool {
        justice_core::notes::steps::sounds(self.seed, self.note_id().get(), self.chance, pass)
    }

    /// Returns the note identifier.
    #[must_use]
    pub const fn note_id(self) -> NoteId {
        match self.kind {
            EventKind::NoteOn { note_id, .. } | EventKind::NoteOff { note_id, .. } => note_id,
        }
    }
}

fn kind_order(kind: EventKind) -> u8 {
    match kind {
        EventKind::NoteOff { .. } => 0,
        EventKind::NoteOn { .. } => 1,
    }
}

/// Builds and sorts the complete event list for an offline render.
///
/// Events at the same frame are ordered note-off before note-on, so a retrigger at the same
/// position releases the old voice first.
#[must_use]
pub fn build_events(project: &Project, total_frames: u64) -> Vec<ScheduledEvent> {
    let mut events = Vec::with_capacity(project.note_count().saturating_mul(2));
    let map = project.tempo_map();
    let rate = project.sample_rate;

    for (track_index, track) in project.tracks.iter().enumerate() {
        for clip in &track.clips {
            let Clip::Midi(clip) = clip else {
                continue;
            };
            if clip.muted {
                continue;
            }
            // Offsets from the clip's start, as they always rounded with one tempo.
            let clip_start = map.tick_to_frame(clip.start_tick, rate);
            let frame_of = |tick: u64| {
                clip_start.saturating_add(map.frames_after(clip.start_tick, tick, rate))
            };
            // Swing moves a note within its pair of steps, but never past the clip's end.
            let swing = clip.swing;
            let last = clip.length_ticks.saturating_sub(1);

            for note in clip.notes.iter() {
                // A clip plays what lies inside its length: shortening it hides the rest, and
                // a note that crosses its end stops there.
                if note.muted || note.start_tick >= clip.length_ticks {
                    continue;
                }
                // A plain note is one hit where it sits; a ratchet is several, and an offset
                // moves them off the grid.
                let mut first = None;
                for hit in justice_core::notes::steps::hits_of(note) {
                    let first = *first.get_or_insert(hit.start_tick);
                    // Nudged past the clip's end, the note still plays; what a ratchet has
                    // left there does not.
                    let at = if hit.start_tick == first {
                        hit.start_tick.min(last)
                    } else {
                        hit.start_tick
                    };
                    if at >= clip.length_ticks {
                        break;
                    }
                    let duration = hit.duration_ticks.min(clip.length_ticks - at);
                    let straight = frame_of(at);
                    let straight_end = straight.saturating_add(map.frames_after(
                        clip.start_tick + at,
                        duration,
                        rate,
                    ));
                    // Its place on the grid: where it would be without the offset.
                    let grid = frame_of(note.start_tick + (hit.start_tick - first));
                    let (start, end) = if swing.is_straight() {
                        (straight, straight_end)
                    } else {
                        let on = swing.at(at).min(last);
                        let off = swing.at(at + duration).min(clip.length_ticks).max(on + 1);
                        (frame_of(on), frame_of(off))
                    };
                    if start >= total_frames {
                        continue;
                    }

                    events.push(ScheduledEvent {
                        frame: start,
                        grid,
                        track_index,
                        chance: note.chance,
                        seed: clip.id.get(),
                        kind: EventKind::NoteOn {
                            note_id: note.id,
                            pitch: note.pitch,
                            velocity: hit.velocity,
                        },
                    });

                    if end < total_frames {
                        events.push(ScheduledEvent {
                            frame: end,
                            grid: straight_end,
                            track_index,
                            chance: note.chance,
                            seed: clip.id.get(),
                            kind: EventKind::NoteOff {
                                note_id: note.id,
                                pitch: note.pitch,
                            },
                        });
                    }
                }
            }
        }
    }

    events.sort_by(|a, b| {
        (a.frame, kind_order(a.kind), a.track_index, a.note_id()).cmp(&(
            b.frame,
            kind_order(b.kind),
            b.track_index,
            b.note_id(),
        ))
    });

    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo, demo_project};

    #[test]
    fn demo_events_are_sorted_and_paired() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        let total = 48_000 * 20;
        let events = build_events(&project, total);
        assert!(!events.is_empty());

        for pair in events.windows(2) {
            let a = (pair[0].frame, kind_order(pair[0].kind));
            let b = (pair[1].frame, kind_order(pair[1].kind));
            assert!(a <= b, "events are not sorted: {pair:?}");
        }

        let note_ons = events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::NoteOn { .. }))
            .count();
        let note_offs = events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::NoteOff { .. }))
            .count();
        assert!(note_ons > 0);
        assert!(note_offs > 0);
    }

    #[test]
    fn events_beyond_the_render_are_dropped() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        let events = build_events(&project, 0);
        assert!(events.is_empty());
    }

    #[test]
    fn a_muted_clip_plays_nothing() {
        let mut project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.tracks.truncate(1);
        let before = build_events(&project, 48_000 * 60).len();
        assert!(before > 0);
        let track = std::sync::Arc::make_mut(&mut project.tracks[0]);
        for clip in &mut track.clips {
            clip.set_muted(true);
        }
        assert!(build_events(&project, 48_000 * 60).is_empty());
    }

    #[test]
    fn a_clip_plays_only_what_lies_inside_its_length() {
        let mut project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let track = std::sync::Arc::make_mut(&mut project.tracks[0]);
        track.clips.truncate(1);
        let justice_core::Clip::Midi(clip) = &mut track.clips[0] else {
            panic!("the lead's clip is MIDI");
        };
        // Half a beat: the first note (0, a sixteenth long at most) stays, the rest go.
        clip.length_ticks = 480;
        let notes: Vec<_> = clip
            .notes
            .iter()
            .filter(|note| note.start_tick < 480)
            .collect();
        let crossing = notes
            .iter()
            .any(|note| note.start_tick + note.duration_ticks > 480);
        let expected = notes.len();
        project.tracks.truncate(1);
        let events = build_events(&project, 48_000 * 60);
        let ons = events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::NoteOn { .. }))
            .count();
        assert_eq!(ons, expected);
        // At 120 BPM half a beat is 12 000 frames: nothing ends after the clip.
        assert!(
            events.iter().all(|event| event.frame <= 12_000),
            "crossing: {crossing}"
        );
    }

    fn swung_project(amount: f32, length: u64) -> Project {
        use justice_core::{Clip, ClipId, MidiClip, Note, Swing, Track, TrackId, TrackKind};
        let mut project = Project::new(
            "Swing",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(1), "Drums", TrackKind::Instrument);
        let mut clip = MidiClip::new(ClipId::new(2), "Beat", 0, length);
        clip.swing = Swing {
            amount,
            ..Swing::default()
        };
        // A hit on every sixteenth of the clip.
        let notes = std::sync::Arc::make_mut(&mut clip.notes);
        for step in 0..length.div_ceil(240) {
            notes.push(Note::new(NoteId::new(10 + step), 36, 100, step * 240, 240));
        }
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(std::sync::Arc::new(track));
        project
    }

    fn note_ons(events: &[ScheduledEvent]) -> Vec<(u64, u64)> {
        events
            .iter()
            .filter(|event| matches!(event.kind, EventKind::NoteOn { .. }))
            .map(|event| (event.frame, event.grid))
            .collect()
    }

    #[test]
    fn swing_plays_the_off_steps_late_and_keeps_the_grid() {
        // 120 bpm: a sixteenth is 6000 frames.
        let straight = note_ons(&build_events(&swung_project(0.0, 3_840), u64::MAX));
        assert!(straight.iter().all(|(frame, grid)| frame == grid));
        let swung = note_ons(&build_events(&swung_project(0.5, 3_840), u64::MAX));
        assert_eq!(swung.len(), 16);
        for (step, (frame, grid)) in swung.iter().enumerate() {
            assert_eq!(*grid, step as u64 * 6_000);
            let late = if step % 2 == 1 { 3_000 } else { 0 };
            assert_eq!(*frame, grid + late, "step {step}");
        }
    }

    #[test]
    fn ratchets_and_offsets_play_their_hits_inside_the_clip() {
        let mut project = swung_project(0.0, 960);
        {
            let track = std::sync::Arc::make_mut(&mut project.tracks[0]);
            let justice_core::Clip::Midi(clip) = &mut track.clips[0] else {
                panic!("a MIDI clip");
            };
            let notes = std::sync::Arc::make_mut(&mut clip.notes);
            notes[1].ratchet = 2;
            notes[2].offset = -24;
            notes[3].offset = 240;
        }
        // 25 frames a tick.
        assert_eq!(
            note_ons(&build_events(&project, u64::MAX)),
            vec![
                (0, 0),
                (6_000, 6_000),
                (9_000, 9_000),
                (11_400, 12_000),
                (959 * 25, 18_000),
            ]
        );
    }

    #[test]
    fn swing_loses_no_note_at_the_clip_end_and_ends_none_before_it_starts() {
        // A clip ending half way through an off-step: its last hit stays inside.
        let project = swung_project(0.75, 3_840 - 120);
        let events = build_events(&project, u64::MAX);
        let ons = note_ons(&events);
        assert_eq!(ons.len(), 16);
        let end = justice_core::ticks_to_frames(3_840 - 120, project.sample_rate, project.tempo);
        assert!(ons.iter().all(|(frame, _)| *frame < end));
        for on in events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::NoteOn { .. }))
        {
            let off = events
                .iter()
                .find(|e| {
                    matches!(e.kind, EventKind::NoteOff { .. }) && e.note_id() == on.note_id()
                })
                .expect("its note-off");
            assert!(off.frame > on.frame && off.frame <= end);
        }
    }

    #[test]
    fn a_note_after_a_tempo_change_lands_at_the_new_tempo() {
        let mut project = swung_project(0.0, 7_680);
        project.tempo_changes = vec![justice_core::TempoChange {
            tick: 3_840,
            tempo: Tempo::new(60.0).expect("tempo"),
        }];
        let ons = note_ons(&build_events(&project, u64::MAX));
        // Sixteenths: 6 000 frames at 120, then 12 000 at 60, from 96 000.
        assert_eq!(ons[15].0, 90_000);
        assert_eq!(ons[16].0, 96_000);
        assert_eq!(ons[17].0, 108_000);
        assert_eq!(ons[20].0, 144_000);
    }
}
