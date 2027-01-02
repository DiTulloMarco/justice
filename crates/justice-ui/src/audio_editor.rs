//! The audio clip editor: Ableton's clip view for audio, in the bottom dock.
//!
//! Double-clicking an audio clip shows its whole file here, large. The part the clip plays
//! is lit, the rest shaded; a marker at each end of it drags to change where the clip starts
//! and ends in the file. The clip's gain is a slider on the left, and its volume line is
//! drawn over the waveform: press on the line to add a point and drag it, drag a point to
//! move it, double-click a point to remove it. The clip's fades are shaded over it, each with
//! a handle at the top to drag, as in the arrangement.
//!
//! A clip with takes shows them instead, one lane each over the clip's time, the parts the
//! comp plays from each lit: clicking a lane plays that take for the section under the
//! pointer, dragging across it plays that take over the range dragged. The takes are listed
//! on the left, where one can be played throughout or removed.

use crate::help::Help as _;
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
    AudioClip, Clip, ClipId, Coalesce, CompSegment, GAIN_POINT_CEILING_DB, GAIN_POINT_FLOOR_DB,
    GainPoint, PITCH_RANGE_SEMITONES, Project, STRETCH_RANGE, TICKS_PER_QUARTER,
};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::sync::Arc;

/// Height of the strip over the waveform that holds the markers' tabs.
const MARKER_STRIP: f32 = 16.0;
/// Room around the waveform.
const PAD: f32 = 10.0;
/// Width of the controls column.
const CONTROLS_WIDTH: f32 = 190.0;
/// Pointer distance that grabs a marker, a volume point or the volume line.
const GRAB: f32 = 6.0;
/// How far in from the clip's edges a fade handle sits when its fade is off: past where the
/// edge's marker is grabbed.
const FADE_INSET: f32 = 13.0;
/// The shortest a clip can be made by its markers, in seconds.
const SHORTEST: f64 = 0.01;
/// Height of a take's lane.
const LANE: f32 = 40.0;
/// Clip gain range, in dB.
pub(crate) const GAIN_RANGE: (f32, f32) = (-60.0, 12.0);

/// The editor's state: the clip it shows and where its canvas is.
#[derive(Default)]
pub(crate) struct AudioEditor {
    pub target: Option<Target>,
    pub bounds: BoundsCell,
    /// The comp when a comping drag began: each step of the drag starts again from it.
    pub comp_base: Vec<CompSegment>,
    /// The part of the file shown when zoomed in; `None` shows it whole.
    pub view: Option<ClipView>,
}

/// A zoomed-in part of a clip's file in the editor: `span` frames from `start`. Kept for
/// the clip it was made on; any other clip shows whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClipView {
    pub clip: ClipId,
    pub start: f64,
    pub span: f64,
}

/// The most pixels a sample can take when zoomed in.
const MOST_PX_PER_FRAME: f64 = 24.0;

/// The frames shown after a wheel turn of `dy` pixels over `span` of them, `width` pixels
/// wide: never more than the file, which may be shorter than the closest zoom.
fn zoomed_span(span: f64, dy: f32, width: f32, frames: f64) -> f64 {
    let least = (f64::from(width) / MOST_PX_PER_FRAME).min(frames);
    (span * f64::from((-dy * 0.01).exp())).clamp(least, frames)
}

/// The frames shown, (first, how many), of a file of `frames` for `clip`.
fn shown(view: Option<ClipView>, clip: ClipId, frames: usize) -> (f64, f64) {
    let whole = frames.max(1) as f64;
    match view {
        Some(view) if view.clip == clip && view.span < whole => {
            (view.start.clamp(0.0, whole - view.span), view.span)
        }
        _ => (0.0, whole),
    }
}

/// What a drag in the editor is changing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioDrag {
    /// Where the clip starts in its file.
    Start,
    /// Where it ends.
    End,
    /// The end of the fade-in (true) or the start of the fade-out.
    Fade { fade_in: bool },
    /// A point of the volume line, by index.
    Point(usize),
    /// Comping: take `take` plays from `from_tick` (into the clip) to the pointer.
    Comp { take: usize, from_tick: u64 },
    /// A knob, from the pointer's y and the knob's travel (0..=1) at the press.
    Knob {
        knob: ClipKnob,
        from_y: f32,
        from: f32,
    },
    /// Moving a zoomed-in view with the middle button, from the pointer's x and the view's
    /// first frame at the press.
    Pan { from_x: f32, from_start: f64 },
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
            Self::Gain => msg("Clip Gain"),
            Self::Pitch => msg("Clip Pitch"),
            Self::Stretch => msg("Clip Stretch"),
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
            Self::Gain => tr_format!("{value} dB", value = format!("{value:+.1}")),
            Self::Pitch if value.fract() == 0.0 => {
                tr_format!("{value} st", value = format!("{value:+.0}"))
            }
            Self::Pitch => tr_format!("{value} st", value = format!("{value:+.1}")),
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
                clip.stretch_to(value);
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
        ClipKnob::Gain => msg("Gain"),
        ClipKnob::Pitch => msg("Pitch"),
        ClipKnob::Stretch => msg("Stretch"),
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
            tr(name),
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
    pub view: Option<ClipView>,
}

/// Frames of the file per tick at the project's tempo.
/// Where an audio clip's file runs in its ticks, at its stretch: through the song's tempo
/// map, a piece at a time when it keeps its speed across a tempo change.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileTime {
    time: justice_core::ClipTime,
    stretch: f64,
}

impl FileTime {
    fn of(project: &Project, audio: &AudioClip) -> Self {
        Self {
            time: audio.clip_time(&justice_core::Timing::of(project)),
            stretch: audio.stretch,
        }
    }

    /// One file frame a tick: the takes' lanes, which span the clip's time.
    fn ticks_as_frames() -> Self {
        Self {
            time: justice_core::ClipTime::steady(1.0),
            stretch: 1.0,
        }
    }

    /// File frames from the clip's start to `ticks` into it.
    pub(crate) fn frames(&self, ticks: f64) -> f64 {
        self.time.frame_at(ticks) / self.stretch
    }

    /// Ticks into the clip at `frames` of its file from its start.
    pub(crate) fn ticks(&self, frames: f64) -> f64 {
        self.time.tick_at(frames * self.stretch)
    }
}

/// Frames of its file an audio clip without takes plays in a millisecond.
fn frames_per_ms(project: &Project, audio: &AudioClip) -> f64 {
    project.sample_rate.as_f64() / 1_000.0 / audio.stretch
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
    /// The first frame shown and how many: the whole file unless zoomed in.
    start: f64,
    span: f64,
}

impl Geometry {
    #[cfg(test)]
    fn new(bounds: Bounds<Pixels>, frames: usize) -> Self {
        Self::shown(bounds, frames, (0.0, frames.max(1) as f64))
    }

    /// [`Geometry::new`] for `(start, span)` frames of the file across the width.
    fn shown(bounds: Bounds<Pixels>, frames: usize, (start, span): (f64, f64)) -> Self {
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
            start,
            span: span.max(1e-3),
        }
    }

    fn x_of(&self, frame: f64) -> f32 {
        self.left + ((frame - self.start) / self.span) as f32 * self.width
    }

    fn frame_at(&self, x: f32) -> f64 {
        (self.start + f64::from((x - self.left) / self.width) * self.span).clamp(0.0, self.frames)
    }

    /// File frames a pixel.
    fn frames_per_px(&self) -> f64 {
        self.span / f64::from(self.width)
    }

    /// Whether only part of the file is shown.
    fn zoomed(&self) -> bool {
        self.span < self.frames
    }

    /// Where the fades of the part from `x0` to `x1` end and start, for `per_ms` file frames
    /// a millisecond.
    fn fades(&self, audio: &AudioClip, per_ms: f64, (x0, x1): (f32, f32)) -> (f32, f32) {
        let wide = |ms: f32| (f64::from(ms) * per_ms / self.span) as f32 * self.width;
        (
            (x0 + wide(audio.fade_in_ms)).min(x1),
            (x1 - wide(audio.fade_out_ms)).max(x0),
        )
    }

    /// The fades' handles, in from the part's edges so that its markers stay free.
    fn fade_handles(&self, audio: &AudioClip, per_ms: f64, (x0, x1): (f32, f32)) -> [f32; 2] {
        let (fade_in, fade_out) = self.fades(audio, per_ms, (x0, x1));
        let inset = FADE_INSET.min((x1 - x0) / 2.0);
        [fade_in.max(x0 + inset), fade_out.min(x1 - inset)]
    }

    fn fade_y(&self) -> f32 {
        self.top + 8.0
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
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text_muted)
                .child(tr("Double-click an audio clip to edit it here."))
                .into_any_element();
        };
        let audio = audio.clone();
        let track = &self.project.tracks[index];
        let color = t.track_color(track);
        let peaks = self.waveforms.0.get(&audio.source).cloned().flatten();
        let fpt = FileTime::of(&self.project, &audio);
        if !audio.takes.is_empty() {
            return div()
                .flex()
                .size_full()
                .child(take_list(t, ws, &audio))
                .child(
                    div()
                        .id("audio-comp-lanes")
                        .flex_1()
                        .h_full()
                        .min_w(px(0.0))
                        .overflow_y_scroll()
                        .on_mouse_down(
                            MouseButton::Left,
                            ws.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.press_audio_editor(event, cx);
                            }),
                        )
                        .child(comp_lanes(
                            t,
                            &audio,
                            &self.waveforms,
                            color,
                            &fpt,
                            &self.bounds,
                        )),
                )
                .into_any_element();
        }
        div()
            .flex()
            .size_full()
            .child(controls(
                t,
                ws,
                &audio,
                peaks.as_deref(),
                &fpt,
                peaks
                    .as_deref()
                    .is_some_and(|p| shown(self.view, audio.id, p.frames).1 < p.frames as f64),
            ))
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
                    .on_mouse_down(
                        MouseButton::Middle,
                        ws.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.pan_audio_editor(event, cx);
                        }),
                    )
                    .on_scroll_wheel(ws.listener(Workspace::wheel_audio_editor))
                    .help(tr(
                        "Audio clip: markers for its start and end, squares for its fades, the \
                         line for its volume [Drag] move one [Double-click] remove a point \
                         [Ctrl+Scroll] zoom [Scroll] move along",
                    ))
                    .child(wave_canvas(
                        t,
                        &audio,
                        peaks,
                        color,
                        &fpt,
                        frames_per_ms(&self.project, &audio),
                        &self.bounds,
                        self.view,
                    )),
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
    fpt: &FileTime,
    zoomed: bool,
) -> impl IntoElement {
    let file = std::path::Path::new(&audio.source).file_name().map_or_else(
        || audio.source.clone(),
        |n| n.to_string_lossy().into_owned(),
    );
    let seconds = |frames: f64, rate: f64| frames / rate.max(1.0);
    let info = peaks.map(|peaks| {
        let rate = f64::from(peaks.rate);
        let length = fpt.frames(audio.length_ticks as f64);
        // Where the part it plays begins in the file, whichever way it plays it.
        let from = if audio.reversed {
            (audio.offset_frames as f64 + 1.0 - length).max(0.0)
        } else {
            audio.offset_frames as f64
        };
        tr_format!(
            "Plays {length} s from {from} s, of {whole} s",
            length = format!("{:.2}", seconds(length, rate)),
            from = format!("{:.2}", seconds(from, rate)),
            whole = format!("{:.2}", peaks.seconds()),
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
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text)
                .truncate()
                .child(file),
        )
        .children(info.map(|info| {
            div()
                .text_size(crate::theme::FONT_SMALL)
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
        .child(follow_button(t, ws, audio))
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
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text)
                .child(tr("Reset volume line"))
                .when(!shaped, |button| button.opacity(0.5))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit_audio_clip(id, msg("Reset Volume"), Coalesce::No, cx, |a| {
                        a.gain_points.clear();
                    });
                })),
        )
        .when(zoomed, |column| {
            column.child(
                div()
                    .id("audio-whole-file")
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
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text)
                    .child(tr("Show whole file"))
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                        this.audio_editor.view = None;
                        cx.notify();
                    })),
            )
        })
        .child(div().flex_1())
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(tr(
                    "Drag the markers to choose the part that plays. On the line: press to \
                     add a point, drag to move it, double-click to remove it.",
                )),
        )
}

/// The file's waveform with the clip's part lit, its markers and its volume line.
#[allow(clippy::too_many_arguments)]
fn wave_canvas(
    t: &Theme,
    audio: &AudioClip,
    peaks: Option<Arc<Peaks>>,
    color: Rgba,
    fpt: &FileTime,
    per_ms: f64,
    bounds: &BoundsCell,
    view: Option<ClipView>,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let audio = audio.clone();
    let t = t.clone();
    let fpt = fpt.clone();
    canvas(
        move |bounds, _, _| cell.set(Some(bounds)),
        move |bounds, (), window, _| {
            window.paint_quad(fill(bounds, t.canvas));
            let Some(peaks) = &peaks else {
                return;
            };
            let g = Geometry::shown(bounds, peaks.frames, shown(view, audio.id, peaks.frames));
            let wave = Bounds::from_corners(
                point(px(g.left), px(g.top)),
                point(px(g.left + g.width), px(g.bottom)),
            );
            window.paint_quad(fill(wave, widgets::mix_over(t.canvas, color, 0.22)));
            // What is drawn stays over the waveform's width: zoomed in, the markers and
            // the line run past it.
            let column = Bounds::from_corners(
                point(px(g.left - 1.0), bounds.top()),
                point(px(g.left + g.width + 1.0), bounds.bottom()),
            );
            window.with_content_mask(Some(gpui::ContentMask { bounds: column }), |window| {
                paint_wave(window, &t, &g, wave, peaks, &audio, &fpt, color);
                // The part the clip plays, lit; the rest shaded.
                let start = view_start(&audio, g.frames);
                let end = (start + fpt.frames(audio.length_ticks as f64)).min(g.frames);
                let (x0, x1) = (g.x_of(start), g.x_of(end));
                let shade = Rgba { a: 0.6, ..t.canvas };
                let span = |from: f32, to: f32| {
                    Bounds::from_corners(point(px(from), px(g.top)), point(px(to), px(g.bottom)))
                };
                window.paint_quad(fill(span(g.left, x0), shade));
                window.paint_quad(fill(span(x1, g.left + g.width), shade));
                crate::arrangement::shade_fades(
                    window,
                    shade,
                    px(0.0),
                    (x0, x1),
                    g.fades(&audio, per_ms, (x0, x1)),
                    (g.top, g.bottom - g.top),
                );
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
                for x in g.fade_handles(&audio, per_ms, (x0, x1)) {
                    crate::arrangement::paint_fade_handle(
                        window,
                        &t,
                        px(x),
                        px(g.fade_y()),
                        t.text,
                    );
                }
                // The volume line across the clip's part, and its points.
                let flat = audio.gain_points.is_empty() && audio.gain_db.abs() < 0.05;
                let line = Rgba {
                    a: if flat { 0.45 } else { 0.95 },
                    ..t.text
                };
                let from = x0.max(g.left - 1.0).floor() as i32;
                let to = x1.min(g.left + g.width + 1.0).ceil() as i32;
                let runs = level_runs(from..to, |column| {
                    let frame = g.frame_at(column as f32 + 0.5) - start;
                    g.level_y(audio.level_db_at(fpt.ticks(frame).max(0.0)))
                });
                window.paint_layer(column, |window| {
                    for (x, count, high, low) in runs {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x as f32), px(high - 0.75)),
                                size(px(count as f32), px(low - high + 1.5)),
                            ),
                            line,
                        ));
                    }
                });
                for point_at in &audio.gain_points {
                    let x = g.x_of(start + fpt.frames(point_at.tick as f64));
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
            });
            if g.zoomed() {
                paint_position(window, &t, &g, color);
            }
        },
    )
    .size_full()
}

/// Where the clip starts in the editor's frames: the file's, or for a reversed clip the
/// file's back to front (the editor shows it so, its time running left to right).
fn view_start(audio: &AudioClip, frames: f64) -> f64 {
    if audio.reversed {
        (frames - 1.0 - audio.offset_frames as f64).max(0.0)
    } else {
        audio.offset_frames as f64
    }
}

/// The file's wave in `wave`: a stereo file's channels apart, left above right, each with
/// its zero line, as a filled shape or, zoomed in to a few samples a pixel, a smooth line.
#[allow(clippy::too_many_arguments)]
fn paint_wave(
    window: &mut Window,
    t: &Theme,
    g: &Geometry,
    wave: Bounds<Pixels>,
    peaks: &Peaks,
    audio: &AudioClip,
    fpt: &FileTime,
    color: Rgba,
) {
    use crate::waveform::Channel;
    let frames_per_px = g.frames_per_px();
    let first = g.start;
    let gain = |x: f32| {
        let frame = first + f64::from(x) * frames_per_px - view_start(audio, g.frames);
        audio.level_at(fpt.ticks(frame).max(0.0))
    };
    // Reversed, the file is shown back to front: the clip's time runs left to right.
    let colors = WaveColors {
        flip: audio.reversed,
        ..WaveColors::on(t, color)
    };
    let file_first = if audio.reversed {
        g.frames - 1.0 - first - (f64::from(wave.size.width).ceil() - 1.0) * frames_per_px
    } else {
        first
    };
    let zero = Rgba {
        a: 0.35,
        ..colors.ink
    };
    let halves: &[Channel] = if peaks.is_stereo() {
        &[Channel::Left, Channel::Right]
    } else {
        &[Channel::Both]
    };
    let height = f32::from(wave.size.height) / halves.len() as f32;
    for (index, &channel) in halves.iter().enumerate() {
        let top = f32::from(wave.top()) + height * index as f32;
        let half = Bounds::new(
            point(wave.left(), px(top)),
            size(wave.size.width, px(height)),
        );
        window.paint_quad(fill(
            Bounds::new(
                point(wave.left(), px((top + height / 2.0).floor())),
                size(wave.size.width, px(1.0)),
            ),
            zero,
        ));
        let at = (file_first, frames_per_px);
        if frames_per_px < crate::waveform::LINE_BELOW && !audio.reversed {
            crate::waveform::paint_trace(window, half, peaks, at, channel, colors, &gain);
        } else {
            crate::waveform::paint_channel(window, half, peaks, at, channel, colors, &gain);
        }
    }
}

/// The volume line over pixel `columns`, `y_at` its height in each: (first column, how many,
/// top, bottom), each column joined to the one before it. A level stretch is one run.
fn level_runs(
    columns: std::ops::Range<i32>,
    y_at: impl Fn(i32) -> f32,
) -> Vec<(i32, i32, f32, f32)> {
    let mut runs: Vec<(i32, i32, f32, f32)> = Vec::new();
    let mut last: Option<f32> = None;
    for column in columns {
        let y = y_at(column);
        let (high, low) = last.map_or((y, y), |before| (before.min(y), before.max(y)));
        match runs.last_mut() {
            Some(run) if (run.2, run.3) == (high, low) => run.1 += 1,
            _ => runs.push((column, 1, high, low)),
        }
        last = Some(y);
    }
    runs
}

/// Where the shown part lies in the file, zoomed in: a thin bar along the foot.
fn paint_position(window: &mut Window, t: &Theme, g: &Geometry, color: Rgba) {
    let y = g.bottom + PAD / 2.0 - 1.5;
    window.paint_quad(
        fill(
            Bounds::new(point(px(g.left), px(y)), size(px(g.width), px(3.0))),
            Rgba { a: 0.12, ..t.text },
        )
        .corner_radii(px(1.5)),
    );
    let from = (g.start / g.frames) as f32 * g.width;
    let wide = ((g.span / g.frames) as f32 * g.width).max(6.0);
    window.paint_quad(
        fill(
            Bounds::new(point(px(g.left + from), px(y)), size(px(wide), px(3.0))),
            color,
        )
        .corner_radii(px(1.5)),
    );
}

/// Where the lanes are: the clip's time across, a lane a take down.
#[derive(Clone, Copy)]
struct Lanes {
    left: f32,
    width: f32,
    /// The comp strip's top, and the first lane's.
    strip: f32,
    top: f32,
    ticks: f64,
}

impl Lanes {
    fn new(bounds: Bounds<Pixels>, ticks: u64) -> Self {
        let strip = f32::from(bounds.top()) + 6.0;
        Self {
            left: f32::from(bounds.left()) + PAD,
            width: (f32::from(bounds.size.width) - 2.0 * PAD).max(1.0),
            strip,
            top: strip + MARKER_STRIP,
            ticks: ticks.max(1) as f64,
        }
    }

    fn x_of(&self, tick: f64) -> f32 {
        self.left + (tick / self.ticks) as f32 * self.width
    }

    fn tick_at(&self, x: f32) -> f64 {
        (f64::from((x - self.left) / self.width) * self.ticks).clamp(0.0, self.ticks)
    }

    fn lane_at(&self, y: f32) -> Option<usize> {
        (y >= self.top).then(|| ((y - self.top) / LANE) as usize)
    }
}

/// A comped clip's waveform in the arrangement: each segment drawn from its own take, a
/// faint line where one hands over to the next. `time` is where the clip's file runs.
pub(crate) fn paint_comp(
    window: &mut Window,
    body: Bounds<Pixels>,
    audio: &AudioClip,
    waveforms: &Waveforms,
    time: &justice_core::ClipTime,
    colors: WaveColors,
) {
    let width = f32::from(body.size.width).max(1.0);
    let ticks_per_px = audio.length_ticks as f64 / f64::from(width);
    let left = f32::from(body.left());
    for (from, to, take) in segments(audio) {
        let Some(take_at) = audio.takes.get(take) else {
            continue;
        };
        let Some(peaks) = waveforms.0.get(&take_at.source).cloned().flatten() else {
            continue;
        };
        let x0 = left + (from as f64 / ticks_per_px) as f32;
        let x1 = left + (to as f64 / ticks_per_px) as f32;
        let segment = Bounds::from_corners(point(px(x0), body.top()), point(px(x1), body.bottom()));
        // Where the take's audio begins: a later take is silent before.
        window.with_content_mask(Some(gpui::ContentMask { bounds: segment }), |window| {
            crate::waveform::paint_played(
                window,
                body,
                &peaks,
                take_at.frame_at_start() as f64,
                (ticks_per_px, audio.take_stretch(take_at)),
                time,
                (colors, audio.reversed),
                &|x| audio.level_at(f64::from(x) * ticks_per_px),
            );
        });
        if from > 0 {
            window.paint_quad(fill(
                Bounds::new(point(px(x0), body.top()), size(px(1.0), body.size.height)),
                Rgba {
                    a: 0.5,
                    ..colors.ink
                },
            ));
        }
    }
}

/// The comp's segments as tick ranges into the clip, with their takes.
pub(crate) fn segments(audio: &AudioClip) -> Vec<(u64, u64, usize)> {
    let length = audio.length_ticks;
    audio
        .comp
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.from_tick < length)
        .map(|(index, segment)| {
            let to = audio
                .comp
                .get(index + 1)
                .map_or(length, |next| next.from_tick.min(length));
            (segment.from_tick, to, segment.take as usize)
        })
        .collect()
}

/// The button that has a clip follow the tempo, lit while it does.
fn follow_button(t: &Theme, ws: &WorkspaceHandle, audio: &AudioClip) -> impl IntoElement {
    let (id, follows) = (audio.id, audio.follow_tempo);
    div()
        .id("audio-follow-tempo")
        .mt(px(8.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(theme::RADIUS)
        .border_1()
        .map(|button| {
            if follows {
                button
                    .bg(widgets::mix_over(t.canvas, t.accent, 0.2))
                    .border_color(t.accent)
            } else {
                let hover = t.elevated;
                button
                    .bg(t.control)
                    .border_color(t.border)
                    .hover(move |style| style.bg(hover))
            }
        })
        .cursor_pointer()
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text)
        .child(tr("Follow tempo"))
        .help(if follows {
            tr("Follow tempo, on: a tempo change stretches the clip, which stays on its beats")
        } else {
            tr("Follow tempo, off: a tempo change leaves the clip's speed and length in seconds")
        })
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            this.edit_audio_clip(id, msg("Follow Tempo"), Coalesce::No, cx, |a| {
                a.follow_tempo = !a.follow_tempo;
            });
        }))
}

/// The left column of a clip with takes: each take, the one playing most marked; click
/// one to play it throughout, × to remove it.
fn take_list(t: &Theme, ws: &WorkspaceHandle, audio: &AudioClip) -> impl IntoElement {
    let id = audio.id;
    let playing: Vec<usize> = segments(audio).iter().map(|s| s.2).collect();
    let last = audio.takes.len() == 1;
    div()
        .id("audio-take-list")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(CONTROLS_WIDTH))
        .h_full()
        .p(px(PAD))
        .gap(px(4.0))
        .border_r_1()
        .border_color(t.border)
        .overflow_y_scroll()
        .child(
            div()
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text)
                .truncate()
                .child(tr_plural!(
                    "{name} · {n} take",
                    "{name} · {n} takes",
                    audio.takes.len() as u64,
                    name = audio.name
                )),
        )
        .children(audio.takes.iter().enumerate().map(|(index, take)| {
            let heard = playing.contains(&index);
            let only = heard && playing.iter().all(|p| *p == index);
            div()
                .id(("audio-take", index))
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(22.0))
                .px(px(6.0))
                .rounded(theme::RADIUS)
                .bg(if heard { t.control } else { t.canvas })
                .border_1()
                .border_color(if only { t.accent } else { t.border })
                .cursor_pointer()
                .text_size(crate::theme::FONT_TEXT)
                .child(div().size(px(6.0)).rounded(px(3.0)).bg(if heard {
                    t.accent
                } else {
                    t.text_disabled
                }))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(if heard { t.text } else { t.text_muted })
                        .child(take.name.clone()),
                )
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.edit_audio_clip(id, msg("Choose Take"), Coalesce::No, cx, |a| {
                        a.comp_range(0, a.length_ticks, index);
                    });
                }))
                .child(
                    div()
                        .id(("audio-take-remove", index))
                        .px(px(3.0))
                        .text_color(t.text_muted)
                        .when(last, |x| x.opacity(0.3))
                        .hover({
                            let hover = t.text;
                            move |style| style.text_color(hover)
                        })
                        .child("×")
                        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.remove_take(id, index, cx);
                        })),
                )
        }))
        .child(follow_button(t, ws, audio))
        .child(div().flex_1())
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(tr(
                    "Click a take's lane to play it there, or drag across it to play it over \
             that range. Click a take here to play it throughout.",
                )),
        )
}

/// The takes' lanes: each take's waveform over the clip's time, lit where the comp plays
/// it, under a strip showing the comp's segments.
fn comp_lanes(
    t: &Theme,
    audio: &AudioClip,
    waveforms: &Waveforms,
    color: Rgba,
    fpt: &FileTime,
    bounds: &BoundsCell,
) -> impl IntoElement {
    let time = fpt.time.clone();
    let cell = bounds.0.clone();
    let peaks: Vec<Option<Arc<Peaks>>> = audio
        .takes
        .iter()
        .map(|take| waveforms.0.get(&take.source).cloned().flatten())
        .collect();
    let audio = audio.clone();
    let paint_t = t.clone();
    let count = audio.takes.len();
    let height = 6.0 + MARKER_STRIP + count as f32 * LANE + PAD;
    let labels: Vec<_> = audio
        .takes
        .iter()
        .enumerate()
        .map(|(index, take)| {
            div()
                .absolute()
                .left(px(PAD + 4.0))
                .top(px(6.0 + MARKER_STRIP + index as f32 * LANE + 2.0))
                .px(px(4.0))
                .rounded(px(2.0))
                .bg(Rgba { a: 0.7, ..t.canvas })
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(take.name.clone())
        })
        .collect();
    let t = paint_t;
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(
            canvas(
                move |bounds, _, _| cell.set(Some(bounds)),
                move |bounds, (), window, _| {
                    window.paint_quad(fill(bounds, t.canvas));
                    let lanes = Lanes::new(bounds, audio.length_ticks);
                    let segments = segments(&audio);
                    // The comp strip: each segment, its boundaries marked.
                    for &(from, to, take) in &segments {
                        let (x0, x1) = (lanes.x_of(from as f64), lanes.x_of(to as f64));
                        let shade = 0.25 + 0.5 * (take % 2) as f32;
                        window.paint_quad(fill(
                            Bounds::from_corners(
                                point(px(x0), px(lanes.strip)),
                                point(px(x1), px(lanes.strip + MARKER_STRIP - 4.0)),
                            ),
                            widgets::mix_over(t.canvas, t.accent, shade),
                        ));
                    }
                    for (index, take) in audio.takes.iter().enumerate() {
                        let top = lanes.top + index as f32 * LANE;
                        let lane = Bounds::from_corners(
                            point(px(lanes.left), px(top + 1.0)),
                            point(px(lanes.left + lanes.width), px(top + LANE - 1.0)),
                        );
                        window.paint_quad(fill(lane, widgets::mix_over(t.canvas, color, 0.10)));
                        // Where the take's audio begins (a later take is silent before), at
                        // the take's own stretch on top of the clip's.
                        if let Some(peaks) = &peaks[index] {
                            crate::waveform::paint_played(
                                window,
                                lane,
                                peaks,
                                take.frame_at_start() as f64,
                                (
                                    lanes.ticks / f64::from(lanes.width),
                                    audio.take_stretch(take),
                                ),
                                &time,
                                (WaveColors::on(&t, color), audio.reversed),
                                &|_| 1.0,
                            );
                        }
                        // Lit where it plays, shaded elsewhere.
                        let shade = Rgba {
                            a: 0.62,
                            ..t.canvas
                        };
                        let mut x = lanes.left;
                        for &(from, to, playing) in &segments {
                            if playing != index {
                                continue;
                            }
                            let (x0, x1) = (lanes.x_of(from as f64), lanes.x_of(to as f64));
                            if x0 > x {
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(px(x), px(top + 1.0)),
                                        point(px(x0), px(top + LANE - 1.0)),
                                    ),
                                    shade,
                                ));
                            }
                            window.paint_quad(quad(
                                Bounds::from_corners(
                                    point(px(x0), px(top + 1.0)),
                                    point(px(x1), px(top + LANE - 1.0)),
                                ),
                                px(0.0),
                                gpui::transparent_black(),
                                px(1.0),
                                t.accent,
                                gpui::BorderStyle::default(),
                            ));
                            x = x1;
                        }
                        if x < lanes.left + lanes.width {
                            window.paint_quad(fill(
                                Bounds::from_corners(
                                    point(px(x), px(top + 1.0)),
                                    point(px(lanes.left + lanes.width), px(top + LANE - 1.0)),
                                ),
                                shade,
                            ));
                        }
                    }
                },
            )
            .size_full(),
        )
        .children(labels)
}

/// Where the playhead is in the editor, over its cached waveform.
pub(crate) fn overlay(
    t: &Theme,
    tick: f64,
    clip: Option<(u64, u64, u64)>,
    frames: Option<usize>,
    fpt: FileTime,
    bounds: &BoundsCell,
    shown: (f64, f64),
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let color = t.record;
    canvas(
        |_, _, _| {},
        move |area, (), window, cx| {
            let (Some(bounds), Some((start, length, offset)), Some(frames)) =
                (cell.get(), clip, frames)
            else {
                return;
            };
            if tick < start as f64 || tick >= (start + length) as f64 {
                return;
            }
            let g = Geometry::shown(bounds, frames, shown);
            let x = g.x_of(offset as f64 + fpt.frames(tick - start as f64));
            if x < g.left - 1.0 || x > g.left + g.width + 1.0 {
                return;
            }
            // Within the editor: the takes' lanes scroll past its edges.
            let top = g.strip.max(f32::from(area.top()));
            let bottom = g.bottom.min(f32::from(area.bottom()));
            if bottom <= top {
                return;
            }
            widgets::paint_playhead(window, cx, px(x.floor()), px(top), px(bottom - top), color);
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
        self.open_editor_height(tab);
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
    pub(crate) fn audio_editor_playhead(
        &self,
    ) -> (Option<(u64, u64, u64)>, Option<usize>, FileTime) {
        // The takes' lanes span the clip's time: a tick a "frame", across the clip.
        if let Some((audio, _)) = self
            .audio_editor
            .target
            .and_then(|target| find(&self.project, target))
            .filter(|(audio, _)| !audio.takes.is_empty())
        {
            let length = audio.length_ticks.max(1);
            return (
                Some((audio.start_tick, length, 0)),
                Some(length as usize),
                FileTime::ticks_as_frames(),
            );
        }
        match self.audio_editor_clip() {
            Some((audio, peaks)) => (
                Some((
                    audio.start_tick,
                    audio.length_ticks,
                    view_start(&audio, peaks.frames as f64) as u64,
                )),
                Some(peaks.frames),
                FileTime::of(&self.project, &audio),
            ),
            None => (None, None, FileTime::ticks_as_frames()),
        }
    }

    /// The editor's geometry for `audio`, zoomed as it is shown.
    fn audio_geometry(&self, bounds: Bounds<Pixels>, audio: &AudioClip, peaks: &Peaks) -> Geometry {
        Geometry::shown(
            bounds,
            peaks.frames,
            shown(self.audio_editor.view, audio.id, peaks.frames),
        )
    }

    /// The part of the editor's file shown, for its playhead: the whole of it with takes.
    pub(crate) fn audio_editor_shown(&self, frames: usize) -> (f64, f64) {
        match self.audio_editor_clip() {
            Some((audio, _)) if audio.takes.is_empty() => {
                shown(self.audio_editor.view, audio.id, frames)
            }
            _ => (0.0, frames.max(1) as f64),
        }
    }

    /// Ctrl+Scroll zooms the editor's file at the pointer; Scroll moves along it.
    pub(crate) fn wheel_audio_editor(
        &mut self,
        event: &gpui::ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(bounds), Some((audio, peaks))) =
            (self.audio_editor.bounds.0.get(), self.audio_editor_clip())
        else {
            return;
        };
        if !audio.takes.is_empty() {
            return;
        }
        let g = self.audio_geometry(bounds, &audio, &peaks);
        let delta = event.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let (start, span) = if event.modifiers.control {
            let span = zoomed_span(g.span, dy, g.width, g.frames);
            // As far in or out as it goes: nothing to draw again.
            if span == g.span {
                return;
            }
            // The frame under the pointer stays under it.
            let anchor = g.frame_at(f32::from(event.position.x));
            let at = f64::from((f32::from(event.position.x) - g.left) / g.width);
            (anchor - at.clamp(0.0, 1.0) * span, span)
        } else {
            (g.start - f64::from(dx + dy) * g.frames_per_px(), g.span)
        };
        let view = (span < g.frames).then(|| ClipView {
            clip: audio.id,
            start: start.clamp(0.0, g.frames - span),
            span,
        });
        // The whole file, or its end: a turn of the wheel that moves nothing costs nothing.
        if shown(view, audio.id, peaks.frames) != (g.start, g.span) {
            self.audio_editor.view = view;
            cx.notify();
        }
    }

    /// A middle-button press: drag the zoomed-in file along.
    fn pan_audio_editor(&mut self, event: &MouseDownEvent, cx: &mut Context<'_, Self>) {
        let (Some(bounds), Some((audio, peaks))) =
            (self.audio_editor.bounds.0.get(), self.audio_editor_clip())
        else {
            return;
        };
        let g = self.audio_geometry(bounds, &audio, &peaks);
        if !g.zoomed() || !audio.takes.is_empty() {
            return;
        }
        self.drag = Some(Drag::Audio {
            what: AudioDrag::Pan {
                from_x: f32::from(event.position.x),
                from_start: g.start,
            },
            committed: false,
        });
        cx.notify();
    }

    /// A press on the editor's waveform: a marker, a volume point, or the volume line.
    fn press_audio_editor(&mut self, event: &MouseDownEvent, cx: &mut Context<'_, Self>) {
        if let Some((audio, _)) = self
            .audio_editor
            .target
            .and_then(|target| find(&self.project, target))
            .filter(|(audio, _)| !audio.takes.is_empty())
        {
            let audio = audio.clone();
            self.press_comp(&audio, event, cx);
            return;
        }
        let (Some(bounds), Some((audio, peaks))) =
            (self.audio_editor.bounds.0.get(), self.audio_editor_clip())
        else {
            return;
        };
        let g = self.audio_geometry(bounds, &audio, &peaks);
        let fpt = FileTime::of(&self.project, &audio);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        // The padding counts: the markers at the file's ends are grabbed from both sides.
        if x < g.left - PAD || x > g.left + g.width + PAD {
            return;
        }
        let start = view_start(&audio, g.frames);
        let end = (start + fpt.frames(audio.length_ticks as f64)).min(g.frames);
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
            let px_ = g.x_of(start + fpt.frames(p.tick as f64));
            let py = g.level_y(p.db + audio.gain_db);
            (px_ - x).abs() <= GRAB && (py - y).abs() <= GRAB
        });
        let per_ms = frames_per_ms(&self.project, &audio);
        let on_fade = g
            .fade_handles(&audio, per_ms, (x0, x1))
            .iter()
            .position(|at| (at - x).abs() <= GRAB)
            .filter(|_| on_point.is_none() && (y - g.fade_y()).abs() <= GRAB + 1.0);
        if let Some(which) = on_fade {
            let fade_in = which == 0;
            begin(self, AudioDrag::Fade { fade_in });
            cx.notify();
            return;
        }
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
        let into = fpt
            .ticks(g.frame_at(x) - start)
            .clamp(0.0, audio.length_ticks as f64);
        let index = match on_point {
            Some(index) if event.click_count >= 2 => {
                self.edit_audio_clip(
                    audio.id,
                    msg("Remove Volume Point"),
                    Coalesce::No,
                    cx,
                    |a| {
                        a.gain_points.remove(index);
                    },
                );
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
                    self.edit_audio_clip(
                        audio.id,
                        msg("Add Volume Point"),
                        Coalesce::No,
                        cx,
                        |a| {
                            a.gain_points.insert(
                                index,
                                GainPoint {
                                    tick: at,
                                    db: level - a.gain_db,
                                },
                            );
                        },
                    );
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
        if let AudioDrag::Comp { take, from_tick } = what {
            self.drag_comp(take, from_tick, event, cx);
            return;
        }
        let Some((audio, peaks)) = self.audio_editor_clip() else {
            return;
        };
        let fpt = FileTime::of(&self.project, &audio);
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
                let g = self.audio_geometry(bounds, &audio, &peaks);
                if let AudioDrag::Pan { from_x, from_start } = what {
                    let start = from_start - f64::from(x - from_x) * g.frames_per_px();
                    self.audio_editor.view = Some(ClipView {
                        clip: audio.id,
                        start: start.clamp(0.0, g.frames - g.span),
                        span: g.span,
                    });
                    cx.notify();
                    return;
                }
                let start = view_start(&audio, g.frames);
                let end = (start + fpt.frames(audio.length_ticks as f64)).min(g.frames);
                let frame = g.frame_at(x);
                match what {
                    AudioDrag::Start => {
                        let new_start = frame.clamp(0.0, (end - shortest).max(0.0)).round();
                        let moved_ticks = fpt.ticks(new_start - start);
                        let length = fpt.ticks(end - start) - moved_ticks;
                        self.edit_audio_clip(audio.id, msg("Clip Start"), coalesce, cx, |a| {
                            a.length_ticks = length.round().max(1.0) as u64;
                            // Its takes and comp move with it.
                            a.shift_start_by(
                                moved_ticks.round() as i64,
                                // In the editor's frames; backwards, shift_start_by turns it.
                                (new_start - start).round() as i64,
                            );
                            // Points stay on the same moments of the file.
                            for p in &mut a.gain_points {
                                p.tick = (p.tick as f64 - moved_ticks).round().max(0.0) as u64;
                            }
                            a.gain_points.dedup_by_key(|p| p.tick);
                        })
                    }
                    AudioDrag::End => {
                        let new_end = frame.min(g.frames).max(start + shortest);
                        self.edit_audio_clip(audio.id, msg("Clip End"), coalesce, cx, |a| {
                            a.length_ticks = fpt.ticks(new_end - start).round().max(1.0) as u64;
                        })
                    }
                    AudioDrag::Fade { fade_in } => {
                        // From the clip's edge to the pointer, never into the other fade.
                        let per_ms = frames_per_ms(&self.project, &audio);
                        let whole = (end - start) / per_ms;
                        let label = if fade_in {
                            msg("Fade In")
                        } else {
                            msg("Fade Out")
                        };
                        self.edit_audio_clip(audio.id, label, coalesce, cx, |a| {
                            let other = if fade_in { a.fade_out_ms } else { a.fade_in_ms };
                            let from_edge = if fade_in { frame - start } else { end - frame };
                            let most = (whole - f64::from(other)).max(0.0);
                            let ms = (from_edge / per_ms).clamp(0.0, most) as f32;
                            if fade_in {
                                a.fade_in_ms = ms;
                            } else {
                                a.fade_out_ms = ms;
                            }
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
                        let tick =
                            fpt.ticks(frame - start)
                                .round()
                                .clamp(low as f64, high as f64) as u64;
                        let db = (g.level_at(y) - audio.gain_db)
                            .clamp(GAIN_POINT_FLOOR_DB, GAIN_POINT_CEILING_DB);
                        let db = (db * 10.0).round() / 10.0;
                        self.edit_audio_clip(
                            audio.id,
                            msg("Move Volume Point"),
                            coalesce,
                            cx,
                            |a| {
                                a.gain_points[index] = GainPoint { tick, db };
                            },
                        )
                    }
                    AudioDrag::Knob { .. } | AudioDrag::Comp { .. } | AudioDrag::Pan { .. } => {
                        false
                    }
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
                        audio.pitch_semitones.to_bits() == key.semitones().to_bits()
                            && audio.stretched_sources().any(|(source, stretch)| {
                                stretch.to_bits() == key.stretch().to_bits()
                                    && key.path.ends_with(source)
                            })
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
                    let position = this.transport.position();
                    this.transport.project_changed(&this.project, position);
                    this.collect_wanted_processing();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A press on a take's lane: that take plays the section under the pointer, and a drag
    /// that follows plays it over the range dragged instead (one undo step).
    fn press_comp(
        &mut self,
        audio: &AudioClip,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.audio_editor.bounds.0.get() else {
            return;
        };
        let lanes = Lanes::new(bounds, audio.length_ticks);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(take) = lanes.lane_at(y).filter(|take| *take < audio.takes.len()) else {
            return;
        };
        if x < lanes.left || x > lanes.left + lanes.width {
            return;
        }
        let tick = lanes.tick_at(x).round() as u64;
        self.audio_editor.comp_base.clone_from(&audio.comp);
        let (from, to) = segments(audio)
            .into_iter()
            .find(|(from, to, _)| (*from..*to).contains(&tick))
            .map_or((0, audio.length_ticks), |(from, to, _)| (from, to));
        let changed = self.edit_audio_clip(audio.id, msg("Comp"), Coalesce::No, cx, |a| {
            a.comp_range(from, to, take);
        });
        self.drag = Some(Drag::Audio {
            what: AudioDrag::Comp {
                take,
                from_tick: tick,
            },
            committed: changed,
        });
        cx.notify();
    }

    /// A comping drag: the take plays from where it began to the pointer, over the comp as
    /// it was before the press. Ranges shorter than a 64th note are ignored, so a click
    /// with a tremor stays a click.
    fn drag_comp(
        &mut self,
        take: usize,
        from_tick: u64,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(bounds), Some(target)) =
            (self.audio_editor.bounds.0.get(), self.audio_editor.target)
        else {
            return;
        };
        let Some((audio, _)) = find(&self.project, target) else {
            return;
        };
        let lanes = Lanes::new(bounds, audio.length_ticks);
        let tick = lanes.tick_at(f32::from(event.position.x)).round() as u64;
        let (from, to) = (from_tick.min(tick), from_tick.max(tick));
        if to - from < TICKS_PER_QUARTER / 16 {
            return;
        }
        let base = self.audio_editor.comp_base.clone();
        let committed = matches!(
            self.drag,
            Some(Drag::Audio {
                committed: true,
                ..
            })
        );
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let changed = self.edit_audio_clip(audio.id, msg("Comp"), coalesce, cx, |a| {
            a.comp = base;
            a.comp_range(from, to, take);
        });
        if changed || committed {
            self.drag = Some(Drag::Audio {
                what: AudioDrag::Comp { take, from_tick },
                committed: true,
            });
        }
    }

    /// Removes a take from a clip; what it played goes to a neighbouring take. The last
    /// take stays: a notice says so.
    pub(crate) fn remove_take(&mut self, id: ClipId, index: usize, cx: &mut Context<'_, Self>) {
        let mut removed = false;
        self.edit_audio_clip(id, msg("Remove Take"), Coalesce::No, cx, |a| {
            removed = a.remove_take(index);
            a.settle_single_take();
        });
        if !removed {
            self.notify_user(tr("A clip keeps at least one take."), cx);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::AudioTake;

    #[test]
    fn segments_cover_the_clip_and_stop_at_its_end() {
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 4_000, "samples/a.wav");
        clip.add_take(AudioTake::at("Take 2", "samples/b.wav", 0), None);
        clip.comp_range(1_000, 3_000, 0);
        assert_eq!(
            segments(&clip),
            [(0, 1_000, 1), (1_000, 3_000, 0), (3_000, 4_000, 1)]
        );
        // Shortened: what lies past the end is not shown.
        clip.length_ticks = 2_000;
        assert_eq!(segments(&clip), [(0, 1_000, 1), (1_000, 2_000, 0)]);
    }

    #[test]
    fn fade_handles_sit_at_the_fades_ends_and_clear_of_the_markers() {
        // 1,000 px for 48,000 frames; 48 frames a millisecond: 1 px a millisecond.
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1_020.0), px(200.0)));
        let g = Geometry::new(bounds, 48_000);
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 960, "a.wav");
        let part = (110.0, 810.0);
        clip.fade_in_ms = 0.0;
        clip.fade_out_ms = 0.0;
        assert_eq!(g.fades(&clip, 48.0, part), part);
        let [fade_in, fade_out] = g.fade_handles(&clip, 48.0, part);
        // Off, they can still be grabbed without taking the marker beside them.
        assert!(fade_in - part.0 > 2.0 * GRAB && part.1 - fade_out > 2.0 * GRAB);
        clip.fade_in_ms = 100.0;
        clip.fade_out_ms = 200.0;
        let [fade_in, fade_out] = g.fade_handles(&clip, 48.0, part);
        assert!((fade_in - 210.0).abs() < 0.1 && (fade_out - 610.0).abs() < 0.1);
        // Stretched to twice its length, a millisecond is half as much of the file.
        assert!((g.fades(&clip, 24.0, part).0 - 160.0).abs() < 0.1);
    }

    #[test]
    fn zooming_stops_at_the_file_and_at_the_samples() {
        // A file shorter than the closest zoom stays whole.
        assert_eq!(zoomed_span(40.0, 100.0, 1_900.0, 40.0), 40.0);
        assert_eq!(zoomed_span(40.0, -100.0, 1_900.0, 40.0), 40.0);
        assert_eq!(zoomed_span(48_000.0, -100.0, 960.0, 48_000.0), 48_000.0);
        assert_eq!(zoomed_span(50.0, 1_000.0, 960.0, 48_000.0), 40.0);
        assert!(zoomed_span(48_000.0, 20.0, 960.0, 48_000.0) < 48_000.0);
    }

    #[test]
    fn moving_along_a_file_is_held_by_the_middle_button() {
        let held = |what| {
            Drag::Audio {
                what,
                committed: false,
            }
            .button()
        };
        let pan = AudioDrag::Pan {
            from_x: 0.0,
            from_start: 0.0,
        };
        assert_eq!(held(pan), MouseButton::Middle);
        assert_eq!(Drag::Cursor.button(), MouseButton::Left);
    }

    #[test]
    fn a_level_volume_line_is_one_piece() {
        assert_eq!(level_runs(10..3_410, |_| 40.0), [(10, 3_400, 40.0, 40.0)]);
        // A step joins its two heights in the column where it falls.
        assert_eq!(
            level_runs(0..6, |x| if x < 3 { 40.0 } else { 20.0 }),
            [(0, 3, 40.0, 40.0), (3, 1, 20.0, 40.0), (4, 2, 20.0, 20.0)]
        );
        assert!(level_runs(5..5, |_| 40.0).is_empty());
    }

    #[test]
    fn lanes_map_ticks_and_rows() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(420.0), px(300.0)));
        let lanes = Lanes::new(bounds, 4_000);
        assert_eq!(lanes.x_of(0.0), PAD);
        assert!((lanes.tick_at(lanes.x_of(1_000.0)) - 1_000.0).abs() < 1e-6);
        assert_eq!(lanes.lane_at(lanes.top + LANE * 1.5), Some(1));
        assert_eq!(lanes.lane_at(lanes.top - 1.0), None);
    }
}
