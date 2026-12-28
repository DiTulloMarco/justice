//! Fill Steps: one pad's row of the drum editor set by two knobs, heard and seen at once.
//! **Every** puts a step every so many steps (or, on Keep, keeps the row's own), and the
//! second knob is where the first one falls (**Start**) or how far the row's own steps move
//! round (**Shift**). Everything is computed from the row as it was when the panel opened
//! on it, so turning a knob back brings the row back; each row is one undo step.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    piano_roll::Target,
    text_input::{TextEdit, TextTarget},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ScrollWheelEvent, Window, canvas, div, point, prelude::*, px,
};
use justice_core::{
    Note,
    patterns::{self, Fill},
};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::sync::Arc;

/// The most steps Every can space the steps by.
pub(crate) const MAX_EVERY: u64 = 32;
/// Pointer travel per step of a knob while dragging it.
const PIXELS_PER_STEP: f32 = 8.0;
const WIDTH: f32 = 248.0;
/// About how tall the panel is, to place it under or over its row.
const HEIGHT: f32 = 190.0;
/// The result line's room: the card's width less its padding (10 each side) and border.
const LINE_WIDTH: f32 = WIDTH - 22.0;
/// A safe width for one character of the small mono font (10 px; about 6 px drawn).
const LINE_CHAR: f32 = 6.4;
/// The height of a knob's number at its foot: a double-click there types a value.
const NUMBER_FOOT: f32 = 14.0;

/// One of the panel's two knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillKnob {
    /// Keep, or a step every 1 to 32 steps.
    Every,
    /// Start (with Every) or Shift (on Keep).
    Second,
}

/// The open Fill Steps panel.
#[derive(Clone)]
pub(crate) struct FillPanel {
    /// The pattern whose row it sets.
    target: Target,
    /// The pad, by its place in the kit, and its pitch.
    pub(crate) pad: usize,
    pitch: u8,
    /// The grid's step and the pattern's length when the panel came to this row.
    step: u64,
    length: u64,
    /// The pattern's notes when the panel came to this row.
    base: Arc<Vec<Note>>,
    /// The pattern's notes as the panel left them: anything else was edited meanwhile.
    left: Arc<Vec<Note>>,
    pub(crate) fill: Fill,
    /// The panel has changed this row: later changes join its undo step.
    committed: bool,
    /// Where the knobs are, for typing over their numbers.
    knobs: [BoundsCell; 2],
}

/// Opening the panel changes nothing.
const UNCHANGED: Fill = Fill::Keep { shift: 0 };

impl FillPanel {
    /// How many steps the row has.
    fn steps(&self) -> u64 {
        self.length.div_ceil(self.step.max(1)).max(1)
    }

    /// A knob's value: Every 0 (Keep) to 32; Shift 0 to the steps less one; Start 1 to Every.
    fn value(&self, knob: FillKnob) -> u64 {
        match (knob, self.fill) {
            (FillKnob::Every, Fill::Keep { .. }) => 0,
            (FillKnob::Every, Fill::Every { every, .. }) => every,
            (FillKnob::Second, Fill::Keep { shift }) => shift,
            (FillKnob::Second, Fill::Every { start, .. }) => start,
        }
    }

    /// A knob's range.
    fn range(&self, knob: FillKnob) -> (u64, u64) {
        match (knob, self.fill) {
            (FillKnob::Every, _) => (0, MAX_EVERY),
            (FillKnob::Second, Fill::Keep { .. }) => (0, self.steps() - 1),
            (FillKnob::Second, Fill::Every { every, .. }) => (1, every),
        }
    }

    /// The setting with `knob` at `value` (clamped to its range).
    fn with(&self, knob: FillKnob, value: u64) -> Fill {
        let (low, high) = self.range(knob);
        let value = value.clamp(low, high);
        match (knob, self.fill) {
            (FillKnob::Every, _) if value == 0 => UNCHANGED,
            (FillKnob::Every, Fill::Every { start, .. }) => Fill::Every {
                every: value,
                start: start.min(value),
            },
            (FillKnob::Every, Fill::Keep { .. }) => Fill::Every {
                every: value,
                start: 1,
            },
            (FillKnob::Second, Fill::Keep { .. }) => Fill::Keep { shift: value },
            (FillKnob::Second, Fill::Every { every, .. }) => Fill::Every {
                every,
                start: value,
            },
        }
    }

    /// What a double-click puts a knob back to: Keep, no shift, the first step.
    fn default_of(&self, knob: FillKnob) -> Fill {
        match knob {
            FillKnob::Every => UNCHANGED,
            FillKnob::Second => self.with(knob, 0),
        }
    }
}

impl Workspace {
    /// The Fill button, the pad's menu or the palette: opens the panel on `pad` (the chosen
    /// pad when `None`).
    pub(crate) fn open_fill_panel(&mut self, pad: Option<usize>, cx: &mut Context<'_, Self>) {
        let Some(pad) = pad.or_else(|| self.chosen_pad()) else {
            self.notify_user(tr("Open a drum pattern first."), cx);
            return;
        };
        self.fill = self.fill_panel_on(pad);
        if self.fill.is_some() {
            self.sequencer.pad = pad;
        }
        cx.notify();
    }

    /// The panel on `pad`'s row as it is now, on Keep and no shift.
    pub(crate) fn fill_panel_on(&self, pad: usize) -> Option<FillPanel> {
        let (_, clip, drums) = self.step_clip()?;
        let target = self.sequencer.target?;
        let pitch = drums.pads.get(pad)?.pitch;
        Some(FillPanel {
            target,
            pad,
            pitch,
            step: self.sequencer.step.ticks(),
            length: clip.length_ticks,
            base: Arc::clone(&clip.notes),
            left: Arc::clone(&clip.notes),
            fill: UNCHANGED,
            committed: false,
            knobs: Default::default(),
        })
    }

    /// The Fill button again: closes the panel when it is open, else opens it.
    pub(crate) fn toggle_fill_panel(&mut self, cx: &mut Context<'_, Self>) {
        if self.fill.is_some() {
            self.close_fill_panel(cx);
        } else {
            self.open_fill_panel(None, cx);
        }
    }

    /// Done, Enter or a click outside: keeps what was done.
    pub(crate) fn close_fill_panel(&mut self, cx: &mut Context<'_, Self>) {
        if self.fill.take().is_some() {
            self.finish_fill_typing(cx);
        }
        cx.notify();
    }

    /// Esc: puts the current row back and closes. Going back inside the row's own undo step
    /// leaves no step behind.
    pub(crate) fn cancel_fill_panel(&mut self, cx: &mut Context<'_, Self>) {
        self.reset_fill(cx);
        self.close_fill_panel(cx);
    }

    /// Reset: puts the current row back, the panel staying open.
    pub(crate) fn reset_fill(&mut self, cx: &mut Context<'_, Self>) {
        self.set_fill(UNCHANGED, cx);
    }

    /// A click on another pad while the panel is open: the panel moves to its row, keeping
    /// what was done to the one before.
    pub(crate) fn move_fill_to(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        self.end_stale_fill();
        if self.fill.as_ref().is_some_and(|panel| panel.pad != pad) {
            self.finish_fill_typing(cx);
            self.fill = self.fill_panel_on(pad);
            cx.notify();
        }
    }

    /// Sets the row as `fill` says, from its state when the panel came to it.
    pub(crate) fn set_fill(&mut self, fill: Fill, cx: &mut Context<'_, Self>) {
        self.end_stale_fill();
        let Some(panel) = self.fill.clone() else {
            cx.notify();
            return;
        };
        if fill == panel.fill {
            return;
        }
        // The drum editor moved to another pattern meanwhile: the panel is stale.
        if self.sequencer.target != Some(panel.target) {
            self.close_fill_panel(cx);
            return;
        }
        let notes = if fill == UNCHANGED {
            panel.base.to_vec()
        } else {
            let project = Arc::make_mut(&mut self.project);
            patterns::fill_steps(
                &panel.base,
                panel.pitch,
                panel.step,
                panel.length,
                fill,
                crate::step_grid::STEP_VELOCITY,
                || project.alloc_id(),
            )
        };
        // The first change on a row starts its undo step; later ones join it.
        let coalesce = if panel.committed {
            justice_core::Coalesce::WithPrevious
        } else {
            justice_core::Coalesce::No
        };
        // Out of the way meanwhile: the panel's own change is not someone else's.
        self.fill = None;
        let changed = self.set_clip_notes(panel.target, notes, msg("Fill Steps"), coalesce, cx);
        let left = self.step_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip, _)| Arc::clone(&clip.notes),
        );
        self.fill = Some(FillPanel {
            fill,
            left,
            committed: panel.committed || changed,
            ..panel
        });
        cx.notify();
    }

    /// Turns `knob` to `value`.
    fn set_fill_knob(&mut self, knob: FillKnob, value: u64, cx: &mut Context<'_, Self>) {
        if let Some(fill) = self.fill.as_ref().map(|panel| panel.with(knob, value)) {
            self.set_fill(fill, cx);
        }
    }

    /// Closes the panel once its notes were changed by anything else (an undo, another
    /// command): it would put them back to how they were when it came to the row.
    pub(crate) fn end_stale_fill(&mut self) {
        let Some(panel) = &self.fill else {
            return;
        };
        let current = self.step_clip().map(|(_, clip, _)| &clip.notes);
        if current.is_none_or(|notes| *notes != panel.left)
            || self.sequencer.target != Some(panel.target)
        {
            self.fill = None;
        }
    }

    /// A knob's drag: up for more, down for less.
    pub(crate) fn drag_fill_knob(
        &mut self,
        knob: FillKnob,
        (start_y, start): (Pixels, u64),
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let travel = (f32::from(start_y - event.position.y) / PIXELS_PER_STEP).round();
        let value = (start as f32 + travel).max(0.0) as u64;
        self.set_fill_knob(knob, value, cx);
    }

    /// A drag of the panel's title: its corner goes to `at`, the panel staying in the window.
    pub(crate) fn move_fill_panel(
        &mut self,
        at: Point<Pixels>,
        window: gpui::Size<Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        self.sequencer.fill_at = Some(crate::floating::kept_inside(at, window, WIDTH));
        cx.notify();
    }

    /// Double-click on a knob's number: type its value.
    fn type_fill_value(&mut self, knob: FillKnob, cx: &mut Context<'_, Self>) {
        let Some(panel) = &self.fill else {
            return;
        };
        let text = match (knob, panel.fill) {
            (FillKnob::Every, Fill::Keep { .. }) => tr("Keep").to_owned(),
            _ => panel.value(knob).to_string(),
        };
        self.finish_text(true, cx);
        self.drag = None;
        self.text_edit = Some(TextEdit::new(TextTarget::FillValue(knob), text, true));
        cx.notify();
    }

    /// Ends typing into a knob of the panel, if that is going on.
    fn finish_fill_typing(&mut self, cx: &mut Context<'_, Self>) {
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| matches!(edit.target, TextTarget::FillValue(_)))
        {
            self.text_edit = None;
            cx.notify();
        }
    }

    /// Enter on a typed value: a number, or for Every a word that starts like "Keep".
    pub(crate) fn finish_fill_value(
        &mut self,
        knob: FillKnob,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let text = text.trim();
        let keep = tr("Keep").to_lowercase();
        let value = if knob == FillKnob::Every
            && !text.is_empty()
            && keep.starts_with(&text.to_lowercase())
        {
            Some(0)
        } else {
            text.parse::<u64>().ok()
        };
        match value {
            Some(value) => self.set_fill_knob(knob, value, cx),
            None => self.notify_user(tr_format!("“{text}” is not a value", text = text), cx),
        }
    }

    /// The panel, beside its row's steps (under the row, or over it near the window's
    /// foot) or where it was dragged, over a backdrop that closes it (keeping the change)
    /// and lets the pads' names through, so a click on one moves the panel there.
    pub(crate) fn fill_panel_view(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let panel = self.fill.as_ref()?;
        let (_, clip, drums) = self.step_clip()?;
        let viewport = window.viewport_size();
        let list = self.sequencer.list.0.get();
        let row = self.sequencer.rows.of(panel.pad).or(list);
        let corner = match (self.sequencer.fill_at, row) {
            (Some(at), _) => crate::floating::kept_inside(at, viewport, WIDTH),
            (None, Some(row)) => {
                let x = row.left() + px(crate::step_grid::HEADER_WIDTH + 8.0);
                let under = row.bottom() + px(6.0);
                let y = if under + px(HEIGHT) <= viewport.height {
                    under
                } else {
                    row.top() - px(6.0 + HEIGHT)
                };
                crate::floating::kept_inside(point(x, y), viewport, WIDTH)
            }
            (None, None) => point(px(200.0), px(200.0)),
        };
        let name = drums
            .pads
            .get(panel.pad)
            .map_or_else(String::new, |pad| pad.name.clone());
        let steps = patterns::row_steps(&clip.notes, panel.pitch, panel.step, clip.length_ticks);
        let beats = {
            let (start, length) = (clip.start_tick, clip.length_ticks.max(1));
            let (map, offset) =
                crate::piano_roll::clip_meter(&self.project, (start, start + length));
            crate::step_grid::beat_marks(&map, offset, length)
        };
        let typing = self.text_edit.as_ref().and_then(|edit| match edit.target {
            TextTarget::FillValue(knob) => Some((knob, edit.typed())),
            _ => None,
        });

        let knob = |which: FillKnob, label: String, value: String, help: &'static str| {
            let (low, high) = panel.range(which);
            let normalized = if high > low {
                (panel.value(which) - low) as f32 / (high - low) as f32
            } else {
                0.0
            };
            let current = panel.value(which);
            let cell = panel.knobs[which as usize].0.clone();
            let typed = typing
                .as_ref()
                .filter(|(knob, _)| *knob == which)
                .map(|(_, typed)| typed.clone());
            div()
                .id(("fill-knob", which as usize))
                .relative()
                .cursor_pointer()
                .help(help)
                .hint(label.clone(), None)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let Some(panel) = &this.fill else {
                            return;
                        };
                        let on_number = cell
                            .get()
                            .is_some_and(|at| event.position.y >= at.bottom() - px(NUMBER_FOOT));
                        if event.click_count >= 2 && on_number {
                            this.type_fill_value(which, cx);
                        } else if event.click_count >= 2 {
                            let fill = panel.default_of(which);
                            this.set_fill(fill, cx);
                        } else {
                            this.finish_text(true, cx);
                            this.drag = Some(Drag::FillKnob {
                                knob: which,
                                start_y: event.position.y,
                                start: current,
                            });
                        }
                    }),
                )
                .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                    let dy = f32::from(event.delta.pixel_delta(px(15.0)).y);
                    let Some(panel) = &this.fill else {
                        return;
                    };
                    if dy != 0.0 {
                        let now = panel.value(which);
                        let next = if dy > 0.0 {
                            now + 1
                        } else {
                            now.saturating_sub(1)
                        };
                        this.set_fill_knob(which, next, cx);
                    }
                }))
                .child(crate::widgets::knob(t, label, value, normalized, false))
                .child({
                    let cell = panel.knobs[which as usize].0.clone();
                    canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                        .absolute()
                        .inset_0()
                })
                // Typing: the field over the knob's number.
                .children(typed.map(|typed| {
                    div().absolute().left_0().right_0().bottom_0().child(
                        crate::arrangement::rename_field(t, &typed, &self.text_bounds, 16.0),
                    )
                }))
        };
        let every = knob(
            FillKnob::Every,
            tr("Every").to_owned(),
            match panel.fill {
                Fill::Keep { .. } => tr("Keep").to_owned(),
                Fill::Every { every, .. } => every.to_string(),
            },
            tr(
                "Every: a step every so many steps; Keep leaves the row's own [Drag] or [Scroll] \
             turn [Double-click] Keep [Double-click the number] type",
            ),
        );
        let second = match panel.fill {
            Fill::Keep { shift } => knob(
                FillKnob::Second,
                tr("Shift").to_owned(),
                shift.to_string(),
                tr(
                    "Shift: moves the row's steps round, what leaves one end coming in at the \
                 other [Drag] or [Scroll] turn [Double-click] no shift [Double-click the \
                 number] type",
                ),
            ),
            Fill::Every { start, .. } => knob(
                FillKnob::Second,
                tr("Start").to_owned(),
                start.to_string(),
                tr(
                    "Start: the step the first one falls on [Drag] or [Scroll] turn \
                 [Double-click] the first step [Double-click the number] type",
                ),
            ),
        };

        let card = crate::floating::card(t, "fill-panel", corner, WIDTH)
            .child(
                // The title moves the panel.
                crate::floating::title(
                    t,
                    "fill-title",
                    tr_format!("Fill Steps · {pad}", pad = name),
                )
                .help(tr(
                    "Fill Steps: [Drag] move the panel [Esc] put the row back and close",
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(Drag::FillPanel {
                            grab: event.position - corner,
                        });
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(every)
                    .child(second),
            )
            // The result, one line under the knobs.
            .child(
                div()
                    .font_family(theme::mono_font())
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(steps_line(&steps, panel.step, &beats, line_chars())),
            )
            .child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(tr("Click another pad's name to fill its row too.")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        crate::floating::button(t, "fill-reset", tr("Reset"), false)
                            .help(tr("Reset: puts this row back as it was"))
                            .on_click(cx.listener(|this, _, _, cx| this.reset_fill(cx))),
                    )
                    .child(
                        crate::floating::button(t, "fill-done", tr("Done"), true)
                            .help(tr("Done: keeps the rows as they are [Enter]"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_fill_panel(cx))),
                    ),
            );

        // The backdrop around the pads' names, which stay clickable.
        let hole = list.map(|list| {
            Bounds::new(
                list.origin,
                gpui::size(px(crate::step_grid::HEADER_WIDTH), list.size.height),
            )
        });
        let shade = |id: usize, area: Option<Bounds<Pixels>>| {
            let mut piece = div()
                .id(("fill-backdrop", id))
                .absolute()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_fill_panel(cx)),
                );
            piece = match area {
                Some(area) => piece
                    .left(area.left())
                    .top(area.top())
                    .w(area.size.width.max(px(0.0)))
                    .h(area.size.height.max(px(0.0))),
                None => piece.inset_0(),
            };
            piece
        };
        let (w, h) = (viewport.width, viewport.height);
        let pieces: Vec<_> = match hole {
            Some(hole) => vec![
                shade(
                    0,
                    Some(Bounds::new(
                        point(px(0.0), px(0.0)),
                        gpui::size(w, hole.top()),
                    )),
                ),
                shade(
                    1,
                    Some(Bounds::from_corners(
                        point(px(0.0), hole.bottom()),
                        point(w, h),
                    )),
                ),
                shade(
                    2,
                    Some(Bounds::from_corners(
                        point(px(0.0), hole.top()),
                        point(hole.left(), hole.bottom()),
                    )),
                ),
                shade(
                    3,
                    Some(Bounds::from_corners(
                        point(hole.right(), hole.top()),
                        point(w, hole.bottom()),
                    )),
                ),
            ],
            None => vec![shade(0, None)],
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .children(pieces)
                .child(card)
                .into_any_element(),
        )
    }
}

/// How many characters of the result line fit its room.
fn line_chars() -> usize {
    (LINE_WIDTH / LINE_CHAR) as usize
}

/// The result, never longer than `room` characters. When every step is on a beat, named as
/// the ruler names it: "Steps on 1.2, 1.4", or as many as fit and how many more; when not even
/// two fit, or a step is off the beat, how many: "4 steps"; or "No steps".
fn steps_line(
    steps: &[u64],
    step: u64,
    beats: &[crate::step_grid::BeatMark],
    room: usize,
) -> String {
    if steps.is_empty() {
        return tr("No steps").to_owned();
    }
    let count = || tr_plural!("{n} step", "{n} steps", steps.len());
    let on_beats: Option<Vec<String>> = steps
        .iter()
        .map(|n| {
            let tick = n.saturating_sub(1) * step;
            beats
                .iter()
                .find(|mark| mark.tick == tick)
                .map(|mark| crate::beat_labels::name(mark.bar, mark.beat))
        })
        .collect();
    let Some(names) = on_beats else {
        return count();
    };
    let fits = |text: &String| text.chars().count() <= room;
    let all = tr_format!("Steps on {steps}", steps = names.join(", "));
    if fits(&all) {
        return all;
    }
    (2..names.len())
        .rev()
        .map(|named| {
            tr_format!(
                "Steps on {steps} … {more} more",
                steps = names[..named].join(", "),
                more = names.len() - named
            )
        })
        .find(fits)
        .unwrap_or_else(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(fill: Fill) -> FillPanel {
        FillPanel {
            target: Target {
                track: justice_core::TrackId::new(1),
                clip: justice_core::ClipId::new(1),
            },
            pad: 0,
            pitch: 36,
            step: 240,
            length: 16 * 240,
            base: Arc::default(),
            left: Arc::default(),
            fill,
            committed: false,
            knobs: Default::default(),
        }
    }

    #[test]
    fn the_knobs_keep_to_their_ranges() {
        let keep = panel(UNCHANGED);
        assert_eq!(keep.with(FillKnob::Second, 99), Fill::Keep { shift: 15 });
        assert_eq!(
            keep.with(FillKnob::Every, 4),
            Fill::Every { every: 4, start: 1 }
        );
        assert_eq!(
            keep.with(FillKnob::Every, 99),
            Fill::Every {
                every: 32,
                start: 1
            }
        );
        let every = panel(Fill::Every { every: 8, start: 5 });
        assert_eq!(
            every.with(FillKnob::Second, 0),
            Fill::Every { every: 8, start: 1 }
        );
        assert_eq!(
            every.with(FillKnob::Every, 4),
            Fill::Every { every: 4, start: 4 }
        );
        assert_eq!(every.with(FillKnob::Every, 0), UNCHANGED);
        assert_eq!(
            every.default_of(FillKnob::Second),
            Fill::Every { every: 8, start: 1 }
        );
    }

    #[test]
    fn the_result_names_steps_on_beats_as_the_ruler_does() {
        let map = justice_core::TempoMap::from_changes(&[], &[]);
        // Two bars of 4/4 in 16ths: a beat every 4 steps.
        let beats = crate::step_grid::beat_marks(&map, 0, 2 * 3_840);
        let line = |steps: &[u64]| steps_line(steps, 240, &beats, line_chars());
        assert_eq!(line(&[5, 13]), "Steps on 1.2, 1.4");
        assert_eq!(line(&[1, 17]), "Steps on 1, 2");
        assert_eq!(line(&[]), "No steps");
        // One off the beat: only how many.
        assert_eq!(line(&[5, 6, 13]), "3 steps");
        assert_eq!(line(&[2]), "1 step");
    }

    #[test]
    fn the_result_names_only_as_many_beats_as_fit_its_line() {
        let map = justice_core::TempoMap::from_changes(&[], &[]);
        let beats = crate::step_grid::beat_marks(&map, 0, 4 * 3_840);
        let every_beat = |n: u64| (0..n).map(|i| i * 4 + 1).collect::<Vec<u64>>();
        let line = |n: u64, room: usize| steps_line(&every_beat(n), 240, &beats, room);
        let room = line_chars();
        assert_eq!(line(4, room), "Steps on 1, 1.2, 1.3, 1.4");
        // The user's kick, every 4 over two bars: at least the first four.
        assert_eq!(line(8, room), "Steps on 1, 1.2, 1.3, 1.4 … 4 more");
        assert_eq!(line(16, room), "Steps on 1, 1.2, 1.3, 1.4 … 12 more");
        for n in [4, 8, 16] {
            assert!(line(n, room).chars().count() <= room);
        }
        // A translation half as long again: fewer names, then only the count.
        let longer = room * 2 / 3;
        assert_eq!(line(8, longer), "8 steps");
        assert_eq!(line(8, longer + 1), "Steps on 1, 1.2 … 6 more");
        assert_eq!(line(16, 20), "16 steps");
        for n in [4, 8, 16] {
            assert!(line(n, longer).chars().count() <= longer);
        }
    }
}
