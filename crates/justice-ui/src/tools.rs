//! The arrangement's tools, as in FL Studio: the pointer for everything as usual, the
//! slice tool that cuts clips where it is pressed, and the mute tool that silences them.
//!
//! The tool is picked in the arrangement header or with Alt+1, Alt+2, Alt+3. Slice and
//! mute replace the system cursor over the lanes with their buttons' pictures; over a clip
//! the slice tool is only the dashed line where it will cut. The piano roll has
//! the same three for its notes.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    icons::Icon,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    Bounds, Canvas, ClickEvent, Context, CursorStyle, DispatchPhase, Div, EntityId, Hitbox,
    HitboxBehavior, MouseMoveEvent, Pixels, Point, Rgba, TransformationMatrix, canvas, div, fill,
    point, prelude::*, px, size,
};
use justice_core::{Clip, ClipId, Coalesce};
use justice_i18n::{msg, tr};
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

    /// Its button in the toolbar, and its cursor over the lanes: one picture for both.
    fn button_icon(self) -> Icon {
        match self {
            Self::Pointer => Icon::Select,
            Self::Slice => Icon::Split,
            Self::Mute => Icon::ClipMute,
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Self::Pointer => tr("Pointer: select, move, draw"),
            Self::Slice => tr("Slice"),
            Self::Mute => tr("Mute"),
        }
    }
}

/// The tool buttons of a header (`place` names it): the current one lit, `pick` on a press.
pub(crate) fn picker(
    t: &Theme,
    ws: &crate::region::WorkspaceHandle,
    place: &'static str,
    current: Tool,
    pick: fn(&mut Workspace, Tool, &mut Context<'_, Workspace>),
) -> Div {
    let hover = t.control;
    // One segmented control, 26 px tall: 24 px buttons with 16 px icons.
    div()
        .flex()
        .items_center()
        .gap(px(1.0))
        .p(px(1.0))
        .h(px(26.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.canvas)
        .children(Tool::ALL.into_iter().map(|tool| {
            let on = tool == current;
            let ink = if on { t.accent } else { t.text_muted };
            div()
                .id((place, tool as usize))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.0))
                .rounded(theme::RADIUS_SMALL)
                .cursor_pointer()
                .when(on, |button| button.bg(widgets::menu_open(t)))
                .when(!on, |button| button.hover(move |style| style.bg(hover)))
                .child(crate::icons::icon(tool.button_icon(), 16.0, ink))
                .hint(tool.tip(), Some(crate::palette::Command::SetTool(tool)))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    pick(this, tool, cx);
                }))
        }))
}

/// The slice tool's cut line: dashes and gaps, as on its button.
const CUT_DASH: f32 = 4.0;
const CUT_GAP: f32 = 3.0;

/// The tool's cursor over the lanes, and the slice tool's cut line: drawn at the pointer
/// over everything, the system cursor hidden there. `view` is drawn again as the pointer
/// moves. The lanes are `area` less `inset` (top, left, bottom). `cut_at` says where a slice
/// at a point would cut: the line's x, top and height, from `area`'s corner, as the
/// point is.
pub(crate) fn overlay(
    tool: Tool,
    view: EntityId,
    area: &BoundsCell,
    inset: (Pixels, Pixels, Pixels),
    cut_at: impl Fn(Point<Pixels>) -> Option<(f32, f32, f32)> + 'static,
    t: &Theme,
) -> Canvas<Option<Hitbox>> {
    overlay_where(tool, view, area, inset, cut_at, |_| true, t)
}

/// [`overlay`] with places where the tools do nothing: where `acts_at` is false (a point
/// from `area`'s corner) the system cursor stays.
pub(crate) fn overlay_where(
    tool: Tool,
    view: EntityId,
    area: &BoundsCell,
    inset: (Pixels, Pixels, Pixels),
    cut_at: impl Fn(Point<Pixels>) -> Option<(f32, f32, f32)> + 'static,
    acts_at: impl Fn(Point<Pixels>) -> bool + 'static,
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
                point(area.left() + inset.1, area.top() + inset.0),
                point(area.right(), area.bottom() - inset.2),
            );
            Some(window.insert_hitbox(lanes_area, HitboxBehavior::Normal))
        },
        move |_, hitbox, window, cx| {
            let Some(hitbox) = hitbox else {
                return;
            };
            let hovered = hitbox.is_hovered(window);
            let at = window.mouse_position();
            let acts = paint_area
                .get()
                .is_none_or(|area| acts_at(point(at.x - area.left(), at.y - area.top())));
            if acts {
                window.set_cursor_style(CursorStyle::None, &hitbox);
            }
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    cx.notify(view);
                }
            });
            if !hovered || !acts {
                return;
            }
            // Over a clip the slice tool is its cut: the dashed line of its button, across
            // the clip where it will cut, and nothing else.
            if tool == Tool::Slice
                && let Some(area) = paint_area.get()
            {
                let from = point(at.x - area.left(), at.y - area.top());
                if let Some((x, top, height)) = cut_at(from) {
                    let (x, top) = (area.left() + px(x), area.top() + px(top));
                    let mut y = 0.0;
                    while y < height {
                        let dash = (height - y).min(CUT_DASH);
                        window.paint_quad(fill(
                            Bounds::new(point(x - px(1.5), top + px(y)), size(px(3.0), px(dash))),
                            dark,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(x - px(0.5), top + px(y + 0.5)),
                                size(px(1.0), px((dash - 1.0).max(1.0))),
                            ),
                            cut,
                        ));
                        y += CUT_DASH + CUT_GAP;
                    }
                    return;
                }
            }
            // The glyph: dark copies around a light one, so it reads on any colour.
            let glyph = 18.0;
            let origin = point(at.x - px(glyph / 2.0), at.y - px(glyph / 2.0));
            let path = tool.button_icon().path();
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

    /// Where the tools act in the arrangement, for [`overlay_where`]: not on its automation
    /// lanes, which the pointer edits whatever the tool.
    pub(crate) fn arrangement_tools_act(&self) -> impl Fn(Point<Pixels>) -> bool + 'static {
        let (rows, master) = (self.rows(), self.project.tracks.len());
        move |at| {
            let y = f32::from(at.y) - rows.top;
            rows.at(y)
                .is_none_or(|row| row != master && rows.lane_at(row, y).is_none())
        }
    }

    /// Where the slice tool would cut over the arrangement, for [`overlay`].
    pub(crate) fn arrangement_cut(
        &self,
    ) -> impl Fn(Point<Pixels>) -> Option<(f32, f32, f32)> + 'static {
        let (timeline, rows) = (self.timeline, self.rows());
        let snap = self
            .snap
            .then(|| (self.arrangement_grid, Arc::clone(self.transport.map())));
        move |at| {
            let ruler = rows.top;
            // Returns hold no clips to cut.
            let lane = rows
                .at(f32::from(at.y) - ruler)
                .filter(|lane| *lane < rows.tracks)?;
            let tick = timeline.x_to_tick(f32::from(at.x)).max(0.0);
            let tick = snap.as_ref().map_or(tick, |(grid, map)| {
                crate::grid::snap(tick, *grid, &timeline, map, 12.0).max(0.0)
            });
            Some((
                timeline.tick_to_x(tick),
                ruler + rows.top(lane) + 3.0,
                rows.room(lane).lanes_from() - 6.0,
            ))
        }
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
            &justice_core::Timing::of(&self.project),
        );
        Arc::make_mut(&mut self.project).next_id = next;
        let coalesce = if join {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.set_tracks(after, msg("Slice Clips"), coalesce, cx);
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
        let label = if muted {
            msg("Mute Clips")
        } else {
            msg("Unmute Clips")
        };
        let coalesce = if join {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.set_tracks(after, label, coalesce, cx);
    }

    /// Picks the piano roll's tool.
    pub(crate) fn set_piano_tool(&mut self, tool: Tool, cx: &mut Context<'_, Self>) {
        self.piano.tool = tool;
        cx.notify();
    }

    /// Where the slice tool would cut over the piano roll, for [`overlay`].
    pub(crate) fn piano_cut(&self) -> impl Fn(Point<Pixels>) -> Option<(f32, f32, f32)> + 'static {
        let geometry = self.piano_geometry().map(|(_, g)| g);
        let step = self.snap.then(|| self.piano_step());
        move |at| {
            let g = geometry?;
            let tick = g.tick_at(f32::from(at.x)).max(0.0);
            let tick = step.map_or(tick, |step| {
                let step = step.max(1) as f64;
                (tick / step).round() * step
            });
            let pitch = g.pitch_at(f32::from(at.y));
            Some((g.x_of(tick), g.y_of(pitch), g.row))
        }
    }

    /// A press on the piano roll's grid with the slice or mute tool; false with the pointer.
    pub(crate) fn press_notes_with_tool(
        &mut self,
        tick: f64,
        pitch: u8,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        match self.piano.tool {
            Tool::Pointer => return false,
            Tool::Slice => {
                let at = self.piano_snap(tick, free) as u64;
                self.slice_notes(at, tick, pitch..=pitch, false, cx);
                self.drag = Some(Drag::SliceNotes {
                    at,
                    last_pitch: pitch,
                });
            }
            Tool::Mute => {
                let muted = self.piano_clip().and_then(|(_, clip)| {
                    justice_core::notes::note_at(&clip.notes, tick.max(0.0) as u64, pitch)
                        .map(|note| (note.id, !note.muted))
                });
                if let Some((id, muted)) = muted {
                    self.mute_note(id, muted, false, cx);
                    self.drag = Some(Drag::MuteNotes { muted });
                }
            }
        }
        true
    }

    /// Cuts the notes of `pitches` at `at`. On the row pressed (a single pitch) that is the
    /// note under the pointer, at `tick`; rows a drag crosses are cut at the same place.
    fn slice_notes(
        &mut self,
        at: u64,
        tick: f64,
        pitches: std::ops::RangeInclusive<u8>,
        join: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let pressed = (!join)
            .then(|| {
                justice_core::notes::note_at(&clip.notes, tick.max(0.0) as u64, *pitches.start())
            })
            .flatten()
            .map(|note| note.id);
        let chosen = clip
            .notes
            .iter()
            .filter(|note| match pressed {
                Some(id) => note.id == id,
                None => pitches.contains(&note.pitch),
            })
            .map(|note| note.id)
            .collect();
        let mut next = self.project.next_id;
        let after = justice_core::notes::split(&clip.notes, &chosen, at, || {
            next += 1;
            next - 1
        });
        if next == self.project.next_id {
            return;
        }
        Arc::make_mut(&mut self.project).next_id = next;
        self.set_piano_notes(after, msg("Slice Notes"), joined(join), cx);
    }

    /// A slice drag over the piano roll: the rows the pointer reaches are cut there too.
    pub(crate) fn drag_slice_notes(
        &mut self,
        at: u64,
        last_pitch: u8,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((bounds, g)) = self.piano_geometry() else {
            return;
        };
        let pitch = g.pitch_at(f32::from(event.position.y - bounds.origin.y));
        if pitch == last_pitch {
            return;
        }
        let crossed = if pitch > last_pitch {
            last_pitch + 1..=pitch
        } else {
            pitch..=last_pitch - 1
        };
        self.slice_notes(at, at as f64, crossed, true, cx);
        self.drag = Some(Drag::SliceNotes {
            at,
            last_pitch: pitch,
        });
    }

    /// A mute drag over the piano roll: each note crossed takes the first one's state.
    pub(crate) fn drag_mute_notes(
        &mut self,
        muted: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some((bounds, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip())
        else {
            return;
        };
        let tick = g.tick_at(f32::from(event.position.x - bounds.origin.x));
        let pitch = g.pitch_at(f32::from(event.position.y - bounds.origin.y));
        let crossed = justice_core::notes::note_at(&clip.notes, tick.max(0.0) as u64, pitch)
            .filter(|note| note.muted != muted)
            .map(|note| note.id);
        if let Some(id) = crossed {
            self.mute_note(id, muted, true, cx);
        }
    }

    fn mute_note(
        &mut self,
        id: justice_core::NoteId,
        muted: bool,
        join: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let mut after = clip.notes.to_vec();
        for note in after.iter_mut().filter(|note| note.id == id) {
            note.muted = muted;
        }
        let label = if muted {
            msg("Mute Notes")
        } else {
            msg("Unmute Notes")
        };
        self.set_piano_notes(after, label, joined(join), cx);
    }
}

/// Whether an edit is part of the last undo step.
fn joined(join: bool) -> Coalesce {
    if join {
        Coalesce::WithPrevious
    } else {
        Coalesce::No
    }
}
