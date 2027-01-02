//! Paint mode and scale fold in the piano roll (editing_tools.png part 3).
//!
//! - **Paint** (Alt+4, or its button): a drag over empty grid lays notes one per grid step
//!   along the row it started on, forwards or backwards; one undo step.
//! - **Fold**: with a scale chosen in the top bar, only its rows show, so every row is a
//!   note of the scale. Notes outside it sit on the row of the scale note under them.

use crate::help::Help as _;
use crate::piano_roll::NoteDrag;
use crate::{app::Drag, app::Workspace, theme, theme::Theme};
use gpui::{Context, Div, div, prelude::*, px};
use justice_core::scale::Scale;
use justice_core::{Note, NoteId, notes};
use justice_i18n::{msg, tr, tr_format};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The undo label of a paint drag.
pub(crate) const PAINT_NOTES: &str = msg("Paint Notes");

/// The rows of a folded piano roll: the scale's pitches, the highest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fold {
    /// Pitch of each row, from the top.
    pitches: [u8; 128],
    /// How many rows.
    rows: u8,
    /// Row of each pitch; a pitch outside the scale gets the row of the scale note under it.
    row_of: [u8; 128],
}

impl Fold {
    pub(crate) fn of(scale: Scale) -> Self {
        let mut fold = Self {
            pitches: [0; 128],
            rows: 0,
            row_of: [0; 128],
        };
        for pitch in (0..=127u8).rev() {
            fold.row_of[usize::from(pitch)] = fold.rows;
            if scale.contains(pitch) {
                fold.pitches[usize::from(fold.rows)] = pitch;
                fold.rows += 1;
            }
        }
        // Below the lowest scale note: its row.
        for pitch in 0..=127u8 {
            if fold.row_of[usize::from(pitch)] >= fold.rows {
                fold.row_of[usize::from(pitch)] = fold.rows.saturating_sub(1);
            }
        }
        fold
    }

    /// How many rows.
    pub(crate) fn rows(self) -> u8 {
        self.rows
    }

    /// The row a pitch is drawn on, from the top.
    pub(crate) fn row_of(self, pitch: u8) -> u8 {
        self.row_of[usize::from(pitch.min(127))]
    }

    /// The pitch of a row, clamped to the rows there are.
    pub(crate) fn pitch(self, row: f32) -> u8 {
        let last = f32::from(self.rows.saturating_sub(1));
        self.pitches[row.clamp(0.0, last) as usize]
    }

    /// Whether a pitch has a row of its own.
    pub(crate) fn shows(self, pitch: u8) -> bool {
        self.pitches[usize::from(self.row_of(pitch))] == pitch
    }
}

/// The notes a paint drag lays: from the step at `from` to the step at `to` (either way), one
/// `step` long each, at `pitch`, with the ids of `ids` in order.
pub(crate) fn painted(
    (from, to): (u64, f64),
    step: u64,
    pitch: u8,
    velocity: u8,
    ids: &[NoteId],
) -> Vec<Note> {
    let step = step.max(1);
    let to = (to.max(0.0) as u64) / step * step;
    let (first, last) = (from.min(to), from.max(to));
    (first..=last)
        .step_by(step as usize)
        .zip(ids)
        .map(|(start, &id)| Note::new(id, pitch, velocity, start, step))
        .collect()
}

/// How many notes a paint drag from `from` to `to` lays.
pub(crate) fn painted_count(from: u64, to: f64, step: u64) -> usize {
    let step = step.max(1);
    let to = (to.max(0.0) as u64) / step * step;
    (from.abs_diff(to) / step) as usize + 1
}

impl Workspace {
    /// The open clip's fold, when it is on and a scale is chosen.
    pub(crate) fn piano_fold(&self) -> Option<Fold> {
        self.piano
            .fold
            .then_some(())
            .and(self.project.scale)
            .map(Fold::of)
    }

    /// Paint mode on or off.
    pub(crate) fn toggle_paint(&mut self, cx: &mut Context<'_, Self>) {
        self.piano.paint = !self.piano.paint;
        cx.notify();
    }

    /// Fold on or off, keeping the pitch in the middle of the view where it was.
    pub(crate) fn toggle_fold(&mut self, cx: &mut Context<'_, Self>) {
        if self.project.scale.is_none() {
            self.notify_user(tr("Choose a scale first, in the top bar."), cx);
            return;
        }
        let middle = self.piano_geometry().map(|(_, g)| {
            let y = (crate::piano_roll::RULER_HEIGHT + g.grid_bottom()) / 2.0;
            (g.pitch_at(y), y)
        });
        self.piano.fold = !self.piano.fold;
        if let (Some((pitch, y)), Some((_, g))) = (middle, self.piano_geometry()) {
            let now = g.y_of(pitch) + g.scroll_y;
            self.piano.scroll_y = (now + g.row / 2.0 - y).clamp(0.0, g.max_scroll_y());
        }
        cx.notify();
    }

    /// A press on empty grid in paint mode: lays the first note and starts the drag.
    pub(crate) fn start_paint(
        &mut self,
        tick: f64,
        pitch: u8,
        position: gpui::Point<gpui::Pixels>,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(notes) = self.piano_clip().map(|(_, clip)| Arc::clone(&clip.notes)) else {
            return;
        };
        let step = self.piano_step().max(1);
        let start = (tick.max(0.0) as u64) / step * step;
        self.piano.paint_ids.clear();
        self.piano.base = Some(notes);
        self.drag = Some(Drag::Notes {
            mode: NoteDrag::Paint,
            anchor_tick: start as f64,
            anchor_pitch: pitch,
            grab_start: start,
            grab_end: start + step,
            label: PAINT_NOTES,
            committed: false,
        });
        self.drag_piano_to(position, free, false, cx);
    }

    /// The notes of a paint drag now reaching `tick`: the base and the painted ones, which
    /// become the selection.
    pub(crate) fn paint_to(
        &mut self,
        base: &[Note],
        (start, step, pitch): (u64, u64, u8),
        tick: f64,
    ) -> Vec<Note> {
        let count = painted_count(start, tick, step);
        while self.piano.paint_ids.len() < count {
            let id = NoteId::new(Arc::make_mut(&mut self.project).alloc_id());
            self.piano.paint_ids.push(id);
        }
        let laid = painted(
            (start, tick),
            step,
            pitch,
            justice_core::notes::DEFAULT_VELOCITY,
            &self.piano.paint_ids,
        );
        self.piano.selection = Arc::new(laid.iter().map(|note| note.id).collect::<BTreeSet<_>>());
        let mut after = base.to_vec();
        for note in laid {
            after = notes::add(&after, note, crate::piano_roll::NO_END);
        }
        after
    }

    /// Paint and Fold, in the piano roll's toolbar after the Notes button.
    pub(crate) fn piano_mode_buttons(&self, t: &Theme, ws: &crate::region::WorkspaceHandle) -> Div {
        let toggle = |id: &'static str, on: bool, enabled: bool| {
            let hover = t.control;
            let lit = gpui::Rgba {
                a: 0.18,
                ..t.accent
            };
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(4.0))
                .h(px(20.0))
                .px(px(6.0))
                .rounded(theme::RADIUS_SMALL)
                .text_size(theme::FONT_TEXT)
                .when(on, |button| button.bg(lit).text_color(t.accent))
                .when(!on && enabled, |button| {
                    button
                        .text_color(t.text_muted)
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                })
                .when(!enabled, |button| button.text_color(t.text_disabled))
                .when(enabled, |button| button.cursor_pointer())
        };
        let paint = self.piano.paint;
        let fold = self.piano_fold().is_some();
        let scale = self.project.scale;
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                toggle("piano-paint", paint, true)
                    .child(crate::icons::icon(
                        crate::icons::Icon::Brush,
                        14.0,
                        if paint { t.accent } else { t.text },
                    ))
                    .child(tr("Paint"))
                    .hint(
                        tr("Paint: drag over empty grid to lay notes, one per grid step"),
                        Some(crate::palette::Command::TogglePaint),
                    )
                    .on_click(ws.listener(|this, _: &gpui::ClickEvent, _, cx| {
                        this.toggle_paint(cx);
                    })),
            )
            .child(
                toggle("piano-fold", fold, scale.is_some())
                    .child(match scale {
                        Some(scale) => tr_format!("Fold: {scale}", scale = scale.short_name()),
                        None => tr("Fold").to_owned(),
                    })
                    .hint(
                        if scale.is_some() {
                            tr("Fold: show only the scale's rows")
                        } else {
                            tr("Fold: choose a scale in the top bar first")
                        },
                        // It has no shortcut to show.
                        None,
                    )
                    .on_click(ws.listener(|this, _: &gpui::ClickEvent, _, cx| {
                        this.toggle_fold(cx);
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::scale::Mode;

    #[test]
    fn a_fold_has_a_row_for_each_scale_note_and_puts_the_others_under_them() {
        let fold = Fold::of(Scale {
            root: 0,
            mode: Mode::Major,
        });
        // C major: seven of every twelve, 128 pitches (G9 is 127).
        assert_eq!(fold.rows(), 75);
        assert_eq!(fold.pitch(0.0), 127);
        let c4 = fold.row_of(60);
        assert_eq!(fold.pitch(f32::from(c4)), 60);
        // C#4 sits on C4's row; D4 is the row above.
        assert_eq!(fold.row_of(61), c4);
        assert_eq!(fold.row_of(62), c4 - 1);
        assert!(fold.shows(60) && !fold.shows(61));
    }

    #[test]
    fn paint_lays_a_note_per_step_either_way() {
        let ids: Vec<NoteId> = (1..=8).map(NoteId::new).collect();
        let right = painted((480, 1000.0), 120, 60, 100, &ids);
        let starts: Vec<u64> = right.iter().map(|n| n.start_tick).collect();
        assert_eq!(starts, vec![480, 600, 720, 840, 960]);
        assert_eq!(painted_count(480, 1000.0, 120), 5);
        let left = painted((480, 250.0), 120, 60, 100, &ids);
        let starts: Vec<u64> = left.iter().map(|n| n.start_tick).collect();
        assert_eq!(starts, vec![240, 360, 480]);
        assert!(
            left.iter()
                .all(|n| n.duration_ticks == 120 && n.pitch == 60)
        );
    }
}
