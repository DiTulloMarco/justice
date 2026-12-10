//! The step grid: how a drum track's clip is edited, in place of the piano roll.
//!
//! A row per pad, a column per sixteenth. Click a step to turn it on or off; keep the
//! button down and sweep to paint the same way; scroll over a step to change its velocity
//! (brighter is louder); press a pad's name to hear it. Dropping a sample on a pad's name
//! makes the pad play it. A step is a note on the pad's pitch, one sixteenth long, so a
//! pattern is an ordinary MIDI clip: it moves, loops and undoes like any other.

use crate::{
    app::Workspace,
    arrangement::BoundsCell,
    drag::Dragged,
    region::WorkspaceHandle,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Canvas, Context, MouseButton, MouseMoveEvent, Rgba, ScrollWheelEvent, canvas, div,
    prelude::*, px,
};
use justice_core::{Coalesce, DrumSettings, MidiClip, Note, NoteId, Project, TICKS_PER_QUARTER};
use std::time::{Duration, Instant};

/// Ticks in one step: a sixteenth note.
pub(crate) const STEP_TICKS: u64 = TICKS_PER_QUARTER / 4;
/// Width of the pad names column.
pub(crate) const HEADER_WIDTH: f32 = 132.0;
/// Height of a pad's row.
const ROW_HEIGHT: f32 = 24.0;
/// Height of the step ruler.
const RULER_HEIGHT: f32 = 20.0;
/// Velocity of a new step.
const STEP_VELOCITY: u8 = 100;
/// Velocity change per scroll notch.
const VELOCITY_STEP: i16 = 8;
/// Scrolls over the same step this close together are one undo step.
const WHEEL_COALESCE: Duration = Duration::from_millis(600);

/// The step grid's own state, kept with the piano roll's.
#[derive(Clone, Debug, Default)]
pub(crate) struct StepState {
    /// While the button is down after pressing a step: whether sweeping turns steps on.
    pub paint: Option<bool>,
    /// The last step scrolled, and when: quick scrolls over it are one undo step.
    pub wheel: Option<(usize, usize, Instant)>,
}

/// Number of steps a clip shows: its length in sixteenths, at least one.
pub(crate) fn step_count(length: u64) -> usize {
    length.div_ceil(STEP_TICKS).max(1) as usize
}

/// Notes in a step's cell, by index.
fn in_cell(notes: &[Note], pitch: u8, step: usize) -> impl Iterator<Item = usize> + '_ {
    let start = step as u64 * STEP_TICKS;
    notes.iter().enumerate().filter_map(move |(index, note)| {
        (note.pitch == pitch && (start..start + STEP_TICKS).contains(&note.start_tick))
            .then_some(index)
    })
}

/// The velocity shown in each step of each pad: the loudest note in it.
fn velocities(clip: &MidiClip, drums: &DrumSettings, steps: usize) -> Vec<Vec<Option<u8>>> {
    let mut grid = vec![vec![None; steps]; drums.pads.len()];
    for note in clip.notes.iter() {
        let Some(pad) = drums.pad_for(note.pitch) else {
            continue;
        };
        let step = (note.start_tick / STEP_TICKS) as usize;
        if let Some(cell) = grid[pad].get_mut(step) {
            *cell = Some(cell.map_or(note.velocity, |v: u8| v.max(note.velocity)));
        }
    }
    grid
}

/// The step grid for a drum clip.
#[allow(clippy::too_many_arguments)]
pub(crate) fn view(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: usize,
    clip: &MidiClip,
    drums: &DrumSettings,
    pressed: u128,
    bounds: &BoundsCell,
) -> AnyElement {
    let color = t.track_color(&project.tracks[track]);
    let steps = step_count(clip.length_ticks);
    let per_beat = (project.ticks_per_beat() / STEP_TICKS).max(1) as usize;
    let per_bar = (project.ticks_per_bar() / STEP_TICKS).max(1) as usize;
    let grid = velocities(clip, drums, steps);
    let cell = bounds.0.clone();

    let ruler = div()
        .flex()
        .flex_none()
        .h(px(RULER_HEIGHT))
        .child(
            div()
                .w(px(HEADER_WIDTH))
                .flex_none()
                .px(px(8.0))
                .flex()
                .items_center()
                .text_size(px(10.0))
                .text_color(t.text_muted)
                .child("STEPS"),
        )
        .children((0..steps).map(|step| {
            let label = if step % per_bar == 0 {
                format!("{}", step / per_bar + 1)
            } else if step % per_beat == 0 {
                format!("·{}", (step % per_bar) / per_beat + 1)
            } else {
                String::new()
            };
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .items_end()
                .pb(px(2.0))
                .pl(px(2.0))
                .overflow_hidden()
                .text_size(px(10.0))
                .text_color(if step % per_bar == 0 {
                    t.text
                } else {
                    t.text_muted
                })
                .child(label)
        }));

    let rows = drums.pads.iter().enumerate().map(|(pad, settings)| {
        let lit = pressed & (1 << settings.pitch) != 0;
        let pitch = settings.pitch;
        let has_sample = settings.sample.is_some();
        let accent = t.accent;
        let header = div()
            .id(("pad-name", pad))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .w(px(HEADER_WIDTH))
            .h_full()
            .px(px(8.0))
            .mr(px(2.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(if lit { color } else { t.control })
            .text_size(px(11.0))
            .text_color(if lit { t.on_accent } else { t.text })
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(settings.name.clone()),
            )
            .when(has_sample, |row| {
                row.child(
                    div()
                        .text_size(px(9.0))
                        .text_color(if lit { t.on_accent } else { t.text_muted })
                        .child("SAMPLE"),
                )
            })
            .drag_over::<Dragged>(move |style, dragged, _, _| match dragged {
                Dragged::Sample(_) => style.border_1().border_color(accent),
                Dragged::Plugin(_) => style,
            })
            .on_drop(ws.listener(move |this, dragged: &Dragged, _, cx| {
                if let Dragged::Sample(sample) = dragged {
                    this.set_pad_sample(track, pad, sample, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.audition(Some(pitch));
                    cx.notify();
                }),
            );
        let cells = grid[pad].iter().enumerate().map(|(step, velocity)| {
            let beat_group = (step / per_beat) % 2 == 1;
            let off = if beat_group { t.elevated } else { t.control };
            let fill = velocity.map_or(off, |v| {
                let strength = 0.35 + 0.65 * f32::from(v) / 127.0;
                Rgba {
                    a: strength,
                    ..color
                }
            });
            div()
                .id(("step", pad * 4096 + step))
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .p(px(1.0))
                .on_mouse_down(
                    MouseButton::Left,
                    ws.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.press_step(pad, step, cx);
                    }),
                )
                .on_mouse_move(ws.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.sweep_step(pad, step, cx);
                    }
                }))
                .on_scroll_wheel(ws.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                    let delta = event.delta.pixel_delta(px(20.0)).y;
                    let notches = if delta > px(0.0) { 1 } else { -1 };
                    this.scroll_step(pad, step, notches, cx);
                }))
                .child(
                    div()
                        .size_full()
                        .rounded(theme::RADIUS_SMALL)
                        .bg(fill)
                        .when(step % per_bar == 0, |cell| {
                            cell.border_l_2().border_color(t.border)
                        }),
                )
        });
        div()
            .flex()
            .flex_none()
            .h(px(ROW_HEIGHT))
            .mb(px(2.0))
            .child(header)
            .children(cells)
    });

    div()
        .id("step-grid")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .pr(px(8.0))
        .pl(px(0.0))
        .overflow_y_scroll()
        .on_mouse_up(
            MouseButton::Left,
            ws.listener(|this, _, _, cx| this.end_step_paint(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            ws.listener(|this, _, _, cx| this.end_step_paint(cx)),
        )
        .child(
            canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(ruler)
        .children(rows)
        .into_any_element()
}

/// The step under the playhead, highlighted over the grid during playback.
pub(crate) fn overlay(
    t: &Theme,
    tick: f64,
    clip: Option<(u64, u64)>,
    playing: bool,
    bounds: &BoundsCell,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let color = Rgba { a: 0.18, ..t.text };
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let (Some(bounds), Some((start, length))) = (cell.get(), clip) else {
                return;
            };
            let offset = tick - start as f64;
            if !playing || offset < 0.0 || offset >= length as f64 {
                return;
            }
            let steps = step_count(length);
            let width = f32::from(bounds.size.width) - HEADER_WIDTH - 8.0;
            let step_width = width / steps as f32;
            let step = (offset / STEP_TICKS as f64).floor() as f32;
            let x = HEADER_WIDTH + step * step_width;
            window.paint_quad(gpui::fill(
                gpui::Bounds::new(
                    bounds.origin + gpui::point(px(x), px(RULER_HEIGHT)),
                    gpui::size(px(step_width), bounds.size.height - px(RULER_HEIGHT)),
                ),
                color,
            ));
        },
    )
}

impl Workspace {
    /// The open clip, its track's index and its drum settings, when it is a drum clip.
    pub(crate) fn step_clip(&self) -> Option<(usize, &MidiClip, &DrumSettings)> {
        let (index, clip) = self.piano_clip()?;
        let drums = self.project.tracks[index].instrument.as_ref()?.drums()?;
        Some((index, clip, drums))
    }

    /// Sets a step on or off; false if it already was.
    fn set_step(
        &mut self,
        pad: usize,
        step: usize,
        on: bool,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some((_, clip, drums)) = self.step_clip() else {
            return false;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return false;
        };
        let mut notes = clip.notes.as_ref().clone();
        let found: Vec<usize> = in_cell(&notes, pitch, step).collect();
        // Already as asked: on with a note there, or off with none.
        if on != found.is_empty() {
            return false;
        }
        if on {
            let id = NoteId::new(std::sync::Arc::make_mut(&mut self.project).alloc_id());
            notes.push(Note::new(
                id,
                pitch,
                STEP_VELOCITY,
                step as u64 * STEP_TICKS,
                STEP_TICKS,
            ));
            notes.sort_by_key(|note| (note.start_tick, note.pitch));
        } else {
            for index in found.into_iter().rev() {
                notes.remove(index);
            }
        }
        self.set_piano_notes(notes, "Edit Steps", coalesce, cx)
    }

    /// A press on a step: flips it, and sweeping with the button down sets others the same.
    fn press_step(&mut self, pad: usize, step: usize, cx: &mut Context<'_, Self>) {
        let Some((_, clip, drums)) = self.step_clip() else {
            return;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return;
        };
        let on = in_cell(&clip.notes, pitch, step).next().is_none();
        self.piano.steps.paint = Some(on);
        self.set_step(pad, step, on, Coalesce::No, cx);
        if on {
            self.audition(Some(pitch));
        }
        cx.notify();
    }

    fn sweep_step(&mut self, pad: usize, step: usize, cx: &mut Context<'_, Self>) {
        if let Some(on) = self.piano.steps.paint {
            self.set_step(pad, step, on, Coalesce::WithPrevious, cx);
        }
    }

    fn end_step_paint(&mut self, cx: &mut Context<'_, Self>) {
        self.piano.steps.paint = None;
        self.audition(None);
        cx.notify();
    }

    /// Scrolling over a step makes it louder or softer.
    fn scroll_step(&mut self, pad: usize, step: usize, notches: i16, cx: &mut Context<'_, Self>) {
        let Some((_, clip, drums)) = self.step_clip() else {
            return;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return;
        };
        let mut notes = clip.notes.as_ref().clone();
        let found: Vec<usize> = in_cell(&notes, pitch, step).collect();
        if found.is_empty() {
            return;
        }
        for index in found {
            let velocity = i16::from(notes[index].velocity) + notches * VELOCITY_STEP;
            notes[index].velocity = velocity.clamp(1, 127) as u8;
        }
        let now = Instant::now();
        let coalesce = match self.piano.steps.wheel {
            Some((p, s, last)) if p == pad && s == step && now - last < WHEEL_COALESCE => {
                Coalesce::WithPrevious
            }
            _ => Coalesce::No,
        };
        self.piano.steps.wheel = Some((pad, step, now));
        self.set_piano_notes(notes, "Set Velocity", coalesce, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{ClipId, DrumSound};
    use std::sync::Arc;

    #[test]
    fn steps_cover_the_clip_in_sixteenths() {
        assert_eq!(step_count(0), 1);
        assert_eq!(step_count(STEP_TICKS * 32), 32);
        assert_eq!(step_count(STEP_TICKS * 32 + 1), 33);
    }

    #[test]
    fn each_pad_shows_the_loudest_note_in_each_step() {
        let drums = DrumSettings::default();
        let kick = DrumSound::Kick.pitch();
        let mut clip = MidiClip::new(ClipId::new(1), "Pattern", 0, STEP_TICKS * 16);
        clip.notes = Arc::new(vec![
            Note::new(NoteId::new(2), kick, 60, 0, STEP_TICKS),
            Note::new(NoteId::new(3), kick, 90, 10, STEP_TICKS),
            Note::new(NoteId::new(4), kick, 70, STEP_TICKS * 4, STEP_TICKS),
            Note::new(NoteId::new(5), 99, 70, 0, STEP_TICKS),
        ]);
        let grid = velocities(&clip, &drums, 16);
        assert_eq!(grid[0][0], Some(90));
        assert_eq!(grid[0][4], Some(70));
        assert_eq!(grid[0][1], None);
        assert!(grid[1..].iter().all(|row| row.iter().all(Option::is_none)));
    }
}
