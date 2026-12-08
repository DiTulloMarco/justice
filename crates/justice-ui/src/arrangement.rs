//! The arrangement: track headers on the left, a custom-painted timeline on the right.
//!
//! The timeline is one canvas, not a tree of `div`s: grid lines, clips and note previews are
//! painted directly with viewport culling, as `DESIGN.md` §6 requires. The arrangement is a
//! cached region (`docs/gpui.md`); the playhead is painted over it by [`playhead`].

use crate::{
    app::Workspace,
    format,
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    timeline::Timeline,
    widgets::{self, Align, paint_text},
};
use gpui::{
    AnyElement, App, Bounds, Canvas, ContentMask, Context, Div, Font, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, ScrollWheelEvent, SharedString,
    Window, canvas, div, fill, point, prelude::*, px, quad, size,
};
use justice_core::{Clip, Project, TICKS_PER_QUARTER, Track, TrackKind};
use std::{cell::Cell, rc::Rc, sync::Arc};

/// Props of the arrangement region. The playhead is not one of them: it moves on every frame
/// during playback and is painted by [`playhead`] over the cached arrangement.
#[derive(Clone, PartialEq)]
pub(crate) struct ArrangementProps {
    pub project: ProjectRef,
    pub timeline: Timeline,
    pub selected: Option<usize>,
    /// Where the timeline canvas reports its bounds for hit-testing and the playhead.
    pub bounds: BoundsCell,
}

/// Bounds shared between a canvas and whoever needs them after paint. Always equal as props:
/// it is the same cell for the life of the workspace.
#[derive(Clone, Default)]
pub(crate) struct BoundsCell(pub Rc<Cell<Option<Bounds<Pixels>>>>);

impl PartialEq for BoundsCell {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Props for ArrangementProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .flex()
            .size_full()
            .overflow_hidden()
            .child(self.track_headers(t, ws))
            .child(self.timeline_view(t, ws))
            .into_any_element()
    }
}

impl ArrangementProps {
    fn track_headers(&self, t: &Theme, ws: &WorkspaceHandle) -> Div {
        let project = &self.project;
        let (beat, bar) = (project.ticks_per_beat(), project.ticks_per_bar());
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::TRACK_HEADER_WIDTH)
            .bg(t.panel)
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(theme::STRIP_HEIGHT)
                    .px(theme::PADDING)
                    .border_b_1()
                    .border_color(t.border)
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child("Arrangement"),
                    )
                    .child(div().child(format!(
                        "Grid {}",
                        format::grid_step(self.timeline.grid_step(beat, bar, 12.0), bar)
                    ))),
            )
            .children(project.tracks.iter().enumerate().map(|(index, track)| {
                track_header(
                    t,
                    index,
                    track,
                    self.selected == Some(index),
                    crate::dock::mute_solo(index, track, t, ws),
                )
                .on_click(ws.listener(move |this, _, _, cx| this.select_track(index, cx)))
            }))
    }

    fn timeline_view(&self, t: &Theme, ws: &WorkspaceHandle) -> impl IntoElement {
        let scene = Scene {
            project: self.project.project.clone(),
            timeline: self.timeline,
            selected: self.selected,
            ticks_per_beat: self.project.ticks_per_beat(),
            ticks_per_bar: self.project.ticks_per_bar(),
            theme: t.clone(),
        };
        let bounds_cell = self.bounds.0.clone();

        div()
            .id("timeline")
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .on_scroll_wheel(ws.listener(Workspace::on_timeline_scroll))
            .on_mouse_down(MouseButton::Left, ws.listener(Workspace::on_timeline_click))
            .on_mouse_down(
                MouseButton::Middle,
                ws.listener(|this, event: &MouseDownEvent, _, _| {
                    this.pan_anchor = Some(event.position.x);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                ws.listener(|this, _: &MouseUpEvent, _, _| this.pan_anchor = None),
            )
            .on_mouse_move(ws.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some(anchor) = this.pan_anchor else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Middle) {
                    this.pan_anchor = None;
                    return;
                }
                this.timeline
                    .scroll_by(f32::from(anchor - event.position.x));
                this.pan_anchor = Some(event.position.x);
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(Some(bounds)),
                    move |bounds, (), window, cx| paint_timeline(&scene, bounds, window, cx),
                )
                .size_full(),
            )
    }
}

/// Everything the timeline paint closure needs, captured by value.
struct Scene {
    project: Arc<Project>,
    timeline: Timeline,
    selected: Option<usize>,
    ticks_per_beat: u64,
    ticks_per_bar: u64,
    theme: Theme,
}

/// The playhead, painted over the cached arrangement where the timeline was last drawn.
///
/// One element with a few quads: during playback this, the clock and the window chrome are all
/// that is drawn again on each frame.
pub(crate) fn playhead(
    t: &Theme,
    timeline: Timeline,
    tick: f64,
    bounds: &BoundsCell,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let color = t.record;
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let Some(bounds) = cell.get() else { return };
            let x = timeline.tick_to_x(tick);
            if !(0.0..=f32::from(bounds.size.width)).contains(&x) {
                return;
            }
            let x = bounds.origin.x + px(x.floor());
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.origin.y), size(px(1.0), bounds.size.height)),
                    color,
                ));
                window.paint_quad(quad(
                    Bounds::new(point(x - px(4.0), bounds.origin.y), size(px(9.0), px(6.0))),
                    px(1.0),
                    color,
                    px(0.0),
                    gpui::transparent_black(),
                    gpui::BorderStyle::default(),
                ));
            });
        },
    )
}

impl Workspace {
    pub(crate) fn on_timeline_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        self.auto_fit = false;
        let delta = event.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.control {
            let anchor = f32::from(event.position.x - bounds.origin.x);
            self.timeline
                .zoom_at((dy * 0.01).exp(), anchor, TICKS_PER_QUARTER);
        } else {
            self.timeline.scroll_by(-(dx + dy));
        }
        cx.notify();
    }

    pub(crate) fn on_timeline_click(
        &mut self,
        event: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let y = event.position.y - bounds.origin.y;

        if y < theme::STRIP_HEIGHT {
            // Ruler: place the start marker, snapped to the visible grid (Alt bypasses snapping).
            let tick = self.timeline.x_to_tick(x);
            let tick = if event.modifiers.alt {
                tick
            } else {
                let step =
                    self.timeline
                        .grid_step(self.ticks_per_beat(), self.ticks_per_bar(), 12.0)
                        as f64;
                (tick / step).round() * step
            };
            self.locate(tick, cx);
            return;
        }

        let lane = f32::from(y - theme::STRIP_HEIGHT) / f32::from(theme::TRACK_ROW_HEIGHT);
        if lane >= 0.0 {
            self.select_track(lane as usize, cx);
        }
    }
}

fn track_header(
    t: &Theme,
    index: usize,
    track: &Track,
    selected: bool,
    chips: Div,
) -> gpui::Stateful<Div> {
    let kind = match track.kind {
        TrackKind::Instrument => "Instrument",
        TrackKind::Audio => "Audio",
        TrackKind::Bus => "Bus",
    };
    let color = t.clip_color(index);
    let dimmed = track.mute;

    div()
        .id(("track-header", index))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .h(theme::TRACK_ROW_HEIGHT)
        .pl(px(8.0))
        .pr(theme::PADDING)
        .border_b_1()
        .border_color(t.border)
        .bg(if selected {
            widgets::mix_over(t.panel, t.accent, 0.08)
        } else {
            t.panel
        })
        .hover(|style| style.bg(t.elevated))
        .cursor_pointer()
        // Track colour as a rounded tab, brighter when selected.
        .child(
            div()
                .flex_none()
                .w(px(4.0))
                .h(px(36.0))
                .rounded(px(2.0))
                .bg(if dimmed {
                    widgets::mix_over(t.panel, color, 0.35)
                } else {
                    color
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if dimmed { t.text_muted } else { t.text })
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(SharedString::from(track.name.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.0))
                        .text_color(t.text_muted)
                        .child(kind)
                        .child(div().size(px(3.0)).rounded(px(2.0)).bg(t.text_disabled))
                        .child(format::decibels(track.volume_db)),
                ),
        )
        .child(chips)
}

fn paint_timeline(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let t = &scene.theme;
    let origin = bounds.origin;
    let width = f32::from(bounds.size.width);
    let height = bounds.size.height;
    let ruler = theme::STRIP_HEIGHT;
    let row = theme::TRACK_ROW_HEIGHT;
    let timeline = scene.timeline;
    let (first_tick, last_tick) = timeline.visible_range(width);
    let ui_font = window.text_style().font();
    let mono = Font {
        family: theme::mono_font(),
        ..ui_font.clone()
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_quad(fill(bounds, t.canvas));

        // Lanes.
        for index in 0..scene.project.tracks.len() {
            let top = origin.y + ruler + row * index as f32;
            if top > origin.y + height {
                break;
            }
            let lane = Bounds::new(point(origin.x, top), size(bounds.size.width, row));
            let shade = if scene.selected == Some(index) {
                widgets::mix_over(t.canvas, t.accent, 0.07)
            } else if index % 2 == 1 {
                widgets::mix_over(t.canvas, t.text, 0.015)
            } else {
                t.canvas
            };
            // The canvas is already this colour: painting it again costs a full lane of
            // fill rate on every frame (docs/gpui.md rule 6).
            if shade != t.canvas {
                window.paint_quad(fill(lane, shade));
            }
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x, top + row - px(1.0)),
                    size(bounds.size.width, px(1.0)),
                ),
                t.border,
            ));
        }

        // Region after the end of the arrangement.
        let end_x = timeline.tick_to_x(scene.project.duration_ticks() as f64);
        if end_x < width {
            let start = px(end_x.max(0.0));
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + start, origin.y + ruler),
                    size(bounds.size.width - start, height - ruler),
                ),
                with_alpha(
                    t.text,
                    if t.mode == theme::Mode::Light {
                        0.06
                    } else {
                        0.03
                    },
                ),
            ));
        }

        // Grid.
        let step = timeline.grid_step(scene.ticks_per_beat, scene.ticks_per_bar, 12.0);
        let mut tick = (first_tick as u64 / step) * step;
        while (tick as f64) <= last_tick {
            let x = timeline.tick_to_x(tick as f64);
            let color = if tick.is_multiple_of(scene.ticks_per_bar) {
                t.border
            } else if tick.is_multiple_of(scene.ticks_per_beat) {
                with_alpha(t.border, 0.55)
            } else {
                with_alpha(t.border, 0.25)
            };
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + px(x.floor()), origin.y + ruler),
                    size(px(1.0), height - ruler),
                ),
                color,
            ));
            tick += step;
        }

        // Clips.
        for (index, track) in scene.project.tracks.iter().enumerate() {
            let top = origin.y + ruler + row * index as f32;
            for clip in &track.clips {
                let x0 = timeline.tick_to_x(clip.start_tick() as f64);
                let x1 = timeline.tick_to_x(clip.end_tick() as f64);
                if x1 < 0.0 || x0 > width {
                    continue;
                }
                paint_clip(
                    window,
                    cx,
                    t,
                    &ui_font,
                    clip,
                    index,
                    Bounds::from_corners(
                        point(origin.x + px(x0 + 1.0), top + px(4.0)),
                        point(origin.x + px(x1 - 1.0), top + row - px(5.0)),
                    ),
                    scene.selected == Some(index),
                );
            }
        }

        // Ruler.
        let ruler_bounds = Bounds::new(origin, size(bounds.size.width, ruler));
        window.paint_quad(fill(ruler_bounds, t.panel));
        window.paint_quad(fill(
            Bounds::new(
                point(origin.x, origin.y + ruler - px(1.0)),
                size(bounds.size.width, px(1.0)),
            ),
            t.border,
        ));
        let bar_px = scene.ticks_per_bar as f32 * timeline.px_per_tick;
        let label_every = (1..)
            .map(|n: u64| n.next_power_of_two())
            .find(|n| *n as f32 * bar_px >= 36.0)
            .unwrap_or(1);
        let mut bar = first_tick as u64 / scene.ticks_per_bar;
        bar -= bar % label_every;
        while (bar * scene.ticks_per_bar) as f64 <= last_tick {
            let x = timeline.tick_to_x((bar * scene.ticks_per_bar) as f64);
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + px(x.floor()), origin.y + ruler - px(8.0)),
                    size(px(1.0), px(8.0)),
                ),
                t.text_muted,
            ));
            paint_text(
                window,
                cx,
                &format!("{}", bar + 1),
                &mono,
                px(10.0),
                t.text_muted,
                point(origin.x + px(x + 4.0), origin.y + px(5.0)),
                Align::Left,
            );
            bar += label_every;
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_clip(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    clip: &Clip,
    index: usize,
    bounds: Bounds<Pixels>,
    selected: bool,
) {
    if bounds.size.width <= px(1.0) {
        return;
    }
    let color = t.clip_color(index);
    let ink = t.on_clip(index);
    let title_height = px(15.0);
    let radius = px(4.0);

    // Body: the clip colour deepened towards the canvas, so notes in full colour stand out.
    window.paint_quad(quad(
        bounds,
        radius,
        widgets::mix_over(t.canvas, color, 0.38),
        px(1.0),
        if selected { t.text } else { color },
        gpui::BorderStyle::default(),
    ));
    let title = Bounds::new(bounds.origin, size(bounds.size.width, title_height));
    window.paint_quad(quad(
        title,
        gpui::Corners {
            top_left: radius,
            top_right: radius,
            bottom_left: px(0.0),
            bottom_right: px(0.0),
        },
        color,
        px(0.0),
        gpui::transparent_black(),
        gpui::BorderStyle::default(),
    ));

    window.with_content_mask(Some(ContentMask { bounds: title }), |window| {
        paint_text(
            window,
            cx,
            clip.name(),
            font,
            px(11.0),
            ink,
            point(bounds.origin.x + px(6.0), bounds.origin.y + px(1.0)),
            Align::Left,
        );
    });

    // Note preview, scaled to the clip's own pitch range.
    let Some(notes) = clip.notes() else { return };
    if notes.is_empty() || clip.length_ticks() == 0 {
        return;
    }
    let (low, high) = notes.iter().fold((u8::MAX, u8::MIN), |(lo, hi), note| {
        (lo.min(note.pitch), hi.max(note.pitch))
    });
    let span = f32::from(high - low) + 1.0;
    let body_top = bounds.origin.y + title_height + px(4.0);
    let body_height = f32::from(bounds.size.height - title_height) - 8.0;
    let note_height = (body_height / span).clamp(2.0, 4.0);
    let x_scale = f32::from(bounds.size.width) / clip.length_ticks() as f32;
    let note_color = widgets::mix_over(color, t.text, 0.35);

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for note in notes {
            let y = (f32::from(high - note.pitch) / span) * (body_height - note_height).max(0.0);
            let x = note.start_tick as f32 * x_scale;
            let w = (note.duration_ticks as f32 * x_scale - 1.0).max(1.0);
            window.paint_quad(quad(
                Bounds::new(
                    point(bounds.origin.x + px(x), body_top + px(y)),
                    size(px(w), px(note_height)),
                ),
                px(1.0),
                note_color,
                px(0.0),
                gpui::transparent_black(),
                gpui::BorderStyle::default(),
            ));
        }
    });
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: color.a * alpha,
        ..color
    }
}
