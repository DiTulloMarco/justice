//! Cut, copy and paste of clips and notes (Ctrl+X, Ctrl+C, Ctrl+V), in the pane that has the
//! keys. What was copied is kept in Justice, not on the desktop's clipboard, and stays when
//! the original is changed or deleted.

use crate::app::{Pane, Workspace};
use crate::panels::PanelId;
use gpui::Context;
use justice_core::{Clip, Coalesce, Note, NoteId, Track, TrackId, TrackKind, arrange};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Debug, Default)]
pub(crate) enum Clipboard {
    #[default]
    Empty,
    /// Clips, each with the track it was on; and the tracks as they were, whose automation
    /// goes along.
    Clips(Vec<(TrackId, Clip)>, Vec<Arc<Track>>),
    /// Notes, with their places in the clip they were in.
    Notes(Vec<Note>),
}

/// The track that takes a copied clip: its own, or for clips that all came from one track
/// the selected one, when it plays such clips.
fn lane_for(
    tracks: &[Arc<Track>],
    from: TrackId,
    clip: &Clip,
    selected: Option<usize>,
) -> Option<usize> {
    let takes = |track: &Track| match clip {
        Clip::Midi(_) => track.kind == TrackKind::Instrument,
        Clip::Audio(_) => track.kind == TrackKind::Audio,
    };
    selected
        .filter(|&lane| tracks.get(lane).is_some_and(|track| takes(track)))
        .or_else(|| {
            tracks
                .iter()
                .position(|track| track.id == from && takes(track))
        })
}

/// `notes` with `copied` added so that its first note starts at `at`; and the new notes' ids.
fn paste_notes(
    notes: &[Note],
    copied: &[Note],
    at: u64,
    mut alloc: impl FnMut() -> u64,
) -> (Vec<Note>, BTreeSet<NoteId>) {
    let first = copied.iter().map(|note| note.start_tick).min().unwrap_or(0);
    let mut all = notes.to_vec();
    let mut ids = BTreeSet::new();
    for note in copied {
        let id = NoteId::new(alloc());
        ids.insert(id);
        all.push(Note {
            id,
            start_tick: note.start_tick - first + at,
            ..note.clone()
        });
    }
    all.sort_by_key(|note| (note.start_tick, note.pitch, note.id));
    (all, ids)
}

impl Workspace {
    /// Ctrl+C: the selected notes in the piano roll, else the selected clips.
    pub(crate) fn copy_selected(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.pane == Pane::Panel(PanelId::PianoRoll) {
            if !self.has_selected_notes() {
                return false;
            }
            let Some((_, clip)) = self.piano_clip() else {
                return false;
            };
            let selected = &self.piano.selection;
            let notes = clip.notes.iter().filter(|note| selected.contains(&note.id));
            self.clipboard = Clipboard::Notes(notes.cloned().collect());
            return true;
        }
        if self.pane != Pane::Arrangement || self.clips.selection.is_empty() {
            return false;
        }
        let clips: Vec<(TrackId, Clip)> = self
            .project
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter().map(|clip| (track.id, clip)))
            .filter(|(_, clip)| self.clips.selection.contains(&clip.id()))
            .map(|(track, clip)| (track, clip.clone()))
            .collect();
        let count = clips.len();
        self.clipboard = Clipboard::Clips(clips, self.project.tracks.clone());
        self.notify_user(
            tr_plural!(
                "{n} clip copied: Ctrl+V pastes it at the playhead.",
                "{n} clips copied: Ctrl+V pastes them at the playhead.",
                count
            ),
            cx,
        );
        true
    }

    /// Ctrl+X: copies, then deletes, as one undo step.
    pub(crate) fn cut_selected(&mut self, cx: &mut Context<'_, Self>) {
        if self.copy_selected(cx) {
            match self.clipboard {
                Clipboard::Notes(_) => self.delete_selected_notes(cx),
                Clipboard::Clips(..) => self.delete_selected_clips(cx),
                Clipboard::Empty => {}
            }
        }
    }

    /// Ctrl+V: clips at the playhead, notes in the clip open in the piano roll. What was
    /// pasted is selected, and a stopped playhead moves to its end, so pasting again puts
    /// the next copy after it.
    pub(crate) fn paste(&mut self, cx: &mut Context<'_, Self>) {
        match (self.clipboard.clone(), self.pane) {
            (Clipboard::Notes(copied), Pane::Panel(PanelId::PianoRoll)) => {
                self.paste_notes(&copied, cx);
            }
            (Clipboard::Clips(copied, tracks), Pane::Arrangement) => {
                self.paste_clips(copied, &tracks, cx);
            }
            (Clipboard::Notes(_), Pane::Arrangement) => {
                self.notify_user(tr("Notes are copied: paste them in the piano roll."), cx);
            }
            (Clipboard::Clips(..), Pane::Panel(PanelId::PianoRoll)) => {
                self.notify_user(tr("Clips are copied: paste them in the arrangement."), cx);
            }
            (Clipboard::Empty, _) => {}
            (Clipboard::Clips(..), _) => {
                self.notify_user(
                    tr("Click in the arrangement first, then paste the clips."),
                    cx,
                );
            }
            (Clipboard::Notes(_), _) => {
                self.notify_user(
                    tr("Click in the piano roll first, then paste the notes."),
                    cx,
                );
            }
        }
    }

    fn paste_clips(
        &mut self,
        copied: Vec<(TrackId, Clip)>,
        copied_from: &[Arc<Track>],
        cx: &mut Context<'_, Self>,
    ) {
        let Some(first) = copied.iter().map(|(_, clip)| clip.start_tick()).min() else {
            return;
        };
        let at = self.snap_tick(self.transport.position(), false) as u64;
        let one_track = copied.iter().all(|(track, _)| *track == copied[0].0);
        let selected = self.selected_track.filter(|_| one_track);
        let mut tracks = self.project.tracks.clone();
        let time = justice_core::Timing::of(&self.project);
        let (mut pasted, mut left_out, mut end) = (BTreeSet::new(), 0, at);
        let mut pairs = Vec::new();
        for (from, clip) in &copied {
            let Some(lane) = lane_for(&tracks, *from, clip, selected) else {
                left_out += 1;
                continue;
            };
            let original = clip.id();
            let mut clip = arrange::copy_clip(clip, || self.alloc_id());
            pairs.push((original, clip.id()));
            let start = clip.start_tick() - first + at;
            match &mut clip {
                Clip::Midi(midi) => midi.start_tick = start,
                Clip::Audio(audio) => {
                    // Under another tempo here: stretched, or the ticks its seconds take.
                    let from = audio.start_tick;
                    audio.start_tick = start;
                    audio.retime(from, &time, &time);
                }
            }
            pasted.insert(clip.id());
            end = end.max(clip.end_tick());
            tracks = arrange::add_clip(&tracks, lane, clip);
        }
        if left_out > 0 {
            self.notify_user(
                tr_format!(
                    "{count} not pasted: the track is gone, or plays other clips.",
                    count = left_out
                ),
                cx,
            );
        }
        if pasted.is_empty() {
            return;
        }
        let after = self.clear_under(&tracks, &pasted);
        let after = self.carry_automation(copied_from, after, &pairs, true);
        if self.set_tracks(after, msg("Paste Clips"), Coalesce::No, cx) {
            self.clips.selection = Arc::new(pasted);
            if !self.transport.is_playing() {
                self.locate(end as f64, cx);
            }
        }
    }

    fn paste_notes(&mut self, copied: &[Note], cx: &mut Context<'_, Self>) {
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let (start, length, notes) = (clip.start_tick, clip.length_ticks, clip.notes.clone());
        let Some(first) = copied.iter().map(|note| note.start_tick).min() else {
            return;
        };
        let step = self.piano_step().max(1);
        let playhead = self.transport.position().max(0.0) as u64;
        // At the playhead when it is in this clip, else where the notes were in theirs.
        let inside = (start..start + length).contains(&playhead);
        let at = if inside {
            (playhead - start + step / 2) / step * step
        } else {
            first
        };
        let (after, ids) = paste_notes(&notes, copied, at, || self.alloc_id());
        let end = after
            .iter()
            .filter(|note| ids.contains(&note.id))
            .map(|note| note.start_tick + note.duration_ticks)
            .max()
            .unwrap_or(at);
        // Selected first: of two notes exactly on top of each other the selected one stays.
        self.piano.selection = Arc::new(ids);
        if self.set_piano_notes(after, msg("Paste Notes"), Coalesce::No, cx)
            && inside
            && !self.transport.is_playing()
        {
            self.locate((start + end.div_ceil(step) * step) as f64, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{ClipId, MidiClip};

    #[test]
    fn notes_paste_from_their_first_one_with_new_ids() {
        let note = |id, pitch, start| Note::new(NoteId::new(id), pitch, 100, start, 120);
        let copied = [note(1, 60, 480), note(2, 64, 720)];
        let mut next = 10;
        let (after, ids) = paste_notes(&[note(3, 50, 0)], &copied, 960, || {
            next += 1;
            next
        });
        let places: Vec<(u8, u64)> = after.iter().map(|n| (n.pitch, n.start_tick)).collect();
        assert_eq!(places, [(50, 0), (60, 960), (64, 1_200)]);
        assert_eq!(ids, BTreeSet::from([NoteId::new(11), NoteId::new(12)]));
    }

    #[test]
    fn clips_go_to_the_selected_track_that_plays_them_else_home() {
        let track = |id, kind| Arc::new(Track::new(TrackId::new(id), "T", kind));
        let tracks = [
            track(1, TrackKind::Instrument),
            track(2, TrackKind::Audio),
            track(3, TrackKind::Instrument),
        ];
        let clip = Clip::Midi(MidiClip::new(ClipId::new(9), "C", 0, 960));
        let lane = |selected| lane_for(&tracks, TrackId::new(1), &clip, selected);
        assert_eq!(lane(Some(2)), Some(2));
        assert_eq!(lane(Some(1)), Some(0), "an audio track plays no notes");
        assert_eq!(lane(None), Some(0));
        assert_eq!(lane_for(&tracks, TrackId::new(7), &clip, None), None);
    }
}
