//! The audio clip editor: Ableton's clip view for audio, in the bottom dock.
//!
//! Double-clicking an audio clip shows its whole file here, large. The part the clip plays
//! is lit, the rest shaded; a marker at each end of it drags to change where the clip starts
//! and ends in the file. The clip's gain is a slider on the left, and its volume line is
//! drawn over the waveform: press on the line to add a point and drag it, drag a point to
//! move it, double-click a point to remove it.

use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    piano_roll::Target,
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    waveform::{Peaks, WaveColors, Waveforms},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, Canvas, ClickEvent, Context, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Rgba, Window, canvas, div, fill, point, prelude::*, px, quad, size,
};
use justice_core::{
    AudioClip, Clip, ClipId, Coalesce, GAIN_POINT_CEILING_DB, GAIN_POINT_FLOOR_DB, GainPoint,
    PITCH_RANGE_SEMITONES, Project, STRETCH_RANGE, TICKS_PER_QUARTER,
};
use std::sync::Arc;

/// Height of the strip over the waveform that holds the markers' tabs.
const MARKER_STRIP: f32 = 16.0;
/// Room around the waveform.
const PAD: f32 = 10.0;
/// Width of the controls column.
const CONTROLS_WIDTH: f32 = 190.0;
/// Pointer distance that grabs a marker, a volume point or the volume line.
const GRAB: f32 = 6.0;
/// The shortest a clip can be made by its markers, in seconds.
const SHORTEST: f64 = 0.01;
/// Clip gain range, in dB.
pub(crate) const GAIN_RANGE: (f32, f32) = (-60.0, 12.0);

/// The editor's state: the clip it shows and where its canvas is.
#[derive(Default)]
pub(crate) struct AudioEditor {
    pub target: Option<Target>,
    pub bounds: BoundsCell,
}

/// What a drag in the editor is changing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioDrag {
    /// Where the clip starts in its file.
    Start,
    /// Where it ends.
    End,
    /// A point of the volume line, by index.
    Point(usize),
    /// A knob, from the pointer's y and the knob's travel (0..=1) at the press.
    Knob {
        knob: ClipKnob,
        from_y: f32,
        from: f32,
    },
}

/// The clip editor's knobs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipKnob {
    /// Clip gain, dB.
    Gain,
    /// Pitch shift, semitones.
    Pitch,
    /// Stretch, times the file's length.
    Stretch,
}

impl ClipKnob {
    fn label(self) -> &'static str {
        match self {
            Self::Gain => "Clip Gain",
            Self::Pitch => "Clip Pitch",
            Self::Stretch => "Clip Stretch",
        }
    }

    /// The knob's value on a clip.
    fn get(self, clip: &AudioClip) -> f64 {
        match self {
            Self::Gain => f64::from(clip.gain_db),
            Self::Pitch => f64::from(clip.pitch_semitones),
            Self::Stretch => clip.stretch,
        }
    }

    /// Its travel (0..=1) at `value`. Stretch is logarithmic: ×1 is in the middle.
    fn normalized(self, value: f64) -> f32 {
        let (low, high) = (GAIN_RANGE.0 as f64, GAIN_RANGE.1 as f64);
        let reach = f64::from(PITCH_RANGE_SEMITONES);
        let (shortest, longest) = STRETCH_RANGE;
        (match self {
            Self::Gain => (value - low) / (high - low),
            Self::Pitch => (value + reach) / (2.0 * reach),
            Self::Stretch => (value / shortest).ln() / (longest / shortest).ln(),
        }) as f32
    }

    /// The value at a travel, rounded: gain to 0.1 dB, pitch to semitones (tenths when
    /// `fine`), stretch to hundredths.
    fn value(self, normalized: f32, fine: bool) -> f64 {
        let n = f64::from(normalized.clamp(0.0, 1.0));
        let (low, high) = (GAIN_RANGE.0 as f64, GAIN_RANGE.1 as f64);
        let reach = f64::from(PITCH_RANGE_SEMITONES);
        let (shortest, longest) = STRETCH_RANGE;
        match self {
            Self::Gain => ((low + n * (high - low)) * 10.0).round() / 10.0,
            Self::Pitch => {
                let steps = if fine { 10.0 } else { 1.0 };
                ((-reach + n * 2.0 * reach) * steps).round() / steps
            }
            Self::Stretch => ((shortest * (longest / shortest).powf(n)) * 100.0).round() / 100.0,
        }
    }

    /// What a double-click gives back.
    fn neutral(self) -> f64 {
        match self {
            Self::Gain | Self::Pitch => 0.0,
            Self::Stretch => 1.0,
        }
    }

    fn text(self, value: f64) -> String {
        match self {
            Self::Gain => format!("{value:+.1} dB"),
            Self::Pitch if value.fract() == 0.0 => format!("{value:+.0} st"),
            Self::Pitch => format!("{value:+.1} st"),
            Self::Stretch => format!("×{value:.2}"),
        }
    }

    /// Sets the value on a clip. Stretching keeps the clip's part of the file: its length
    /// and its volume points scale with it.
    fn set(self, clip: &mut AudioClip, value: f64) {
        match self {
            Self::Gain => clip.gain_db = value as f32,
            Self::Pitch => clip.pitch_semitones = value as f32,
            Self::Stretch => {
                let factor = value / clip.stretch;
                clip.stretch = value;
                clip.length_ticks = ((clip.length_ticks as f64 * factor).round() as u64).max(1);
                for point in &mut clip.gain_points {
                    point.tick = (point.tick as f64 * factor).round() as u64;
                }
                clip.gain_points.dedup_by_key(|point| point.tick);
            }
        }
    }
}

/// Pixels of vertical drag that sweep a knob's whole travel (Shift: five times as many).
const KNOB_TRAVEL: f32 = 200.0;

/// A knob of the clip editor: drag up or down, double-click for its neutral value.
fn clip_knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    audio: &AudioClip,
    knob: ClipKnob,
) -> impl IntoElement {
    let value = knob.get(audio);
    let normalized = knob.normalized(value);
    let id = audio.id;
    let name = match knob {
        ClipKnob::Gain => "Gain",
        ClipKnob::Pitch => "Pitch",
        ClipKnob::Stretch => "Stretch",
    };
    div()
        .id(name)
        .cursor(gpui::CursorStyle::ResizeUpDown)
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if event.click_count >= 2 {
                    this.edit_audio_clip(id, knob.label(), Coalesce::No, cx, |a| {
                        knob.set(a, knob.neutral());
                    });
                    return;
                }
                this.drag = Some(Drag::Audio {
                    what: AudioDrag::Knob {
                        knob,
                        from_y: f32::from(event.position.y),
                        from: normalized,
                    },
                    committed: false,
                });
            }),
        )
        .child(widgets::knob(
            t,
            name,
            knob.text(value),
            normalized,
            knob != ClipKnob::Gain,
        ))
}

/// Props of the editor region.
#[derive(Clone, PartialEq)]
pub(crate) struct AudioEditorProps {
    pub project: ProjectRef,
    pub target: Option<Target>,
    pub waveforms: Waveforms,
    pub bounds: BoundsCell,
}

/// Frames of the file per tick at the project's tempo.
fn frames_per_tick(project: &Project) -> f64 {
    project.sample_rate.as_f64() * 60.0 / (project.tempo.bpm() * TICKS_PER_QUARTER as f64)
}

/// The clip a target names, and its track's colour.
fn find(project: &Project, target: Target) -> Option<(&AudioClip, usize)> {
    let index = project.tracks.iter().position(|t| t.id == target.track)?;
    project.tracks[index]
        .clips
        .iter()
        .find_map(|clip| match clip {
            Clip::Audio(audio) if audio.id == target.clip => Some(audio),
            _ => None,
        })
        .map(|audio| (audio, index))
}

/// Where things are in the editor's canvas.
#[derive(Clone, Copy)]
struct Geometry {
    left: f32,
    width: f32,
    /// The marker strip's top, the waveform's top and bottom.
    strip: f32,
    top: f32,
    bottom: f32,
    frames: f64,
}

impl Geometry {
    fn new(bounds: Bounds<Pixels>, frames: usize) -> Self {
        let left = f32::from(bounds.left()) + PAD;
        let width = (f32::from(bounds.size.width) - 2.0 * PAD).max(1.0);
        let strip = f32::from(bounds.top()) + 6.0;
        Self {
            left,
            width,
            strip,
            top: strip + MARKER_STRIP,
            bottom: f32::from(bounds.bottom()) - PAD,
            frames: frames.max(1) as f64,
        }
    }

    fn x_of(&self, frame: f64) -> f32 {
        self.left + (frame / self.frames) as f32 * self.width
    }

    fn frame_at(&self, x: f32) -> f64 {
        (f64::from((x - self.left) / self.width) * self.frames).clamp(0.0, self.frames)
    }

    fn level_y(&self, db: f32) -> f32 {
        crate::clips::level_y(db, self.top, self.bottom)
    }

    fn level_at(&self, y: f32) -> f32 {
        crate::clips::y_level(y, self.top, self.bottom)
    }
}

impl Props for AudioEditorProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let found = self.target.and_then(|target| find(&self.project, target));
        let Some((audio, index)) = found else {
            return div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(t.text_muted)
                .child("Double-click an audio clip to edit it here.")
                .into_any_element();
        };
        let audio = audio.clone();
        let track = &self.project.tracks[index];
        let color = t.track_color(track);
        let peaks = self.waveforms.0.get(&audio.source).cloned().flatten();
        let fpt = frames_per_tick(&self.project) / audio.stretch;
        div()
            .flex()
            .size_full()
            .child(controls(t, ws, &audio, peaks.as_deref(), fpt))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        ws.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.press_audio_editor(event, cx);
                        }),
                    )
                    .child(wave_canvas(t, &audio, peaks, color, fpt, &self.bounds)),
            )
            .into_any_element()
    }
}

/// The left column: the file, the clip's part of it, its gain.
fn controls(
    t: &Theme,
    ws: &WorkspaceHandle,
    audio: &AudioClip,
    peaks: Option<&Peaks>,
    fpt: f64,
) -> impl IntoElement {
    let file = std::path::Path::new(&audio.source).file_name().map_or_else(
        || audio.source.clone(),
        |n| n.to_string_lossy().into_owned(),
    );
    let seconds = |frames: f64, rate: f64| frames / rate.max(1.0);
    let info = peaks.map(|peaks| {
        let rate = f64::from(peaks.rate);
        let length = audio.length_ticks as f64 * fpt;
        format!(
            "Plays {:.2} s from {:.2} s, of {:.2} s",
            seconds(length, rate),
            seconds(audio.offset_frames as f64, rate),
            peaks.seconds(),
        )
    });
    let shaped = !audio.gain_points.is_empty();
    let id = audio.id;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(CONTROLS_WIDTH))
        .h_full()
        .p(px(PAD))
        .gap(px(6.0))
        .border_r_1()
        .border_color(t.border)
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text)
                .truncate()
                .child(file),
        )
        .children(info.map(|info| {
            div()
                .text_size(px(10.0))
                .text_color(t.text_muted)
                .child(info)
        }))
        .child(
            div()
                .mt(px(6.0))
                .flex()
                .justify_between()
                .child(clip_knob(t, ws, audio, ClipKnob::Gain))
                .child(clip_knob(t, ws, audio, ClipKnob::Pitch))
                .child(clip_knob(t, ws, audio, ClipKnob::Stretch)),
        )
        .child(
            div()
                .id("audio-reset-volume")
                .mt(px(8.0))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(theme::RADIUS)
                .bg(t.control)
                .border_1()
                .border_color(t.border)
                .cursor_pointer()
                .hover({
                    let hover = t.elevated;
                    move |style| style.bg(hover)
                })
                .text_size(px(11.0))
                .text_color(t.text)
                .child("Reset volume line")
                .when(!shaped, |button| button.opacity(0.5))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit_audio_clip(id, "Reset Volume", Coalesce::No, cx, |a| {
                        a.gain_points.clear();
                    });
                })),
        )
        .child(div().flex_1())
        .child(div().text_size(px(10.0)).text_color(t.text_disabled).child(
            "Drag the markers to choose the part that plays. On the line: press to \
                     add a point, drag to move it, double-click to remove it.",
        ))
}

/// The file's waveform with the clip's part lit, its markers and its volume line.
fn wave_canvas(
    t: &Theme,
    audio: &AudioClip,
    peaks: Option<Arc<Peaks>>,
    color: Rgba,
    fpt: f64,
    bounds: &BoundsCell,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let audio = audio.clone();
    let t = t.clone();
    canvas(
        move |bounds, _, _| cell.set(Some(bounds)),
        move |bounds, (), window, _| {
            window.paint_quad(fill(bounds, t.canvas));
            let Some(peaks) = &peaks else {
                return;
            };
            let g = Geometry::new(bounds, peaks.frames);
            let wave = Bounds::from_corners(
                point(px(g.left), px(g.top)),
                point(px(g.left + g.width), px(g.bottom)),
            );
            window.paint_quad(fill(wave, widgets::mix_over(t.canvas, color, 0.22)));
            let frames_per_px = g.frames / f64::from(g.width);
            crate::waveform::paint_with_gain(
                window,
                wave,
                peaks,
                0.0,
                frames_per_px,
                WaveColors::on(color),
                &|x| {
                    let frame = f64::from(x) * frames_per_px - audio.offset_frames as f64;
                    audio.level_at((frame / fpt).max(0.0))
                },
            );
            // The part the clip plays, lit; the rest shaded.
            let start = audio.offset_frames as f64;
            let end = (start + audio.length_ticks as f64 * fpt).min(g.frames);
            let (x0, x1) = (g.x_of(start), g.x_of(end));
            let shade = Rgba { a: 0.6, ..t.canvas };
            let span = |from: f32, to: f32| {
                Bounds::from_corners(point(px(from), px(g.top)), point(px(to), px(g.bottom)))
            };
            window.paint_quad(fill(span(g.left, x0), shade));
            window.paint_quad(fill(span(x1, g.left + g.width), shade));
            // The markers: a line down the waveform and a tab in the strip above.
            for (x, is_start) in [(x0, true), (x1, false)] {
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(x - 1.0), px(g.strip)),
                        size(px(2.0), px(g.bottom - g.strip)),
                    ),
                    t.accent,
                ));
                let tab = if is_start {
                    Bounds::new(
                        point(px(x - 1.0), px(g.strip)),
                        size(px(12.0), px(MARKER_STRIP - 3.0)),
                    )
                } else {
                    Bounds::new(
                        point(px(x - 11.0), px(g.strip)),
                        size(px(12.0), px(MARKER_STRIP - 3.0)),
                    )
                };
                window.paint_quad(quad(
                    tab,
                    px(2.0),
                    t.accent,
                    px(0.0),
                    gpui::transparent_black(),
                    gpui::BorderStyle::default(),
                ));
            }
            // The volume line across the clip's part, and its points.
            let flat = audio.gain_points.is_empty() && audio.gain_db.abs() < 0.05;
            let line = Rgba {
                a: if flat { 0.45 } else { 0.95 },
                ..t.text
            };
            let mut last: Option<f32> = None;
            let from = x0.floor() as i32;
            let to = x1.ceil() as i32;
            for column in from..to {
                let frame = g.frame_at(column as f32 + 0.5) - start;
                let y = g.level_y(audio.level_db_at((frame / fpt).max(0.0)));
                let (low, high) = last.map_or((y, y), |p| (p.min(y), p.max(y)));
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(column as f32), px(low - 0.75)),
                        size(px(1.0), px(high - low + 1.5)),
                    ),
                    line,
                ));
                last = Some(y);
            }
            for point_at in &audio.gain_points {
                let x = g.x_of(start + point_at.tick as f64 * fpt);
                let y = g.level_y(point_at.db + audio.gain_db);
                window.paint_quad(quad(
                    Bounds::new(point(px(x - 4.0), px(y - 4.0)), size(px(8.0), px(8.0))),
                    px(4.0),
                    t.text,
                    px(1.5),
                    t.canvas,
                    gpui::BorderStyle::default(),
                ));
            }
        },
    )
    .size_full()
}

/// Where the playhead is in the editor, over its cached waveform.
pub(crate) fn overlay(
    t: &Theme,
    tick: f64,
    clip: Option<(u64, u64, u64)>,
    frames: Option<usize>,
    fpt: f64,
    bounds: &BoundsCell,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let color = t.record;
    canvas(
        |_, _, _| {},
        move |_, (), window, cx| {
            let (Some(bounds), Some((start, length, offset)), Some(frames)) =
                (cell.get(), clip, frames)
            else {
                return;
            };
            if tick < start as f64 || tick >= (start + length) as f64 {
                return;
            }
            let g = Geometry::new(bounds, frames);
            let x = g.x_of(offset as f64 + (tick - start as f64) * fpt);
            widgets::paint_playhead(
                window,
                cx,
                px(x.floor()),
                px(g.strip),
                px(g.bottom - g.strip),
                color,
            );
        },
    )
}

impl Workspace {
    /// Shows an audio clip in the editor.
    pub(crate) fn open_audio_editor(
        &mut self,
        track: justice_core::TrackId,
        clip: ClipId,
        cx: &mut Context<'_, Self>,
    ) {
        self.audio_editor.target = Some(Target { track, clip });
        let tab = crate::panels::PanelId::AudioClip;
        let roomy = (self.viewport_height * 0.35).min(self.viewport_height - 200.0);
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

    /// The clip the editor shows, with its file's waveform.
    fn audio_editor_clip(&self) -> Option<(AudioClip, Arc<Peaks>)> {
        let (audio, _) = find(&self.project, self.audio_editor.target?)?;
        let peaks = self.waveforms.0.get(&audio.source).cloned().flatten()?;
        Some((audio.clone(), peaks))
    }

    /// The playhead overlay's inputs: the clip's start, length and offset, the file's
    /// frames, frames per tick.
    pub(crate) fn audio_editor_playhead(&self) -> (Option<(u64, u64, u64)>, Option<usize>, f64) {
        let fpt = frames_per_tick(&self.project);
        match self.audio_editor_clip() {
            Some((audio, peaks)) => (
                Some((audio.start_tick, audio.length_ticks, audio.offset_frames)),
                Some(peaks.frames),
                fpt / audio.stretch,
            ),
            None => (None, None, fpt),
        }
    }

    /// A press on the editor's waveform: a marker, a volume point, or the volume line.
    fn press_audio_editor(&mut self, event: &MouseDownEvent, cx: &mut Context<'_, Self>) {
        let (Some(bounds), Some((audio, peaks))) =
            (self.audio_editor.bounds.0.get(), self.audio_editor_clip())
        else {
            return;
        };
        let g = Geometry::new(bounds, peaks.frames);
        let fpt = frames_per_tick(&self.project) / audio.stretch;
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let start = audio.offset_frames as f64;
        let end = (start + audio.length_ticks as f64 * fpt).min(g.frames);
        let (x0, x1) = (g.x_of(start), g.x_of(end));
        let begin = |this: &mut Self, what: AudioDrag| {
            this.drag = Some(Drag::Audio {
                what,
                committed: false,
            });
        };
        // The markers: their lines anywhere, nearest first.
        let to_start = (x - x0).abs();
        let to_end = (x - x1).abs();
        let on_point = audio.gain_points.iter().position(|p| {
            let px_ = g.x_of(start + p.tick as f64 * fpt);
            let py = g.level_y(p.db + audio.gain_db);
            (px_ - x).abs() <= GRAB && (py - y).abs() <= GRAB
        });
        if on_point.is_none() && (y < g.top || to_start.min(to_end) <= GRAB) {
            begin(
                self,
                if to_start <= to_end {
                    AudioDrag::Start
                } else {
                    AudioDrag::End
                },
            );
            cx.notify();
            return;
        }
        if !(x0..=x1).contains(&x) || y < g.top || y > g.bottom {
            return;
        }
        let into = ((g.frame_at(x) - start) / fpt).clamp(0.0, audio.length_ticks as f64);
        let index = match on_point {
            Some(index) if event.click_count >= 2 => {
                self.edit_audio_clip(audio.id, "Remove Volume Point", Coalesce::No, cx, |a| {
                    a.gain_points.remove(index);
                });
                return;
            }
            Some(index) => index,
            None => {
                if (g.level_y(audio.level_db_at(into)) - y).abs() > GRAB {
                    return;
                }
                // A new point on the line. The clip's gain folds into the points' levels.
                let at = into.round() as u64;
                let level = audio
                    .level_db_at(into)
                    .clamp(GAIN_POINT_FLOOR_DB, GAIN_POINT_CEILING_DB);
                let index = audio.gain_points.partition_point(|p| p.tick < at);
                if audio.gain_points.get(index).is_some_and(|p| p.tick == at) {
                    index
                } else {
                    self.edit_audio_clip(audio.id, "Add Volume Point", Coalesce::No, cx, |a| {
                        a.gain_points.insert(
                            index,
                            GainPoint {
                                tick: at,
                                db: level - a.gain_db,
                            },
                        );
                    });
                    // The drag that follows is part of the same step.
                    self.drag = Some(Drag::Audio {
                        what: AudioDrag::Point(index),
                        committed: true,
                    });
                    cx.notify();
                    return;
                }
            }
        };
        begin(self, AudioDrag::Point(index));
        cx.notify();
    }

    /// A drag in the editor.
    pub(crate) fn drag_audio_editor(
        &mut self,
        what: AudioDrag,
        committed: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((audio, peaks)) = self.audio_editor_clip() else {
            return;
        };
        let fpt = frames_per_tick(&self.project) / audio.stretch;
        let x = f32::from(event.position.x);
        let y = f32::from(event.position.y);
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let shortest = SHORTEST * f64::from(peaks.rate);
        let changed = match what {
            AudioDrag::Knob { knob, from_y, from } => {
                let fine = event.modifiers.shift;
                let travel = if fine { KNOB_TRAVEL * 5.0 } else { KNOB_TRAVEL };
                let normalized = (from + (from_y - y) / travel).clamp(0.0, 1.0);
                let value = knob.value(normalized, fine);
                self.edit_audio_clip(audio.id, knob.label(), coalesce, cx, |a| knob.set(a, value))
            }
            _ => {
                let Some(bounds) = self.audio_editor.bounds.0.get() else {
                    return;
                };
                let g = Geometry::new(bounds, peaks.frames);
                let start = audio.offset_frames as f64;
                let end = (start + audio.length_ticks as f64 * fpt).min(g.frames);
                let frame = g.frame_at(x);
                match what {
                    AudioDrag::Start => {
                        let new_start = frame.clamp(0.0, (end - shortest).max(0.0)).round();
                        let moved_ticks = (new_start - start) / fpt;
                        self.edit_audio_clip(audio.id, "Clip Start", coalesce, cx, |a| {
                            a.length_ticks = ((end - new_start) / fpt).round().max(1.0) as u64;
                            // Its takes and comp move with it.
                            a.shift_start_by(
                                moved_ticks.round() as i64,
                                (new_start - a.offset_frames as f64).round() as i64,
                            );
                            // Points stay on the same moments of the file.
                            for p in &mut a.gain_points {
                                p.tick = (p.tick as f64 - moved_ticks).round().max(0.0) as u64;
                            }
                            a.gain_points.dedup_by_key(|p| p.tick);
                        })
                    }
                    AudioDrag::End => {
                        let new_end = frame.clamp(start + shortest, g.frames);
                        self.edit_audio_clip(audio.id, "Clip End", coalesce, cx, |a| {
                            a.length_ticks = ((new_end - start) / fpt).round().max(1.0) as u64;
                        })
                    }
                    AudioDrag::Point(index) => {
                        let points = &audio.gain_points;
                        if index >= points.len() {
                            return;
                        }
                        let low = if index == 0 {
                            0
                        } else {
                            points[index - 1].tick + 1
                        };
                        let high = points
                            .get(index + 1)
                            .map_or(audio.length_ticks, |next| next.tick.saturating_sub(1))
                            .max(low);
                        let tick = ((frame - start) / fpt)
                            .round()
                            .clamp(low as f64, high as f64)
                            as u64;
                        let db = (g.level_at(y) - audio.gain_db)
                            .clamp(GAIN_POINT_FLOOR_DB, GAIN_POINT_CEILING_DB);
                        let db = (db * 10.0).round() / 10.0;
                        self.edit_audio_clip(audio.id, "Move Volume Point", coalesce, cx, |a| {
                            a.gain_points[index] = GainPoint { tick, db };
                        })
                    }
                    AudioDrag::Knob { .. } => false,
                }
            }
        };
        if changed {
            self.drag = Some(Drag::Audio {
                what,
                committed: true,
            });
        }
    }

    /// Queues the stretched or pitched files the engine asked for since the last call.
    pub(crate) fn collect_wanted_processing(&mut self) {
        if let Some(audio) = self.transport.audio_mut() {
            for (key, source) in audio.engine.wanted_processing() {
                self.processing.retain(|(queued, _)| *queued != key);
                self.processing.push((key, source));
            }
        }
    }

    /// Makes the newest stretched or pitched file the engine waits for, off the UI thread,
    /// then hands it over and plays the project again. Files no clip plays any more are
    /// dropped instead.
    pub(crate) fn process_next_clip_audio(&mut self, cx: &mut Context<'_, Self>) {
        let Some(rate) = self
            .transport
            .audio_mut()
            .map(|audio| audio.engine.sample_rate().get())
        else {
            self.processing.clear();
            return;
        };
        let used = |key: &justice_engine::ProcessKey, project: &Project| {
            project.tracks.iter().any(|track| {
                track.clips.iter().any(|clip| match clip {
                    Clip::Audio(audio) => {
                        audio.stretch.to_bits() == key.stretch().to_bits()
                            && audio.pitch_semitones.to_bits() == key.semitones().to_bits()
                            && key.path.ends_with(&audio.source)
                    }
                    Clip::Midi(_) => false,
                })
            })
        };
        let Some((key, source)) = self.processing.pop() else {
            return;
        };
        if !used(&key, &self.project) {
            cx.notify();
            return;
        }
        self.processing_busy = true;
        cx.spawn(async move |this, cx| {
            let read = key.path.clone();
            let (stretch, semitones) = (key.stretch(), key.semitones());
            let made = cx
                .background_executor()
                .spawn(async move {
                    let source = match source {
                        Some(source) => source,
                        None => Arc::new(justice_engine::load_sample(&read, rate).ok()?),
                    };
                    Some(Arc::new(justice_engine::stretch::process(
                        &source, rate, stretch, semitones,
                    )))
                })
                .await;
            this.update(cx, |this, cx| {
                this.processing_busy = false;
                if let Some(made) = made
                    && let Some(audio) = this.transport.audio_mut()
                {
                    audio.engine.share_processed(key, made);
                    let position = this.transport.position(this.ticks_per_second());
                    this.transport.project_changed(&this.project, position);
                    this.collect_wanted_processing();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Changes an audio clip as one edit (`coalesce` joins it to the last); false if nothing
    /// changed.
    pub(crate) fn edit_audio_clip(
        &mut self,
        id: ClipId,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut AudioClip),
    ) -> bool {
        let mut after = self.project.tracks.clone();
        let Some((track, index)) = after.iter().enumerate().find_map(|(t, track)| {
            track
                .clips
                .iter()
                .position(|clip| clip.id() == id)
                .map(|index| (t, index))
        }) else {
            return false;
        };
        let Clip::Audio(before) = &after[track].clips[index] else {
            return false;
        };
        let mut edited = before.clone();
        change(&mut edited);
        if edited == *before {
            return false;
        }
        Arc::make_mut(&mut after[track]).clips[index] = Clip::Audio(edited);
        self.set_tracks(after, label, coalesce, cx);
        true
    }
}
