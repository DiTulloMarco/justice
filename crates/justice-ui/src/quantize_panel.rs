//! Quantize…: a panel beside the piano roll (`side_panel.rs`) that moves the notes' starts
//! and ends part of the way to the grid, with swing. Each knob re-quantizes from the notes as
//! they were when the panel opened, heard and seen at once, as one undo step.

use crate::{
    app::{Drag, Workspace},
    piano_roll::Target,
    side_panel::SidePanel,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, MouseMoveEvent, Pixels, ScrollWheelEvent,
    SharedString, div, prelude::*, px,
};
use justice_core::{
    Coalesce, Note, NoteId,
    notes::tools::{self, Quantize},
};
use justice_i18n::{msg, tr};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Pointer travel per percent while dragging a knob.
pub(crate) const PIXELS_PER_PERCENT: f32 = 1.5;

/// One of the Quantize panel's knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuantizeKnob {
    Start,
    End,
    Swing,
}

/// The open Quantize panel.
#[derive(Clone, Debug)]
pub(crate) struct QuantizePanel {
    target: Target,
    /// The clip's notes when the panel opened: every change starts from them.
    base: Arc<Vec<Note>>,
    /// The clip's notes as the panel left them.
    left: Arc<Vec<Note>>,
    /// The notes it moves; empty for all.
    chosen: BTreeSet<NoteId>,
    pub(crate) start: u8,
    pub(crate) end: u8,
    pub(crate) swing: u8,
    committed: bool,
}

/// What the knobs start at: starts fully to the grid, lengths kept, no swing (Ctrl+U).
const START: (u8, u8, u8) = (100, 0, 0);

impl QuantizePanel {
    fn value(&self, knob: QuantizeKnob) -> u8 {
        match knob {
            QuantizeKnob::Start => self.start,
            QuantizeKnob::End => self.end,
            QuantizeKnob::Swing => self.swing,
        }
    }

    fn with(&self, knob: QuantizeKnob, value: u8) -> (u8, u8, u8) {
        let value = value.min(100);
        match knob {
            QuantizeKnob::Start => (value, self.end, self.swing),
            QuantizeKnob::End => (self.start, value, self.swing),
            QuantizeKnob::Swing => (self.start, self.end, value),
        }
    }
}

impl Workspace {
    /// Notes menu → Quantize…: opens the panel for the selected notes (or all), already
    /// quantizing as Ctrl+U does.
    pub(crate) fn open_quantize_panel(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(target), Some((_, clip))) = (self.piano.target, self.piano_clip()) else {
            return;
        };
        let panel = QuantizePanel {
            target,
            base: Arc::clone(&clip.notes),
            left: Arc::clone(&clip.notes),
            chosen: (*self.piano.selection).clone(),
            start: 0,
            end: 0,
            swing: 0,
            committed: false,
        };
        self.open_side(SidePanel::Quantize(panel), cx);
        self.set_quantize(START, cx);
    }

    fn quantize_panel(&self) -> Option<&QuantizePanel> {
        match &self.side {
            Some(SidePanel::Quantize(panel)) => Some(panel),
            _ => None,
        }
    }

    /// The notes as they were when the panel opened; the knobs at 0, so nothing moves.
    pub(crate) fn reset_quantize(&mut self, cx: &mut Context<'_, Self>) {
        self.set_quantize((0, 0, 0), cx);
    }

    /// Quantizes again at the grid the piano roll has now (its grid was changed).
    pub(crate) fn requantize(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(panel) = self.quantize_panel() {
            let values = (panel.start, panel.end, panel.swing);
            self.apply_quantize(values, true, cx);
        }
    }

    /// Sets the knobs to `(start, end, swing)` and quantizes the notes from how they were
    /// when the panel opened. All the changes of one panel are one undo step.
    pub(crate) fn set_quantize(&mut self, values: (u8, u8, u8), cx: &mut Context<'_, Self>) {
        self.apply_quantize(values, false, cx);
    }

    fn apply_quantize(&mut self, values: (u8, u8, u8), again: bool, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        let Some(panel) = self.quantize_panel().cloned() else {
            cx.notify();
            return;
        };
        let (start, end, swing) = values;
        if !again && (start, end, swing) == (panel.start, panel.end, panel.swing) {
            return;
        }
        let how = Quantize {
            step: self.piano_step(),
            start,
            end,
            swing,
        };
        let after = tools::quantize(&panel.base, &panel.chosen, how);
        let coalesce = if panel.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        // Out of the way meanwhile: the panel's own change is not someone else's.
        self.side = None;
        let changed = self.set_piano_notes(after, msg("Quantize Notes"), coalesce, cx);
        let left = self.piano_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip)| Arc::clone(&clip.notes),
        );
        self.side = Some(SidePanel::Quantize(QuantizePanel {
            start,
            end,
            swing,
            left,
            committed: panel.committed || changed,
            ..panel
        }));
        cx.notify();
    }

    /// Whether the piano roll shows another clip, or notes the panel did not leave.
    pub(crate) fn quantize_is_stale(&self, panel: &QuantizePanel) -> bool {
        self.piano.target != Some(panel.target)
            || self
                .piano_clip()
                .is_none_or(|(_, clip)| clip.notes != panel.left)
    }

    /// A knob's drag: up for more.
    pub(crate) fn drag_quantize_knob(
        &mut self,
        knob: QuantizeKnob,
        (start_y, start): (Pixels, u8),
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let travel = f32::from(start_y - event.position.y) / PIXELS_PER_PERCENT;
        let value = (f32::from(start) + travel).round().clamp(0.0, 100.0) as u8;
        if let Some(values) = self.quantize_panel().map(|panel| panel.with(knob, value)) {
            self.set_quantize(values, cx);
        }
    }

    pub(crate) fn quantize_title(&self, _: &QuantizePanel) -> (SharedString, Option<SharedString>) {
        (tr("Quantize").into(), None)
    }

    /// The grid, and the Start, End and Swing knobs.
    pub(crate) fn quantize_body(
        &self,
        panel: &QuantizePanel,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let (map, offset) = self.piano_meter();
        let step = crate::grid::label(
            self.piano_grid,
            &self.piano.view,
            map.beat_length_at(offset).max(1),
            map.bar_length_at(offset).max(1),
            14.0,
        );
        let open = self
            .menu
            .is_some_and(|menu| menu.kind == crate::menu::MenuKind::PianoGrid);
        let hover = t.control;
        let grid = div()
            .flex()
            .items_center()
            .justify_between()
            .text_size(theme::FONT_TEXT)
            .text_color(t.text_muted)
            .child(tr("Grid"))
            .child(
                div()
                    .id("quantize-grid")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(theme::RADIUS_SMALL)
                    .cursor_pointer()
                    .when(open, |chip| chip.bg(crate::widgets::menu_open(t)))
                    .when(!open, |chip| {
                        chip.bg(t.canvas).hover(move |style| style.bg(hover))
                    })
                    .text_color(t.text)
                    .child(step)
                    .child(crate::icons::icon(
                        crate::icons::Icon::ChevronDown,
                        10.0,
                        t.text_muted,
                    ))
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        this.toggle_menu(crate::menu::MenuKind::PianoGrid, event, window, cx);
                    })),
            );
        let knob = |knob: QuantizeKnob, label: String| {
            let value = panel.value(knob);
            div()
                .id(SharedString::from(format!("quantize-{knob:?}")))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(Drag::QuantizeKnob {
                            knob,
                            start_y: event.position.y,
                            start: value,
                        });
                    }),
                )
                .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                    let dy = f32::from(event.delta.pixel_delta(px(15.0)).y);
                    if dy == 0.0 {
                        return;
                    }
                    let Some(panel) = this.quantize_panel() else {
                        return;
                    };
                    let now = panel.value(knob);
                    let value = if dy > 0.0 {
                        now.saturating_add(5)
                    } else {
                        now.saturating_sub(5)
                    };
                    let values = panel.with(knob, value);
                    this.set_quantize(values, cx);
                }))
                .child(crate::widgets::knob_over_name(
                    t,
                    label,
                    format!("{value}%"),
                    f32::from(value) / 100.0,
                ))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(grid)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(knob(QuantizeKnob::Start, tr("Start").to_owned()))
                    .child(knob(QuantizeKnob::End, tr("End").to_owned()))
                    .child(knob(QuantizeKnob::Swing, tr("Swing").to_owned())),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_knob_changes_only_its_own_value_and_stays_in_range() {
        let panel = QuantizePanel {
            target: Target {
                track: justice_core::TrackId::new(1),
                clip: justice_core::ClipId::new(1),
            },
            base: Arc::default(),
            left: Arc::default(),
            chosen: BTreeSet::new(),
            start: 100,
            end: 0,
            swing: 0,
            committed: false,
        };
        assert_eq!(panel.with(QuantizeKnob::End, 40), (100, 40, 0));
        assert_eq!(panel.with(QuantizeKnob::Swing, 200), (100, 0, 100));
        assert_eq!(panel.value(QuantizeKnob::Start), 100);
    }
}
