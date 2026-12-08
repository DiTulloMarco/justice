//! Sample-accurate note events and the offline scheduler.

use justice_core::{Clip, NoteId, Project, ticks_to_frames};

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
    /// Index of the track in the project.
    pub track_index: usize,
    /// Event payload.
    pub kind: EventKind,
}

impl ScheduledEvent {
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

    for (track_index, track) in project.tracks.iter().enumerate() {
        for clip in &track.clips {
            let Clip::Midi(clip) = clip else {
                continue;
            };
            let clip_start = ticks_to_frames(clip.start_tick, project.sample_rate, project.tempo);

            for note in clip.notes.iter() {
                let start = clip_start.saturating_add(ticks_to_frames(
                    note.start_tick,
                    project.sample_rate,
                    project.tempo,
                ));
                if start >= total_frames {
                    continue;
                }

                let end = start.saturating_add(ticks_to_frames(
                    note.duration_ticks,
                    project.sample_rate,
                    project.tempo,
                ));

                events.push(ScheduledEvent {
                    frame: start,
                    track_index,
                    kind: EventKind::NoteOn {
                        note_id: note.id,
                        pitch: note.pitch,
                        velocity: note.velocity,
                    },
                });

                if end < total_frames {
                    events.push(ScheduledEvent {
                        frame: end,
                        track_index,
                        kind: EventKind::NoteOff {
                            note_id: note.id,
                            pitch: note.pitch,
                        },
                    });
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
}
