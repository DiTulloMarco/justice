//! Strum…: a panel beside the piano roll (`side_panel.rs`) that spreads each chord's notes one
//! after another, low to high or high to low, with a velocity slope and the chord's end kept
//! or not. Each change re-strums from the notes as they were when the panel opened, heard and
//! seen at once, as one undo step.

use crate::{
    app::{Drag, Workspace},
    piano_roll::Target,
    quantize_panel::PIXELS_PER_PERCENT,
    side_panel::SidePanel,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Context, MouseButton, MouseMoveEvent, Pixels, ScrollWheelEvent, SharedString, div,
    prelude::*, px,
};
use justice_core::{
    Coalesce, Note, NoteId,
    notes::tools::{self, Strum},
};
use justice_i18n::{msg, tr};
use std::collections::BTreeSet;
use std::sync::Arc;

/// One of the Strum panel's knobs: both go from −100 to +100 percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrumKnob {
    /// How far apart a chord's notes start, in percent of a grid step; below 0 high first.
    Spread,
    /// How the velocity changes from a chord's first note to its last, in percent.
    Velocity,
}

/// The knobs and the switch, as the panel holds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StrumValues {
    pub spread: i32,
    pub velocity: i32,
    pub keep_end: bool,
}

/// What the panel opens at: a quarter step apart, upward, velocities even.
const START: StrumValues = StrumValues {
    spread: 25,
    velocity: 0,
    keep_end: false,
};

/// Nothing strummed: what Reset goes back to.
const NONE: StrumValues = StrumValues {
    spread: 0,
    velocity: 0,
    keep_end: false,
};

impl StrumValues {
    fn value(self, knob: StrumKnob) -> i32 {
        match knob {
            StrumKnob::Spread => self.spread,
            StrumKnob::Velocity => self.velocity,
        }
    }

    fn with(self, knob: StrumKnob, value: i32) -> Self {
        let value = value.clamp(-100, 100);
        match knob {
            StrumKnob::Spread => Self {
                spread: value,
                ..self
            },
            StrumKnob::Velocity => Self {
                velocity: value,
                ..self
            },
        }
    }

    /// The strum for a grid step of `step` ticks.
    fn strum(self, step: u64) -> Strum {
        Strum {
            spread: i64::try_from(step).unwrap_or(0) * i64::from(self.spread) / 100,
            velocity: self.velocity,
            preserve_end: self.keep_end,
        }
    }
}

/// The open Strum panel.
#[derive(Clone, Debug)]
pub(crate) struct StrumPanel {
    target: Target,
    base: Arc<Vec<Note>>,
    left: Arc<Vec<Note>>,
    /// The notes it strums; empty for all.
    chosen: BTreeSet<NoteId>,
    pub(crate) values: StrumValues,
    committed: bool,
}

impl Workspace {
    /// Notes menu → Strum…: opens the panel for the selected notes (or all), strumming at
    /// once.
    pub(crate) fn open_strum_panel(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(target), Some((_, clip))) = (self.piano.target, self.piano_clip()) else {
            return;
        };
        let panel = StrumPanel {
            target,
            base: Arc::clone(&clip.notes),
            left: Arc::clone(&clip.notes),
            chosen: (*self.piano.selection).clone(),
            values: NONE,
            committed: false,
        };
        self.open_side(SidePanel::Strum(panel), cx);
        self.set_strum(START, cx);
    }

    fn strum_panel(&self) -> Option<&StrumPanel> {
        match &self.side {
            Some(SidePanel::Strum(panel)) => Some(panel),
            _ => None,
        }
    }

    /// The notes as they were when the panel opened.
    pub(crate) fn reset_strum(&mut self, cx: &mut Context<'_, Self>) {
        self.set_strum(NONE, cx);
    }

    /// Strums the notes with `values`, from how they were when the panel opened. All the
    /// changes of one panel are one undo step.
    pub(crate) fn set_strum(&mut self, values: StrumValues, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        let Some(panel) = self.strum_panel().cloned() else {
            cx.notify();
            return;
        };
        if values == panel.values {
            return;
        }
        let length = self
            .piano_clip()
            .map_or(u64::MAX, |(_, clip)| clip.length_ticks);
        let after = tools::strum(
            &panel.base,
            &panel.chosen,
            values.strum(self.piano_step()),
            length,
        );
        let coalesce = if panel.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.side = None;
        let changed = self.set_piano_notes(after, msg("Strum Notes"), coalesce, cx);
        let left = self.piano_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip)| Arc::clone(&clip.notes),
        );
        self.side = Some(SidePanel::Strum(StrumPanel {
            values,
            left,
            committed: panel.committed || changed,
            ..panel
        }));
        cx.notify();
    }

    /// Whether the piano roll shows another clip, or notes the panel did not leave.
    pub(crate) fn strum_is_stale(&self, panel: &StrumPanel) -> bool {
        self.piano.target != Some(panel.target)
            || self
                .piano_clip()
                .is_none_or(|(_, clip)| clip.notes != panel.left)
    }

    /// A knob's drag: up for more.
    pub(crate) fn drag_strum_knob(
        &mut self,
        knob: StrumKnob,
        (start_y, start): (Pixels, i32),
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let travel = f32::from(start_y - event.position.y) / PIXELS_PER_PERCENT;
        let value = (start as f32 + travel).round() as i32;
        if let Some(values) = self
            .strum_panel()
            .map(|panel| panel.values.with(knob, value))
        {
            self.set_strum(values, cx);
        }
    }

    pub(crate) fn strum_title(&self, _: &StrumPanel) -> (SharedString, Option<SharedString>) {
        (tr("Strum").into(), None)
    }

    /// The Strum and Velocity knobs, and the switch that keeps the chord's end.
    pub(crate) fn strum_body(
        &self,
        panel: &StrumPanel,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let values = panel.values;
        let knob = |knob: StrumKnob, label: String| {
            let value = values.value(knob);
            div()
                .id(SharedString::from(format!("strum-{knob:?}")))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(Drag::StrumKnob {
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
                    let Some(panel) = this.strum_panel() else {
                        return;
                    };
                    let now = panel.values.value(knob);
                    let values = panel.values.with(knob, now + if dy > 0.0 { 5 } else { -5 });
                    this.set_strum(values, cx);
                }))
                .child(crate::widgets::knob_over_name_bipolar(
                    t,
                    label,
                    format!("{value:+}%"),
                    (value as f32 + 100.0) / 200.0,
                ))
        };
        let keep = values.keep_end;
        let switch = div()
            .id("strum-keep-end")
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .text_size(theme::FONT_TEXT)
            .text_color(t.text)
            .child(tr("Keep the chord's end"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(28.0))
                    .h(px(16.0))
                    .px(px(2.0))
                    .rounded_full()
                    .bg(if keep { t.accent } else { t.control })
                    .when(keep, |track| track.justify_end())
                    .child(div().size(px(12.0)).rounded_full().bg(t.text)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(panel) = this.strum_panel() {
                    let values = StrumValues {
                        keep_end: !panel.values.keep_end,
                        ..panel.values
                    };
                    this.set_strum(values, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .justify_around()
                    .child(knob(StrumKnob::Spread, tr("Strum").to_owned()))
                    .child(knob(StrumKnob::Velocity, tr("Velocity").to_owned())),
            )
            .child(switch)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spread_is_a_share_of_the_grid_step_and_keeps_its_sign() {
        let down = START.with(StrumKnob::Spread, -50);
        assert_eq!(down.strum(240).spread, -120);
        assert_eq!(START.strum(240).spread, 60);
        assert_eq!(START.with(StrumKnob::Velocity, 300).velocity, 100);
        assert_eq!(NONE.strum(240).spread, 0);
    }
}
