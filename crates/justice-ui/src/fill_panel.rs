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
    side_panel::SidePanel,
    text_input::{TextEdit, TextTarget},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollWheelEvent,
    SharedString, canvas, div, prelude::*, px,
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
/// The result line's room.
const LINE_WIDTH: f32 = crate::side_panel::BODY_WIDTH;
/// A safe width for one character of the small mono font (10 px; about 6 px drawn).
const LINE_CHAR: f32 = 6.4;
/// The height of a knob's number, at its foot: a double-click there types a value.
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
        if let Some(panel) = self.fill_panel_on(pad) {
            self.sequencer.pad = pad;
            self.open_side(SidePanel::FillSteps(panel), cx);
        }
    }

    /// The Fill Steps panel, while it is the one open.
    fn fill(&self) -> Option<&FillPanel> {
        match &self.side {
            Some(SidePanel::FillSteps(panel)) => Some(panel),
            _ => None,
        }
    }

    /// The open panel comes to `pad`'s row (or to its own again, on a new grid), keeping what
    /// was done.
    fn fill_comes_to(&mut self, pad: usize) {
        self.finish_side_typing();
        self.side = self.fill_panel_on(pad).map(SidePanel::FillSteps);
    }

    /// The grid's step changed: the open panel starts again on its row, so that Start counts
    /// the steps the eye sees.
    pub(crate) fn regrid_fill(&mut self) {
        if let Some(pad) = self.fill().map(|panel| panel.pad) {
            self.fill_comes_to(pad);
        }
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
        if self.fill().is_some() {
            self.close_side(true, cx);
        } else {
            self.open_fill_panel(None, cx);
        }
    }

    /// Reset: puts the current row back, the panel staying open.
    pub(crate) fn reset_fill(&mut self, cx: &mut Context<'_, Self>) {
        self.set_fill(UNCHANGED, cx);
    }

    /// A click on another pad while the panel is open: the panel moves to its row, keeping
    /// what was done to the one before.
    pub(crate) fn move_fill_to(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        if self.fill().is_some_and(|panel| panel.pad != pad) {
            self.fill_comes_to(pad);
            cx.notify();
        }
    }

    /// Sets the row as `fill` says, from its state when the panel came to it.
    pub(crate) fn set_fill(&mut self, fill: Fill, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        let Some(panel) = self.fill().cloned() else {
            cx.notify();
            return;
        };
        if fill == panel.fill {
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
        self.side = None;
        let changed = self.set_clip_notes(panel.target, notes, msg("Fill Steps"), coalesce, cx);
        let left = self.step_clip().map_or_else(
            || Arc::clone(&panel.left),
            |(_, clip, _)| Arc::clone(&clip.notes),
        );
        self.side = Some(SidePanel::FillSteps(FillPanel {
            fill,
            left,
            committed: panel.committed || changed,
            ..panel
        }));
        cx.notify();
    }

    /// Turns `knob` to `value`.
    fn set_fill_knob(&mut self, knob: FillKnob, value: u64, cx: &mut Context<'_, Self>) {
        if let Some(fill) = self.fill().map(|panel| panel.with(knob, value)) {
            self.set_fill(fill, cx);
        }
    }

    /// Whether the drum editor shows another pattern, or notes the panel did not leave.
    pub(crate) fn fill_is_stale(&self, panel: &FillPanel) -> bool {
        self.sequencer.target != Some(panel.target)
            || self
                .step_clip()
                .is_none_or(|(_, clip, _)| clip.notes != panel.left)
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

    /// Double-click on a knob's number: type its value.
    fn type_fill_value(&mut self, knob: FillKnob, cx: &mut Context<'_, Self>) {
        let Some(panel) = self.fill() else {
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

    /// The panel's title, and the pad it is for.
    pub(crate) fn fill_title(&self, panel: &FillPanel) -> (SharedString, Option<SharedString>) {
        let pad = self
            .step_clip()
            .and_then(|(_, _, drums)| drums.pads.get(panel.pad))
            .map(|pad| pad.name.clone().into());
        (tr("Fill Steps").into(), pad)
    }

    /// The two knobs and the row they make.
    pub(crate) fn fill_body(
        &self,
        panel: &FillPanel,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let Some((_, clip, _)) = self.step_clip() else {
            return div().into_any_element();
        };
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
                        let Some(panel) = this.fill() else {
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
                    let Some(panel) = this.fill() else {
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
                .child(crate::widgets::knob_over_name(t, label, value, normalized))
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

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().justify_around().child(every).child(second))
            // The result, one line under the knobs.
            .child(
                div()
                    .text_size(theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .truncate()
                    .child(steps_line(&steps, panel.step, &beats, line_chars())),
            )
            .into_any_element()
    }
}

/// How many characters of the result line fit its room.
fn line_chars() -> usize {
    (LINE_WIDTH / LINE_CHAR) as usize
}

/// The result, never longer than `room` characters. Steps are named as the ruler names beats,
/// with the sixteenth after one that is off the beat: "Steps on 1, 1.1.3, 1.2", or as many
/// as fit and "…". When not even two fit, or a step is between sixteenths, how many:
/// "4 steps"; or "No steps".
fn steps_line(
    steps: &[u64],
    step: u64,
    beats: &[crate::step_grid::BeatMark],
    room: usize,
) -> String {
    const SIXTEENTH: u64 = justice_core::TICKS_PER_QUARTER / 4;
    if steps.is_empty() {
        return tr("No steps").to_owned();
    }
    let count = || tr_plural!("{n} step", "{n} steps", steps.len());
    let names: Option<Vec<String>> = steps
        .iter()
        .map(|n| {
            let tick = n.saturating_sub(1) * step;
            let mark = beats.iter().rev().find(|mark| mark.tick <= tick)?;
            let into = tick - mark.tick;
            if into == 0 {
                Some(crate::beat_labels::name(mark.bar, mark.beat))
            } else {
                into.is_multiple_of(SIXTEENTH)
                    .then(|| format!("{}.{}.{}", mark.bar, mark.beat, into / SIXTEENTH + 1))
            }
        })
        .collect();
    let Some(names) = names else {
        return count();
    };
    let fits = |text: &String| text.chars().count() <= room;
    let all = tr_format!("Steps on {steps}", steps = names.join(", "));
    if fits(&all) {
        return all;
    }
    (2..names.len())
        .rev()
        .map(|named| tr_format!("Steps on {steps} …", steps = names[..named].join(", ")))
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
        // Off the beat: the sixteenth in it.
        assert_eq!(line(&[1, 3, 5]), "Steps on 1, 1.1.3, 1.2");
        assert_eq!(line(&[2]), "Steps on 1.1.2");
        // Between sixteenths (a 1/32 grid): only how many.
        assert_eq!(steps_line(&[1, 2], 120, &beats, line_chars()), "2 steps");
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
        assert_eq!(line(8, room), "Steps on 1, 1.2, 1.3, 1.4, 2 …");
        assert_eq!(line(16, room), "Steps on 1, 1.2, 1.3, 1.4, 2 …");
        for n in [4, 8, 16] {
            assert!(line(n, room).chars().count() <= room);
        }
        // A translation half as long again: fewer names, then only the count.
        let longer = room * 2 / 3;
        assert_eq!(line(8, longer), "Steps on 1, 1.2 …");
        assert_eq!(line(8, 16), "8 steps");
        assert_eq!(line(16, 16), "16 steps");
        for n in [4, 8, 16] {
            assert!(line(n, longer).chars().count() <= longer);
        }
    }
}
