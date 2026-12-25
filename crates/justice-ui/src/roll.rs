//! Rolls: the selected notes of the piano roll split into fast repeats. A small panel over
//! the piano roll holds one knob, Repeats (×1 to ×32); turning it re-splits the notes from
//! how they were when the panel opened, heard and seen at once, as one undo step.

use crate::{
    app::{Drag, Workspace},
    piano_roll::Target,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, BoxShadow, Context, MouseButton, MouseMoveEvent, Pixels, Point, ScrollWheelEvent,
    Size, Window, div, hsla, point, prelude::*, px,
};
use justice_core::{Coalesce, Note, NoteId, TICKS_PER_QUARTER, notes};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The most repeats a note can be split into.
pub(crate) const MAX_REPEATS: u32 = 32;
/// Pointer travel per repeat while dragging the knob.
const PIXELS_PER_REPEAT: f32 = 8.0;
const WIDTH: f32 = 216.0;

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
        self.roll = Some(RollPanel {
            target,
            base: Arc::clone(&clip.notes),
            left: Arc::clone(&clip.notes),
            chosen: (*self.piano.selection).clone(),
            repeats: 1,
            committed: false,
        });
        cx.notify();
    }

    pub(crate) fn close_roll_panel(&mut self, cx: &mut Context<'_, Self>) {
        self.roll = None;
        cx.notify();
    }

    /// Esc: puts the notes back as they were when the panel opened and closes it. Going back
    /// to ×1 inside the panel's own undo step leaves no step behind.
    pub(crate) fn cancel_roll_panel(&mut self, cx: &mut Context<'_, Self>) {
        let Some(panel) = self.roll.clone() else {
            return;
        };
        if panel.repeats != 1 && self.piano.target == Some(panel.target) {
            self.set_roll_repeats(1, cx);
            self.piano.selection = Arc::new(panel.chosen);
        }
        self.close_roll_panel(cx);
    }

    /// Splits the chosen notes into `repeats` (1 puts them back), from their state when the
    /// panel opened. All the changes of one panel are one undo step.
    pub(crate) fn set_roll_repeats(&mut self, repeats: u32, cx: &mut Context<'_, Self>) {
        self.end_stale_roll();
        let Some(panel) = self.roll.clone() else {
            cx.notify();
            return;
        };
        let repeats = repeats.clamp(1, MAX_REPEATS);
        if repeats == panel.repeats {
            return;
        }
        // The piano roll moved to another clip meanwhile: the panel is stale.
        if self.piano.target != Some(panel.target) {
            self.close_roll_panel(cx);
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
        self.roll = None;
        let changed = self.set_piano_notes(after, msg("Roll Notes"), coalesce, cx);
        if changed {
            self.piano.selection = Arc::new(pieces);
        }
        let left = self.piano_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip)| Arc::clone(&clip.notes),
        );
        self.roll = Some(RollPanel {
            repeats,
            left,
            committed: panel.committed || changed,
            ..panel
        });
        cx.notify();
    }

    /// Closes the panel once its notes were changed by anything else (an undo, another
    /// command): it would put them back to how they were when it opened.
    pub(crate) fn end_stale_roll(&mut self) {
        let Some(panel) = &self.roll else {
            return;
        };
        let current = self.piano_clip().map(|(_, clip)| &clip.notes);
        if current.is_none_or(|notes| *notes != panel.left) {
            self.roll = None;
        }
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

    /// A drag of the panel's title: its corner goes to `at`, the panel staying in the window.
    pub(crate) fn move_roll_panel(
        &mut self,
        at: Point<Pixels>,
        window: Size<Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        self.piano.roll_at = Some(kept_inside(at, window));
        cx.notify();
    }

    /// The roll panel, over the piano roll's top left or where it was dragged, with a transparent backdrop that
    /// closes it (keeping the roll).
    pub(crate) fn roll_panel_view(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let panel = self.roll.as_ref()?;
        let (bounds, _) = self.piano_geometry()?;
        let corner = self
            .piano
            .roll_at
            .map_or(bounds.origin + point(px(56.0), px(12.0)), |at| {
                kept_inside(at, window.viewport_size())
            });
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
                    let current = this.roll.as_ref().map_or(1, |panel| panel.repeats);
                    this.set_roll_repeats(current.saturating_add_signed(step), cx);
                }
            }))
            .child(crate::widgets::knob(
                t,
                tr("Repeats"),
                format!("×{repeats}"),
                normalized,
                false,
            ));
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px(px(10.0))
                .py(px(4.0))
                .rounded(theme::RADIUS)
                .border_1()
                .border_color(if primary { t.accent } else { t.border })
                .bg(t.control)
                .text_size(crate::theme::FONT_TEXT)
                .text_color(if primary { t.accent } else { t.text })
                .cursor_pointer()
                .child(label)
        };
        let card = div()
            .id("roll-panel")
            .absolute()
            .left(corner.x)
            .top(corner.y)
            .w(px(WIDTH))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(theme::RADIUS_LARGE)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // The title moves the panel.
                div()
                    .id("roll-title")
                    .flex()
                    .items_center()
                    .cursor(gpui::CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.drag = Some(Drag::RollPanel {
                                grab: event.position - corner,
                            });
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text)
                            .child(tr("Roll")),
                    )
                    .child(crate::palette::keycap(t, "Esc")),
            )
            .child(
                div().flex().items_center().gap(px(12.0)).child(knob).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .text_size(crate::theme::FONT_TEXT)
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
                ),
            )
            .child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(tr("Drag the knob or scroll over it.")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        button("roll-reset", tr("Reset"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.set_roll_repeats(1, cx))),
                    )
                    .child(
                        button("roll-done", tr("Done"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.close_roll_panel(cx))),
                    ),
            );
        Some(
            div()
                .id("roll-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_roll_panel(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

/// `at`, moved as little as needed for a panel there to have its title within reach.
fn kept_inside(at: Point<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
    let most = |room: Pixels, needed: f32| (room - px(needed)).max(px(0.0));
    point(
        at.x.max(px(0.0)).min(most(window.width, WIDTH)),
        at.y.max(px(0.0)).min(most(window.height, 40.0)),
    )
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
    fn a_moved_panel_stays_within_reach() {
        let window = gpui::size(px(1000.0), px(600.0));
        let at = |x, y| kept_inside(point(px(x), px(y)), window);
        assert_eq!(at(300.0, 200.0), point(px(300.0), px(200.0)));
        assert_eq!(at(-50.0, -9.0), point(px(0.0), px(0.0)));
        assert_eq!(at(5000.0, 5000.0), point(px(1000.0 - WIDTH), px(560.0)));
    }

    #[test]
    fn repeats_read_as_note_values() {
        assert_eq!(note_value(240), "1/16 each");
        assert_eq!(note_value(160), "1/24 each");
        assert_eq!(note_value(7), "7 ticks each");
    }
}
