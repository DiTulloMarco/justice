//! Rolls: the selected notes of the piano roll split into fast repeats. A small panel beside
//! the piano roll (`side_panel.rs`) holds one knob, Repeats (×1 to ×32); turning it re-splits the notes from
//! how they were when the panel opened, heard and seen at once, as one undo step.

use crate::{
    app::{Drag, Workspace},
    piano_roll::Target,
    side_panel::SidePanel,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Context, MouseButton, MouseMoveEvent, Pixels, ScrollWheelEvent, SharedString, div,
    prelude::*, px,
};
use justice_core::{Coalesce, Note, NoteId, TICKS_PER_QUARTER, notes};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The most repeats a note can be split into.
pub(crate) const MAX_REPEATS: u32 = 32;
/// Pointer travel per repeat while dragging the knob.
const PIXELS_PER_REPEAT: f32 = 8.0;

/// The open roll panel.
#[derive(Clone, Debug)]
pub(crate) struct RollPanel {
    /// The clip whose notes it rolls.
    target: Target,
    /// The clip's notes when the panel opened, and the notes it rolls.
    base: Arc<Vec<Note>>,
    /// The clip's notes as the panel left them: anything else was edited meanwhile.
    left: Arc<Vec<Note>>,
    chosen: BTreeSet<NoteId>,
    pub(crate) repeats: u32,
    /// The panel has changed the notes: later changes join its undo step.
    committed: bool,
}

impl Workspace {
    /// Notes menu → Roll…: opens the panel for the selected notes.
    pub(crate) fn open_roll_panel(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(target), Some((_, clip))) = (self.piano.target, self.piano_clip()) else {
            return;
        };
        if self.piano.selection.is_empty() {
            self.notify_user(tr("Select the notes to roll first."), cx);
            return;
        }
        let panel = RollPanel {
            target,
            base: Arc::clone(&clip.notes),
            left: Arc::clone(&clip.notes),
            chosen: (*self.piano.selection).clone(),
            repeats: 1,
            committed: false,
        };
        self.open_side(SidePanel::Roll(panel), cx);
    }

    /// The Roll panel, while it is the one open.
    fn roll(&self) -> Option<&RollPanel> {
        match &self.side {
            Some(SidePanel::Roll(panel)) => Some(panel),
            _ => None,
        }
    }

    /// ×1 and the notes selected at the start, as when the panel opened.
    pub(crate) fn reset_roll(&mut self, cx: &mut Context<'_, Self>) {
        let Some((chosen, turned)) = self
            .roll()
            .map(|panel| (panel.chosen.clone(), panel.repeats != 1))
        else {
            return;
        };
        if turned {
            self.set_roll_repeats(1, cx);
            self.piano.selection = Arc::new(chosen);
        }
    }

    /// Splits the chosen notes into `repeats` (1 puts them back), from their state when the
    /// panel opened. All the changes of one panel are one undo step.
    pub(crate) fn set_roll_repeats(&mut self, repeats: u32, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        let Some(panel) = self.roll().cloned() else {
            cx.notify();
            return;
        };
        let repeats = repeats.clamp(1, MAX_REPEATS);
        if repeats == panel.repeats {
            return;
        }
        let mut next = self.project.next_id;
        let (after, pieces) = notes::roll(&panel.base, &panel.chosen, repeats, || {
            next += 1;
            next - 1
        });
        Arc::make_mut(&mut self.project).next_id = next;
        // The first change of the panel starts the undo step; later ones join it.
        let coalesce = if panel.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        // Out of the way meanwhile: the panel's own change is not someone else's.
        self.side = None;
        let changed = self.set_piano_notes(after, msg("Roll Notes"), coalesce, cx);
        if changed {
            self.piano.selection = Arc::new(pieces);
        }
        let left = self.piano_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip)| Arc::clone(&clip.notes),
        );
        self.side = Some(SidePanel::Roll(RollPanel {
            repeats,
            left,
            committed: panel.committed || changed,
            ..panel
        }));
        cx.notify();
    }

    /// Whether the piano roll shows another clip, or notes the panel did not leave.
    pub(crate) fn roll_is_stale(&self, panel: &RollPanel) -> bool {
        self.piano.target != Some(panel.target)
            || self
                .piano_clip()
                .is_none_or(|(_, clip)| clip.notes != panel.left)
    }

    /// The knob's drag: up for more repeats, down for fewer.
    pub(crate) fn drag_roll_knob(
        &mut self,
        start_y: Pixels,
        start: u32,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let travel = f32::from(start_y - event.position.y) / PIXELS_PER_REPEAT;
        let repeats = (start as f32 + travel)
            .round()
            .clamp(1.0, MAX_REPEATS as f32) as u32;
        self.set_roll_repeats(repeats, cx);
    }

    /// The panel's title; it has no second line.
    pub(crate) fn roll_title(&self, _: &RollPanel) -> (SharedString, Option<SharedString>) {
        (tr("Roll").into(), None)
    }

    /// The knob, and what it makes of the notes.
    pub(crate) fn roll_body(
        &self,
        panel: &RollPanel,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let repeats = panel.repeats;
        // What each repeat is, as a note value, for the first chosen note.
        let first = panel
            .base
            .iter()
            .find(|note| panel.chosen.contains(&note.id));
        let each = first.map_or(String::new(), |note| {
            let ticks = note.duration_ticks / u64::from(repeats).max(1);
            note_value(ticks)
        });
        let normalized = (repeats - 1) as f32 / (MAX_REPEATS - 1) as f32;
        let knob = div()
            .id("roll-knob")
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag::RollKnob {
                        start_y: event.position.y,
                        start: repeats,
                    });
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                let dy = f32::from(event.delta.pixel_delta(px(15.0)).y);
                if dy != 0.0 {
                    let step = if dy > 0.0 { 1 } else { -1 };
                    let current = this.roll().map_or(1, |panel| panel.repeats);
                    this.set_roll_repeats(current.saturating_add_signed(step), cx);
                }
            }))
            .child(crate::widgets::knob_over_name(
                t,
                tr("Repeats"),
                format!("×{repeats}"),
                normalized,
            ));
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(knob)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .text_size(theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(tr_plural!(
                        "{n} note into {repeats}",
                        "{n} notes into {repeats}",
                        panel.chosen.len(),
                        repeats = repeats
                    ))
                    .when(!each.is_empty(), |column| {
                        column.child(
                            div()
                                .font_family(theme::mono_font())
                                .text_color(t.text)
                                .child(each),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// A length in ticks as a note value: "1/32 each", "1/24 each" (a triplet), or ticks.
fn note_value(ticks: u64) -> String {
    let whole = 4 * TICKS_PER_QUARTER;
    if ticks > 0 && whole.is_multiple_of(ticks) {
        tr_format!("1/{n} each", n = whole / ticks)
    } else {
        tr_format!("{ticks} ticks each", ticks = ticks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_read_as_note_values() {
        assert_eq!(note_value(240), "1/16 each");
        assert_eq!(note_value(160), "1/24 each");
        assert_eq!(note_value(7), "7 ticks each");
    }
}
