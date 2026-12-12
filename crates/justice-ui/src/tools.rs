//! The arrangement's tools, as in FL Studio: the pointer for everything as usual, the
//! slice tool that cuts clips where it is pressed, and the mute tool that silences them.
//!
//! The tool is picked in the arrangement header or with Alt+1, Alt+2, Alt+3. Slice and
//! mute replace the system cursor over the lanes with their own (scissors, a crossed
//! speaker); the slice tool also shows where it will cut, on the grid.

use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    icons::Icon,
    theme::{self, Theme},
    timeline::Timeline,
    widgets,
};
use gpui::{
    Bounds, Canvas, ClickEvent, Context, CursorStyle, DispatchPhase, EntityId, Hitbox,
    HitboxBehavior, MouseMoveEvent, Rgba, TransformationMatrix, canvas, div, fill, point,
    prelude::*, px, size,
};
use justice_core::{Clip, ClipId, Coalesce};
use std::{collections::BTreeSet, sync::Arc};

/// What a press in the arrangement's lanes does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Select, move, resize, draw clips.
    #[default]
    Pointer,
    /// Cut clips in two where pressed; drag up or down to cut the clips of other tracks at
    /// the same place.
    Slice,
    /// Mute or unmute the clip pressed, and every clip the drag then crosses.
    Mute,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::Pointer, Self::Slice, Self::Mute];

    fn icon(self) -> Icon {
        match self {
            Self::Pointer => Icon::Pointer,
            Self::Slice => Icon::Scissors,
            Self::Mute => Icon::Mute,
        }
    }

    /// Its name and shortcut, for tooltips and the shortcuts list.
    pub fn title(self) -> &'static str {
        match self {
            Self::Pointer => "Pointer (Alt+1)",
            Self::Slice => "Slice (Alt+2)",
            Self::Mute => "Mute (Alt+3)",
        }
    }
}

/// The tool buttons of the arrangement header: the current one lit.
pub(crate) fn picker(
    t: &Theme,
    ws: &crate::region::WorkspaceHandle,
    current: Tool,
) -> impl IntoElement {
    let hover = t.control;
    div()
        .flex()
        .items_center()
        .gap(px(1.0))
        .p(px(1.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.canvas)
        .children(Tool::ALL.into_iter().map(|tool| {
            let on = tool == current;
            let ink = if on { t.accent } else { t.text_muted };
            div()
                .id(tool.title())
                .flex()
                .items_center()
                .justify_center()
                .size(px(22.0))
                .rounded(theme::RADIUS_SMALL)
                .cursor_pointer()
                .when(on, |button| button.bg(widgets::menu_open(t)))
                .when(!on, |button| button.hover(move |style| style.bg(hover)))
                .child(crate::icons::icon(tool.icon(), 14.0, ink))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_tool(tool, cx);
                }))
        }))
}

/// The tool's cursor over the lanes, and the slice tool's cut line: drawn at the pointer
/// over everything, the system cursor hidden there. `view` is drawn again as the pointer
/// moves. `step` is the grid the cut snaps to (none: where the pointer is).
#[allow(clippy::too_many_arguments)]
pub(crate) fn overlay(
    tool: Tool,
    view: EntityId,
    timeline: Timeline,
    area: &BoundsCell,
    step: Option<u64>,
    lanes: usize,
    track_scroll: f32,
    t: &Theme,
) -> Canvas<Option<Hitbox>> {
    let (area, paint_area) = (area.0.clone(), area.0.clone());
    let (light, dark, cut) = (
        t.text,
        Rgba {
            a: 0.85,
            ..t.canvas
        },
        t.text,
    );
    canvas(
        move |_, window, _| {
            if tool == Tool::Pointer {
                return None;
            }
            let area = area.get()?;
            let lanes_area = Bounds::from_corners(
                point(area.left(), area.top() + theme::STRIP_HEIGHT),
                area.bottom_right(),
            );
            Some(window.insert_hitbox(lanes_area, HitboxBehavior::Normal))
        },
        move |_, hitbox, window, cx| {
            let Some(hitbox) = hitbox else {
                return;
            };
            window.set_cursor_style(CursorStyle::None, &hitbox);
            let hovered = hitbox.is_hovered(window);
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    cx.notify(view);
                }
            });
            if !hovered {
                return;
            }
            let at = window.mouse_position();
            if tool == Tool::Slice
                && let Some(area) = paint_area.get()
            {
                let row = f32::from(theme::TRACK_ROW_HEIGHT);
                let y = f32::from(at.y - area.top() - theme::STRIP_HEIGHT) + track_scroll;
                let lane = (y / row).floor();
                if lane >= 0.0 && (lane as usize) < lanes {
                    let tick = timeline.x_to_tick(f32::from(at.x - area.left())).max(0.0);
                    let tick = step.map_or(tick, |step| {
                        let step = step.max(1) as f64;
                        (tick / step).round() * step
                    });
                    let x = f32::from(area.left()) + timeline.tick_to_x(tick);
                    let top = f32::from(area.top() + theme::STRIP_HEIGHT) + lane * row
                        - track_scroll
                        + 3.0;
                    window.paint_quad(fill(
                        Bounds::new(point(px(x - 1.5), px(top)), size(px(3.0), px(row - 6.0))),
                        dark,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(x - 0.5), px(top + 1.0)),
                            size(px(1.0), px(row - 8.0)),
                        ),
                        cut,
                    ));
                }
            }
            // The glyph: dark copies around a light one, so it reads on any colour.
            let glyph = 18.0;
            let origin = match tool {
                // The blades' crossing a little up and right of the pointer.
                Tool::Slice => point(at.x + px(2.0), at.y - px(glyph - 2.0)),
                _ => point(at.x - px(glyph / 2.0), at.y - px(glyph / 2.0)),
            };
            let path = tool.icon().path();
            let unit = TransformationMatrix::unit();
            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                let shifted = Bounds::new(
                    point(origin.x + px(dx), origin.y + px(dy)),
                    size(px(glyph), px(glyph)),
                );
                window
                    .paint_svg(shifted, path.into(), unit, dark.into(), cx)
                    .ok();
            }
            window
                .paint_svg(
                    Bounds::new(origin, size(px(glyph), px(glyph))),
                    path.into(),
                    unit,
                    light.into(),
                    cx,
                )
                .ok();
        },
    )
}

impl Workspace {
    /// Picks the arrangement's tool.
    pub(crate) fn set_tool(&mut self, tool: Tool, cx: &mut Context<'_, Self>) {
        self.tool = tool;
        cx.notify();
    }

    /// A press in a lane with the slice or mute tool; false with the pointer (the press is
    /// handled as usual).
    pub(crate) fn press_with_tool(
        &mut self,
        lane: usize,
        x: f32,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let tick = self.timeline.x_to_tick(x).max(0.0);
        match self.tool {
            Tool::Pointer => false,
            Tool::Slice => {
                let at = self.snap_tick(tick, free) as u64;
                self.slice_lane(lane, at, false, cx);
                self.drag = Some(Drag::Slice {
                    at,
                    last_lane: lane,
                });
                true
            }
            Tool::Mute => {
                let Some(clip) =
                    justice_core::arrange::clip_at(&self.project.tracks, lane, tick as u64)
                else {
                    return true;
                };
                let muted = !clip.muted();
                let id = clip.id();
                self.mute_clips(&BTreeSet::from([id]), muted, false, cx);
                self.drag = Some(Drag::MuteClips {
                    muted,
                    committed: true,
                });
                true
            }
        }
    }

    /// Cuts the clip of `lane` that `at` falls inside, if any.
    fn slice_lane(&mut self, lane: usize, at: u64, join: bool, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(lane) else {
            return;
        };
        let inside: BTreeSet<ClipId> = track
            .clips
            .iter()
            .filter(|clip| clip.start_tick() < at && at < clip.end_tick())
            .map(Clip::id)
            .collect();
        if inside.is_empty() {
            return;
        }
        let mut next = self.project.next_id;
        let (after, _) = justice_core::arrange::split_clips(
            &self.project.tracks,
            &inside,
            at,
            || {
                let id = next;
                next += 1;
                id
            },
            self.frames_per_tick(),
        );
        Arc::make_mut(&mut self.project).next_id = next;
        let coalesce = if join {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.set_tracks(after, "Slice Clips", coalesce, cx);
    }

    /// A slice drag: the clips of each lane the pointer reaches are cut at the same place.
    pub(crate) fn drag_slice(
        &mut self,
        at: u64,
        last_lane: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(lane) = self.lane_under(event.position.y) else {
            return;
        };
        if lane == last_lane {
            return;
        }
        let (from, to) = (lane.min(last_lane), lane.max(last_lane));
        for crossed in from..=to {
            if crossed != last_lane {
                self.slice_lane(crossed, at, true, cx);
            }
        }
        self.drag = Some(Drag::Slice {
            at,
            last_lane: lane,
        });
    }

    /// A mute drag: each clip the pointer crosses takes the state the first one got.
    pub(crate) fn drag_mute(
        &mut self,
        muted: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(bounds), Some(lane)) = (
            self.timeline_bounds.0.get(),
            self.lane_under(event.position.y),
        ) else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let tick = self.timeline.x_to_tick(x).max(0.0) as u64;
        let Some(clip) = justice_core::arrange::clip_at(&self.project.tracks, lane, tick) else {
            return;
        };
        if clip.muted() != muted {
            let id = clip.id();
            self.mute_clips(&BTreeSet::from([id]), muted, true, cx);
        }
    }

    /// Mutes or unmutes clips; `join` makes it part of the last undo step.
    pub(crate) fn mute_clips(
        &mut self,
        clips: &BTreeSet<ClipId>,
        muted: bool,
        join: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let mut after = self.project.tracks.clone();
        let mut changed = false;
        for track in &mut after {
            if !track
                .clips
                .iter()
                .any(|clip| clips.contains(&clip.id()) && clip.muted() != muted)
            {
                continue;
            }
            for clip in &mut Arc::make_mut(track).clips {
                if clips.contains(&clip.id()) && clip.muted() != muted {
                    clip.set_muted(muted);
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
        let label = if muted { "Mute Clips" } else { "Unmute Clips" };
        let coalesce = if join {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.set_tracks(after, label, coalesce, cx);
    }
}
