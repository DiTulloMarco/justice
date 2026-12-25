//! Minimaps: a thin strip over the arrangement and over the piano roll showing the whole
//! song (or clip) at once, with a box around the part in view.
//!
//! Drag the box to scroll, drag either of its ends to zoom (the other end stays), press
//! outside it to centre the view there and keep dragging. The strip lines up with the
//! timeline under it.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    theme::Theme,
    timeline::{MAX_PX_PER_QUARTER, MIN_PX_PER_QUARTER, Timeline},
};
use gpui::{
    Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Rgba, canvas, div, fill, point,
    prelude::*, px, quad, size,
};
use justice_core::TICKS_PER_QUARTER;
use justice_i18n::tr;

/// Height of a minimap strip.
pub(crate) const HEIGHT: f32 = 22.0;
/// How close to an end of the box a press grabs that end, in pixels.
const END_GRAB: f32 = 5.0;
/// The narrowest the box can be made, in pixels of the strip.
const NARROWEST: f32 = 6.0;

/// Which view a minimap moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Minimap {
    Arrangement,
    Piano,
}

/// What a press on a minimap took hold of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    /// The box, `offset` ticks from its start.
    Pan {
        offset: f64,
    },
    /// Its start or its end.
    Start,
    End,
}

/// Where each minimap strip was painted.
#[derive(Default)]
pub(crate) struct Minimaps {
    pub arrangement: BoundsCell,
    pub piano: BoundsCell,
}

/// One thing a minimap shows: a span of ticks, a band of its height (0 top, 1 bottom), a
/// colour.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    pub from: u64,
    pub to: u64,
    pub top: f32,
    pub bottom: f32,
    pub color: Rgba,
}

/// The view a minimap shows and moves: the timeline, the width it has in pixels, the
/// ticks the strip spans, and the strip's horizontal extent (left, width).
#[derive(Clone, Copy)]
struct Frame {
    view: Timeline,
    view_width: f32,
    span: f64,
    left: f32,
    width: f32,
}

impl Frame {
    fn visible(&self) -> (f64, f64) {
        let start = self.view.scroll_tick;
        (
            start,
            start + f64::from(self.view_width / self.view.px_per_tick),
        )
    }

    fn x_of(&self, tick: f64) -> f32 {
        self.left + (tick / self.span.max(1.0)) as f32 * self.width
    }

    fn tick_at(&self, x: f32) -> f64 {
        (f64::from((x - self.left) / self.width.max(1.0)) * self.span).max(0.0)
    }
}

/// A minimap strip: `marks` over `span` ticks, the box around the visible part of `view`
/// (`view_width` pixels wide), the playhead at `playhead`. It lines up with `area` (the
/// timeline's painted bounds) and starts `inset` pixels into it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn strip(
    t: &Theme,
    which: Minimap,
    marks: Vec<Mark>,
    span: f64,
    view: Timeline,
    playhead: Option<f64>,
    area: &BoundsCell,
    inset: f32,
    cell: &BoundsCell,
    ws: &crate::region::WorkspaceHandle,
) -> impl IntoElement {
    let (area, painted) = (area.0.clone(), cell.0.clone());
    let background = t.canvas;
    let frame_ink = t.text;
    let head = t.record;
    div()
        .flex_none()
        .w_full()
        .h(px(HEIGHT))
        .relative()
        .help(match which {
            Minimap::Arrangement => {
                tr("Overview: the whole song. Drag the box to scroll, its ends to zoom")
            }
            Minimap::Piano => {
                tr("Overview: the whole clip. Drag the box to scroll, its ends to zoom")
            }
        })
        .border_b_1()
        .border_color(t.border)
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.press_minimap(which, event, cx);
            }),
        )
        .child(
            canvas(
                move |bounds, _, _| painted.set(Some(bounds)),
                move |bounds, (), window, _| {
                    window.paint_quad(fill(bounds, background));
                    let Some(area) = area.get() else {
                        return;
                    };
                    let left = f32::from(area.left()) + inset;
                    let width = (f32::from(area.right()) - left).max(1.0);
                    let frame = Frame {
                        view,
                        view_width: width,
                        span,
                        left,
                        width,
                    };
                    let top = f32::from(bounds.top()) + 3.0;
                    let height = f32::from(bounds.size.height) - 6.0;
                    for mark in &marks {
                        let x0 = frame.x_of(mark.from as f64);
                        let x1 = frame.x_of(mark.to as f64).max(x0 + 1.0);
                        let y0 = top + mark.top * height;
                        let y1 = (top + mark.bottom * height).max(y0 + 1.0);
                        window.paint_quad(fill(
                            Bounds::from_corners(point(px(x0), px(y0)), point(px(x1), px(y1))),
                            mark.color,
                        ));
                    }
                    if let Some(tick) = playhead {
                        let x = frame.x_of(tick);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x), bounds.top()),
                                size(px(1.0), bounds.size.height),
                            ),
                            head,
                        ));
                    }
                    // The box around what is in view.
                    let (from, to) = frame.visible();
                    let (x0, x1) = (frame.x_of(from), frame.x_of(to).min(left + width));
                    let shown = Bounds::from_corners(
                        point(px(x0), bounds.top() + px(1.0)),
                        point(px(x1.max(x0 + 2.0)), bounds.bottom() - px(1.0)),
                    );
                    window.paint_quad(quad(
                        shown,
                        px(3.0),
                        Rgba {
                            a: 0.08,
                            ..frame_ink
                        },
                        px(1.0),
                        Rgba {
                            a: 0.55,
                            ..frame_ink
                        },
                        gpui::BorderStyle::default(),
                    ));
                },
            )
            .size_full(),
        )
}

impl Workspace {
    /// The arrangement's minimap: each track a band, its clips in its colour.
    pub(crate) fn arrangement_minimap(&self, t: &Theme, playhead: f64) -> impl IntoElement {
        let tracks = &self.project.tracks;
        let rows = tracks.len().max(1) as f32;
        let marks = tracks
            .iter()
            .enumerate()
            .flat_map(|(index, track)| {
                let color = Rgba {
                    a: 0.85,
                    ..t.track_color(track)
                };
                let top = index as f32 / rows;
                let bottom = (index as f32 + 1.0) / rows - 0.25 / rows;
                track.clips.iter().map(move |clip| Mark {
                    from: clip.start_tick(),
                    to: clip.end_tick(),
                    top,
                    bottom,
                    color,
                })
            })
            .collect();
        strip(
            t,
            Minimap::Arrangement,
            marks,
            self.arrangement_minimap_span(),
            self.timeline,
            Some(playhead),
            &self.timeline_bounds,
            0.0,
            &self.minimaps.arrangement,
            &self.handle,
        )
    }

    /// The piano roll's minimap: the clip's notes, by pitch, in its track's colour.
    pub(crate) fn piano_minimap(&self, t: &Theme, playhead: f64) -> Option<impl IntoElement> {
        let (index, clip) = self.piano_clip()?;
        let color = t.track_color(&self.project.tracks[index]);
        let (low, high) = clip.notes.iter().fold((u8::MAX, u8::MIN), |(l, h), n| {
            (l.min(n.pitch), h.max(n.pitch))
        });
        let (low, high) = if low > high { (60, 60) } else { (low, high) };
        let rows = f32::from(high - low) + 1.0;
        let marks = clip
            .notes
            .iter()
            .map(|note| {
                let top = f32::from(high - note.pitch) / rows;
                Mark {
                    from: note.start_tick,
                    to: note.start_tick + note.duration_ticks,
                    top,
                    bottom: top + 1.0 / rows,
                    color,
                }
            })
            .collect();
        let start = clip.start_tick as f64;
        Some(strip(
            t,
            Minimap::Piano,
            marks,
            self.piano_minimap_span(),
            self.piano.view,
            (start..start + clip.length_ticks as f64)
                .contains(&playhead)
                .then_some(playhead - start),
            &self.piano.bounds,
            crate::piano_roll::KEYS_WIDTH,
            &self.minimaps.piano,
            &self.handle,
        ))
    }

    /// The view a minimap moves, and the ticks it spans.
    fn minimap_frame(&self, which: Minimap, span: Option<f64>) -> Option<Frame> {
        match which {
            Minimap::Arrangement => {
                let area = self.timeline_bounds.0.get()?;
                let width = f32::from(area.size.width);
                let view = self.timeline;
                let end = view.scroll_tick + f64::from(width / view.px_per_tick);
                Some(Frame {
                    view,
                    view_width: width,
                    span: span.unwrap_or_else(|| (self.content_ticks() as f64).max(end)),
                    left: f32::from(area.left()),
                    width,
                })
            }
            Minimap::Piano => {
                let area = self.piano.bounds.0.get()?;
                let left = f32::from(area.left()) + crate::piano_roll::KEYS_WIDTH;
                let width = (f32::from(area.right()) - left).max(1.0);
                let view = self.piano.view;
                let end = view.scroll_tick + f64::from(width / view.px_per_tick);
                // Notes may lie past the clip's end: they must be reachable too.
                let clip = self.piano_clip()?.1;
                let length = clip
                    .notes
                    .iter()
                    .map(|note| note.start_tick + note.duration_ticks)
                    .fold(clip.length_ticks, u64::max) as f64;
                Some(Frame {
                    view,
                    view_width: width,
                    span: span.unwrap_or_else(|| length.max(end)),
                    left,
                    width,
                })
            }
        }
    }

    /// The ticks the arrangement's minimap spans: the song, or what is in view if further.
    pub(crate) fn arrangement_minimap_span(&self) -> f64 {
        self.minimap_frame(Minimap::Arrangement, None)
            .map_or(self.content_ticks() as f64, |frame| frame.span)
    }

    /// The ticks the piano roll's minimap spans.
    pub(crate) fn piano_minimap_span(&self) -> f64 {
        self.minimap_frame(Minimap::Piano, None)
            .map_or(1.0, |frame| frame.span)
    }

    fn set_minimap_view(&mut self, which: Minimap, view: Timeline) {
        match which {
            Minimap::Arrangement => {
                self.auto_fit = false;
                self.timeline = view;
            }
            Minimap::Piano => self.piano.view = view,
        }
    }

    /// A press on a minimap: an end of the box, the box, or elsewhere (the view centres
    /// there). The drag that follows moves it.
    fn press_minimap(
        &mut self,
        which: Minimap,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(frame) = self.minimap_frame(which, None) else {
            return;
        };
        let x = f32::from(event.position.x);
        let tick = frame.tick_at(x);
        let (from, to) = frame.visible();
        let (x0, x1) = (frame.x_of(from), frame.x_of(to));
        let grab = if (x - x0).abs() <= END_GRAB && (x - x0).abs() <= (x - x1).abs() {
            Grab::Start
        } else if (x - x1).abs() <= END_GRAB {
            Grab::End
        } else if (x0..=x1).contains(&x) {
            Grab::Pan {
                offset: tick - from,
            }
        } else {
            let half = (to - from) / 2.0;
            let mut view = frame.view;
            view.scroll_tick = (tick - half).max(0.0);
            self.set_minimap_view(which, view);
            Grab::Pan { offset: half }
        };
        self.drag = Some(Drag::Minimap {
            which,
            grab,
            span: frame.span,
        });
        cx.notify();
    }

    /// Moves a minimap's view with the pointer.
    pub(crate) fn drag_minimap(
        &mut self,
        which: Minimap,
        grab: Grab,
        span: f64,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(frame) = self.minimap_frame(which, Some(span)) else {
            return;
        };
        let tick = frame.tick_at(f32::from(event.position.x));
        let (from, to) = frame.visible();
        let narrowest = f64::from(NARROWEST / frame.width) * span;
        let tpq = TICKS_PER_QUARTER as f32;
        let zoom = |ticks: f64| {
            (frame.view_width / ticks.max(1.0) as f32)
                .clamp(MIN_PX_PER_QUARTER / tpq, MAX_PX_PER_QUARTER / tpq)
        };
        let mut view = frame.view;
        match grab {
            Grab::Pan { offset } => view.scroll_tick = (tick - offset).max(0.0),
            Grab::Start => {
                let start = tick.min(to - narrowest).max(0.0);
                view.px_per_tick = zoom(to - start);
                view.scroll_tick = (to - f64::from(frame.view_width / view.px_per_tick)).max(0.0);
            }
            Grab::End => {
                let end = tick.max(from + narrowest);
                view.px_per_tick = zoom(end - from);
                view.scroll_tick = from;
            }
        }
        self.set_minimap_view(which, view);
        cx.notify();
    }
}
