//! The step sequencer: how a drum track's clip is edited. A panel of its own (F8), with its
//! own open clip, so a drum pattern and a melody can be edited side by side.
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
    help::Help as _,
    panels::PanelId,
    piano_roll::Target,
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, App, Canvas, Context, MouseButton, MouseMoveEvent, Rgba, ScrollWheelEvent, Window,
    canvas, div, prelude::*, px,
};
use justice_core::{
    ClipId, Coalesce, DrumSettings, MidiClip, Note, NoteId, Project, TICKS_PER_QUARTER, TrackId,
};
use justice_i18n::{msg, tr};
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

/// The sequencer panel's state: the clip it shows, and its gestures.
#[derive(Default)]
pub(crate) struct Sequencer {
    pub target: Option<Target>,
    pub steps: StepState,
    pub bounds: BoundsCell,
}

/// Props of the sequencer region.
#[derive(Clone, PartialEq)]
pub(crate) struct SequencerProps {
    pub project: ProjectRef,
    pub target: Option<Target>,
    /// Pitches sounding, one bit each: their pads light up.
    pub pressed: u128,
    pub bounds: BoundsCell,
}

impl Props for SequencerProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let found = self.target.and_then(|target| {
            let index = self
                .project
                .tracks
                .iter()
                .position(|track| track.id == target.track)?;
            let clip = self.project.midi_clip(target.track, target.clip)?;
            let drums = self.project.tracks[index].instrument.as_ref()?.drums()?;
            Some((index, clip, drums))
        });
        match found {
            Some((index, clip, drums)) => view(
                t,
                ws,
                &self.project,
                index,
                clip,
                drums,
                self.pressed,
                &self.bounds,
            ),
            None => div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child(tr("Double-click a drum track's clip to edit its steps."))
                .into_any_element(),
        }
    }
}

/// The step grid's gesture state.
#[derive(Clone, Debug, Default)]
pub(crate) struct StepState {
    /// While the button is down after pressing a step: whether sweeping turns steps on.
    pub paint: Option<bool>,
    /// The step the sweep was last on: a quick one skips some, which are filled in.
    pub last: Option<(usize, usize)>,
    /// The last step scrolled, and when: quick scrolls over it are one undo step.
    pub wheel: Option<(usize, usize, Instant)>,
}

/// The help bar's text over the steps, as `press_step`, `sweep_step` and `scroll_step` do.
const STEPS_HELP: &str = msg(
    "Steps: click one to set or clear it (it plays), drag across to set or clear the others \
     alike; scroll over a set step for its velocity",
);

/// How much of the text colour shades every other beat's empty steps.
const BEAT_SHADE: f32 = 0.12;

/// The steps in a beat as a musician counts it, for the sequencer's shading and labels
/// only: in compound time (6/8, 9/8, 12/8) a beat is a dotted quarter, three of the
/// denominator's `per_beat` steps; elsewhere (3/8, 5/8, 7/8, 3/4, 4/4) it is `per_beat`.
fn counted_beat(numerator: u8, denominator: u8, per_beat: usize) -> usize {
    if denominator == 8 && numerator > 3 && numerator.is_multiple_of(3) {
        per_beat * 3
    } else {
        per_beat
    }
}

/// Whether `step` is in a shaded beat: the second, fourth… of each bar's beats, so a bar
/// always starts unshaded (an odd count of beats, as 3/4, shades the second only).
fn shaded(step: usize, per_beat: usize, per_bar: usize) -> bool {
    let in_bar = step % per_bar.max(1);
    (in_bar / per_beat.max(1)) % 2 == 1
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
    let per_beat = counted_beat(
        project.time_signature.numerator(),
        project.time_signature.denominator(),
        (project.ticks_per_beat() / STEP_TICKS).max(1) as usize,
    );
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
                .child(tr("STEPS")),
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
                        .child(tr("SAMPLE")),
                )
            })
            .drag_over::<Dragged>(move |style, dragged, _, _| match dragged {
                Dragged::Sample(_) => style.border_1().border_color(accent),
                Dragged::Plugin(_) | Dragged::Hosted(_) => style,
            })
            .on_drop(ws.listener(move |this, dragged: &Dragged, _, cx| {
                if let Dragged::Sample(sample) = dragged {
                    this.set_pad_sample(track, pad, sample, cx);
                }
            }))
            .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                style.border_1().border_color(accent)
            })
            .on_drop(
                ws.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                    if let Some(sample) = this.first_dropped_sample(paths.paths(), cx) {
                        this.set_pad_sample(track, pad, &sample, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.audition(Some(pitch));
                    cx.notify();
                }),
            );
        let cells = grid[pad].iter().enumerate().map(|(step, velocity)| {
            // Every other beat shaded, so the beats show at a glance: a step of text over the
            // control colour reads on light themes and dark alike, and stays well under a
            // lit step.
            let off = if shaded(step, per_beat, per_bar) {
                crate::widgets::mix_over(t.control, t.text, BEAT_SHADE)
            } else {
                t.control
            };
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
            // One text for a row's cells: a hitbox each would cost every cell a listener.
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .help(tr(STEPS_HELP))
                    .children(cells),
            )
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

/// The steps (pad, step) a sweep crossed on its straight way `from` one `to` another, without
/// the first.
fn steps_between(from: (usize, usize), to: (usize, usize)) -> Vec<(usize, usize)> {
    let far = from.0.abs_diff(to.0).max(from.1.abs_diff(to.1));
    let along = |a: usize, b: usize, n: usize| {
        let part = (b as f64 - a as f64) * n as f64 / far as f64;
        (a as f64 + part).round() as usize
    };
    (1..=far)
        .map(|n| (along(from.0, to.0, n), along(from.1, to.1, n)))
        .collect()
}

impl Workspace {
    /// The open clip, its track's index and its drum settings, when it is a drum clip.
    pub(crate) fn step_clip(&self) -> Option<(usize, &MidiClip, &DrumSettings)> {
        let target = self.sequencer.target?;
        let index = self
            .project
            .tracks
            .iter()
            .position(|track| track.id == target.track)?;
        let clip = self.project.midi_clip(target.track, target.clip)?;
        let drums = self.project.tracks[index].instrument.as_ref()?.drums()?;
        Some((index, clip, drums))
    }

    /// Opens a clip where it is edited: a drum track's in the step sequencer, any other in
    /// the piano roll.
    pub(crate) fn open_clip(&mut self, track: TrackId, clip: ClipId, cx: &mut Context<'_, Self>) {
        let audio = self.project.track(track).is_some_and(|t| {
            t.clips
                .iter()
                .any(|c| c.id() == clip && matches!(c, justice_core::Clip::Audio(_)))
        });
        if audio {
            self.open_audio_editor(track, clip, cx);
            return;
        }
        let drums = self
            .project
            .track(track)
            .and_then(|track| track.instrument.as_ref())
            .and_then(justice_core::Instrument::drums)
            .is_some();
        if drums {
            self.open_sequencer(track, clip, cx);
        } else {
            self.open_piano_roll(track, clip, cx);
        }
    }

    /// Shows a drum clip in the step sequencer, with the dock tall enough for its pads.
    pub(crate) fn open_sequencer(
        &mut self,
        track: TrackId,
        clip: ClipId,
        cx: &mut Context<'_, Self>,
    ) {
        if self.project.midi_clip(track, clip).is_none() {
            return;
        }
        self.sequencer.target = Some(Target { track, clip });
        let pads = self
            .project
            .track(track)
            .and_then(|track| track.instrument.as_ref())
            .and_then(justice_core::Instrument::drums)
            .map_or(8, |drums| drums.pads.len());
        // Tab strip, ruler and every pad, within under half the window.
        let wanted = 30.0 + RULER_HEIGHT + pads as f32 * (ROW_HEIGHT + 2.0) + 24.0;
        let roomy = wanted.min((self.viewport_height * 0.45).min(self.viewport_height - 200.0));
        let tab = PanelId::Sequencer;
        let height = self
            .dock_heights
            .get(&tab)
            .copied()
            .unwrap_or(0.0)
            .max(roomy);
        self.dock_heights.insert(tab, height);
        self.panels.show(tab);
        cx.notify();
    }

    /// Replaces the sequencer clip's notes as one edit.
    fn set_step_notes(
        &mut self,
        notes: Vec<Note>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(target) = self.sequencer.target else {
            return false;
        };
        self.set_clip_notes(target, notes, label, coalesce, cx)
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
        self.set_step_notes(notes, msg("Edit Steps"), coalesce, cx)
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
        self.sequencer.steps.paint = Some(on);
        self.sequencer.steps.last = Some((pad, step));
        self.set_step(pad, step, on, Coalesce::No, cx);
        if on {
            self.audition(Some(pitch));
        }
        cx.notify();
    }

    fn sweep_step(&mut self, pad: usize, step: usize, cx: &mut Context<'_, Self>) {
        let Some(on) = self.sequencer.steps.paint else {
            return;
        };
        let from = self.sequencer.steps.last.replace((pad, step));
        for (pad, step) in steps_between(from.unwrap_or((pad, step)), (pad, step)) {
            self.set_step(pad, step, on, Coalesce::WithPrevious, cx);
        }
    }

    /// With no pattern open, the sequencer shows the selected drum track's: the clip at the
    /// playhead, else its first.
    pub(crate) fn aim_sequencer(&mut self, position: f64) {
        if !self.panels.is_visible(PanelId::Sequencer) || self.step_clip().is_some() {
            return;
        }
        let Some(track) = self
            .selected_track
            .and_then(|at| self.project.tracks.get(at))
        else {
            return;
        };
        let drums = track.instrument.as_ref().and_then(|i| i.drums());
        let patterns = || {
            track
                .clips
                .iter()
                .filter(|clip| matches!(clip, justice_core::Clip::Midi(_)))
        };
        let here = |clip: &&justice_core::Clip| {
            (clip.start_tick() as f64..clip.end_tick() as f64).contains(&position)
        };
        if drums.is_some()
            && let Some(clip) = patterns().find(here).or_else(|| patterns().next())
        {
            self.sequencer.target = Some(Target {
                track: track.id,
                clip: clip.id(),
            });
        }
    }

    fn end_step_paint(&mut self, cx: &mut Context<'_, Self>) {
        self.sequencer.steps.paint = None;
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
        let coalesce = match self.sequencer.steps.wheel {
            Some((p, s, last)) if p == pad && s == step && now - last < WHEEL_COALESCE => {
                Coalesce::WithPrevious
            }
            _ => Coalesce::No,
        };
        self.sequencer.steps.wheel = Some((pad, step, now));
        self.set_step_notes(notes, msg("Set Velocity"), coalesce, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_sweep_fills_in_the_steps_it_skipped() {
        assert_eq!(steps_between((2, 1), (2, 4)), [(2, 2), (2, 3), (2, 4)]);
        assert_eq!(steps_between((2, 4), (2, 2)), [(2, 3), (2, 2)]);
        assert_eq!(steps_between((0, 0), (1, 2)).last(), Some(&(1, 2)));
        assert!(steps_between((3, 3), (3, 3)).is_empty());
    }
    use justice_core::{ClipId, DrumSound};
    use std::sync::Arc;

    #[test]
    fn compound_time_counts_dotted_quarters() {
        // Eighths are 2 sixteenth steps.
        assert_eq!(counted_beat(6, 8, 2), 6);
        assert_eq!(counted_beat(9, 8, 2), 6);
        assert_eq!(counted_beat(12, 8, 2), 6);
        for (n, d, per) in [(3, 8, 2), (5, 8, 2), (7, 8, 2), (3, 4, 4), (4, 4, 4)] {
            assert_eq!(counted_beat(n, d, per), per, "{n}/{d}");
        }
        // 6/8: a bar of 12 steps is two shaded groups of six, the second shaded.
        let bar: Vec<bool> = (0..12).map(|step| shaded(step, 6, 12)).collect();
        assert_eq!(bar, [[false; 6], [true; 6]].concat());
    }

    #[test]
    fn every_other_beat_is_shaded_and_each_bar_starts_plain() {
        // 4/4 in sixteenths: beats 2 and 4.
        let four: Vec<bool> = (0..16).map(|step| shaded(step, 4, 16)).collect();
        assert_eq!(
            four,
            [[false; 4], [true; 4], [false; 4], [true; 4]].concat()
        );
        // 3/4: the second beat only, and the next bar plain again.
        let three: Vec<bool> = (0..16).map(|step| shaded(step, 4, 12)).collect();
        assert_eq!(three[4..8], [true; 4]);
        assert!(!three[8] && !three[12]);
    }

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
