//! The arrangement: track headers on the left, a custom-painted timeline on the right.
//!
//! The timeline is one canvas, not a tree of `div`s: grid lines, clips and note previews are
//! painted directly with viewport culling, as `DESIGN.md` §6 requires. The arrangement is a
//! cached region (`docs/gpui.md`); the playhead is painted over it by [`playhead`].

use crate::drag::Dragged;
use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    grid::GridMode,
    menu::MenuKind,
    region::{ProjectRef, Props, WorkspaceHandle},
    rows::Rows,
    theme::{self, Theme},
    timeline::Timeline,
    widgets::{self, Align, paint_text},
};
use gpui::{
    AnyElement, App, Bounds, Canvas, ClickEvent, ContentMask, Context, Div, ExternalPaths, Font,
    FontWeight, Hitbox, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Rgba, ScrollWheelEvent, SharedString, Window, canvas, div, fill, point,
    prelude::*, px, quad, size,
};
use justice_core::{Clip, ClipId, Project, TICKS_PER_QUARTER, Track, TrackKind, arrange};
use justice_i18n::{tr, tr_format, tr_plural};
use std::{cell::Cell, collections::BTreeSet, ops::Range, rc::Rc, sync::Arc};

/// Props of the arrangement region. The playhead is not one of them: it moves on every frame
/// during playback and is painted by [`playhead`] over the cached arrangement.
#[derive(Clone, PartialEq)]
pub(crate) struct ArrangementProps {
    pub project: ProjectRef,
    pub timeline: Timeline,
    /// Vertical scroll of the track lanes, in pixels.
    pub track_scroll: f32,
    pub selected: Option<usize>,
    /// Other selected tracks (Shift+click on headers).
    pub also_selected: Arc<std::collections::BTreeSet<justice_core::TrackId>>,
    pub selected_clips: Arc<BTreeSet<ClipId>>,
    pub grid: GridMode,
    pub snap: bool,
    /// The track being renamed and the name typed so far.
    /// The track being renamed, its text so far, and whether that text is all selected.
    /// The menu open, so the button that opened it is lit.
    pub open_menu: Option<MenuKind>,
    pub renaming: Option<(justice_core::TrackId, crate::text_input::Typed)>,
    /// The song marker being named, and its text so far.
    pub marker_renaming: Option<(justice_core::MarkerId, crate::text_input::Typed)>,
    /// Where the markers' flags are, for the pointer.
    pub marker_flags: crate::song_markers::Flags,
    /// Tracks whose takes are folded away.
    pub folded_takes: crate::take_lanes::FoldedTakes,
    /// The groups whose members are not shown.
    pub folded_groups: crate::take_lanes::FoldedTakes,
    /// The stretch of a take being dragged out.
    pub take_pick: Option<crate::take_lanes::TakePick>,
    /// The user's presets, which name a track's sound.
    pub presets: crate::user_presets::UserPresets,
    /// Where the rename field is painted, while it is edited.
    pub field_bounds: BoundsCell,
    /// Where the timeline canvas reports its bounds for hit-testing and the playhead.
    pub bounds: BoundsCell,
    /// Audio clips' waveforms.
    pub waveforms: crate::waveform::Waveforms,
    pub edge_cursor: crate::edge_cursor::EdgeCursor,
    pub lane_pictures: crate::automation::LanePictures,
    pub moving_knobs: MovingKnobs,
    /// Where the headers' level meters are.
    pub meters: crate::meters::MeterSlots,
    pub tool: crate::tools::Tool,
    /// The tempo lane, while it is shown.
    pub tempo_lane: Option<crate::tempo_lane::LaneProps>,
    /// The automation lanes open under the tracks, and the point of one pressed last.
    pub lanes: crate::automation::OpenLanes,
    pub touched: Option<(justice_core::Param, u64)>,
    /// What the master's lane shows, while it is open.
    pub master_lane: Option<justice_core::Param>,
    /// The tempo at the playhead ("128.00").
    pub tempo: SharedString,
    /// Hosted plug-ins' parameter names, for their lanes.
    pub param_names: Arc<std::collections::HashMap<justice_core::Param, String>>,
    /// The parameter being dragged and its value: a header writes its volume's or pan's.
    pub held_param: Option<(justice_core::Param, SharedString)>,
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

/// Where the headers' knobs are that automation moves, and what clips them there. They turn on
/// every frame of playback, so they are painted over the cached headers, like the mixer's
/// meters.
#[derive(Clone, Default)]
pub(crate) struct MovingKnobs(Rc<std::cell::RefCell<KnobPlaces>>);

/// Each knob's place, and what clips it.
type KnobPlaces = std::collections::HashMap<justice_core::Param, (Bounds<Pixels>, Bounds<Pixels>)>;

impl PartialEq for MovingKnobs {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl MovingKnobs {
    /// The room of `param`'s knob, left for [`Workspace::moving_knobs_overlay`].
    fn place(&self, param: justice_core::Param) -> AnyElement {
        let places = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                places.borrow_mut().insert(param, (bounds, clip));
            },
            |_, (), _, _| {},
        )
        .flex_none()
        .size(px(widgets::PAN_KNOB_SIZE))
        .into_any_element()
    }
}

impl Workspace {
    /// The headers' automated volume and pan knobs at the playhead.
    pub(crate) fn moving_knobs_overlay(&self, t: &Theme, position: f64) -> Canvas<()> {
        let knobs: Vec<(justice_core::Param, widgets::SmallKnob)> = self
            .project
            .tracks
            .iter()
            .flat_map(|track| {
                [
                    justice_core::Param::TrackVolume(track.id),
                    justice_core::Param::TrackPan(track.id),
                ]
                .into_iter()
                .filter_map(move |param| {
                    let lane = crate::automation::lane_of(track, param)?;
                    let value = lane.value_at(position.max(0.0))?;
                    Some((param, crate::controls::header_knob(t, param, value)))
                })
            })
            .collect();
        let places = self.moving_knobs.0.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let places = places.borrow();
                for (param, knob) in &knobs {
                    if let Some((bounds, clip)) = places.get(param) {
                        window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
                            knob.paint(*bounds, window, cx);
                        });
                    }
                }
            },
        )
    }
}

/// The × of an automation lane.
fn lane_close(t: &Theme, id: gpui::ElementId) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(|style| style.bg(t.control))
        .child(crate::icons::icon(
            crate::icons::Icon::Close,
            12.0,
            t.text_muted,
        ))
        .help(tr("Close the lane: its automation still plays"))
}

/// What is automated on a track: "Volume, Cutoff", the first four and how many more.
fn automated_names(
    track: &Track,
    names: &std::collections::HashMap<justice_core::Param, String>,
) -> Option<String> {
    let automated: Vec<String> = crate::automation::automated(track)
        .map(|param| {
            names
                .get(&param)
                .cloned()
                .unwrap_or_else(|| crate::names::param_name(param))
        })
        .collect();
    if automated.is_empty() {
        return None;
    }
    let names = automated[..automated.len().min(4)].join(", ");
    Some(if automated.len() > 4 {
        tr_format!(
            "{names} and {more} more",
            names = names,
            more = automated.len() - 4
        )
    } else {
        names
    })
}

impl Props for ArrangementProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .flex()
            .size_full()
            .overflow_hidden()
            .child(self.timeline_view(t, ws))
            .into_any_element()
    }
}

/// Props of the track headers, a region beside the timeline's: following playback scrolls
/// the timeline on every frame, and the headers are most of the arrangement's elements.
#[derive(Clone, PartialEq)]
pub(crate) struct HeadersProps {
    /// The arrangement's, without where the timeline is.
    props: ArrangementProps,
    /// The lanes' height the rows are placed for.
    height: Option<Pixels>,
}

impl ArrangementProps {
    /// The headers' props, and the timeline's without what only the headers show.
    pub(crate) fn split(mut self) -> (HeadersProps, Self) {
        let mut props = self.clone();
        props.timeline = Timeline {
            px_per_tick: 1.0,
            scroll_tick: 0.0,
        };
        let height = self.bounds.0.get().map(|bounds| bounds.size.height);
        self.tempo = SharedString::default();
        (HeadersProps { props, height }, self)
    }
}

impl Props for HeadersProps {
    fn render(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        window: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let props = &self.props;
        let rows = props.rows();
        // Tracks that can be on screen: enough to cover the window. Using the window and not
        // the region keeps this right on the frame a resize happens, before the region is
        // measured.
        let visible = rows.visible_tracks(f32::from(window.viewport_size().height));
        // The headers built again report theirs.
        props.moving_knobs.0.borrow_mut().clear();
        props.meters.clear();
        props
            .track_headers(t, ws, rows, visible)
            .h_full()
            .into_any_element()
    }
}

impl ArrangementProps {
    /// Where the rows are, in the lanes as last laid out.
    fn rows(&self) -> Rows {
        let tracks = arrange::first_return(&self.project.tracks);
        let rooms = crate::rows::rooms(
            &self.project.tracks,
            &self.folded_takes,
            &self.folded_groups,
            &self.lanes,
            self.master_lane.is_some(),
        );
        let mut rows = Rows::new(rooms, tracks);
        rows.scroll = self.track_scroll;
        rows.height = self.bounds.0.get().map_or(0.0, |bounds| {
            f32::from(bounds.size.height) - self.lanes_top()
        });
        rows.top = self.lanes_top();
        rows
    }

    /// Where the lanes begin: under the ruler, and the tempo lane when it is shown.
    fn lanes_top(&self) -> f32 {
        f32::from(theme::RULER_HEIGHT)
            + if self.tempo_lane.is_some() {
                crate::tempo_lane::HEIGHT
            } else {
                0.0
            }
    }

    /// Headers for the tracks in `visible` and the returns only: a project with hundreds of tracks builds the
    /// dozen that can be seen (`docs/gpui.md` rule 6).
    fn track_headers(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        rows: Rows,
        visible: Range<usize>,
    ) -> Div {
        // Without tracks, the "Add track" row is first (row 0 would be the returns).
        let offset = if rows.tracks == 0 {
            -rows.scroll
        } else {
            rows.top(visible.start)
        };
        let project = &self.project;
        let add_track = visible.end >= rows.tracks;
        // The foot: the returns, the master's lane while it is open, and the button that
        // adds a return. It stays put, or follows the tracks when it is too tall for that.
        let foot = div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(t.border)
            .mt(px(-1.0))
            .children(
                (rows.tracks..project.tracks.len())
                    .map(|index| self.track_column(t, ws, index, rows.room(index))),
            )
            .children(
                self.master_lane
                    .map(|param| self.master_lane_header(t, ws, param)),
            )
            .child(add_return_row(t, ws));
        let (pinned, flowing) = if rows.pinned() {
            (Some(foot), None)
        } else {
            (None, Some(foot))
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::TRACK_HEADER_WIDTH)
            .bg(t.panel)
            .child(self.tempo_cell(t, ws))
            .when(self.tempo_lane.is_some(), |column| {
                column.child(crate::tempo_lane::header(t))
            })
            .child(
                div()
                    .id("track-headers")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .on_scroll_wheel(ws.listener(Workspace::on_track_scroll))
                    // Below the last track: the last place, or a new track.
                    .on_drop(
                        ws.listener(|this, dragged: &crate::drag::DraggedTrack, _, cx| {
                            this.drop_track(dragged.0, None, cx);
                        }),
                    )
                    .on_drop(ws.listener(|this, dragged: &Dragged, _, cx| {
                        this.drop_on_header(dragged, None, cx);
                    }))
                    .on_drop(ws.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.drop_paths_on_header(paths.paths(), None, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .mt(px(offset))
                            .children(
                                visible
                                    .filter(|index| !rows.room(*index).is_hidden())
                                    .map(|index| self.track_column(t, ws, index, rows.room(index))),
                            )
                            .when(add_track, |column| column.child(add_track_row(t, ws)))
                            .children(flowing),
                    ),
            )
            .children(pinned)
    }

    /// The header of track `index` and those of its open automation lanes, under it.
    fn track_column(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        index: usize,
        room: crate::rows::TrackRoom,
    ) -> Div {
        let track = &self.project.tracks[index];
        let open = self.lanes.get(&track.id).map_or(&[][..], Vec::as_slice);
        // What is automated without a lane: said on the last one.
        let more = crate::automation::unopened(track, open).len();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(self.header_row(t, ws, index, room.lanes_from()))
            .children(open.iter().enumerate().map(|(place, param)| {
                let more = if place + 1 == open.len() { more } else { 0 };
                self.lane_header(t, ws, index, place, *param, more)
            }))
    }

    /// The header of an automation lane: what it shows, to choose from a menu, and its ×;
    /// under them how many more parameters are automated.
    fn lane_header(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        index: usize,
        place: usize,
        param: justice_core::Param,
        more: usize,
    ) -> Div {
        let id = index * 1_000 + place;
        let kind = crate::menu::MenuKind::AutomationLane(index, place);
        let name = self.lane_name(param);
        let chooser = self.lane_chooser(t, ws, ("lane-chooser", id).into(), kind, name, 130.0);
        let close = lane_close(t, ("lane-close", id).into()).on_click(ws.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.close_lane(index, place, cx);
            },
        ));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .gap(px(1.0))
            .h(px(crate::rows::LANE))
            .pl(px(22.0))
            .pr(px(4.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(chooser)
                    .child(close),
            )
            .when(more > 0, |column| {
                column.child(
                    div().flex().child(
                        div()
                            .id(("lane-show-all", id))
                            .px(px(2.0))
                            .text_size(theme::FONT_SMALL)
                            .text_color(t.accent)
                            .cursor_pointer()
                            .child(tr_plural!("{n} more: show all", "{n} more: show all", more))
                            .help(tr(
                                "Show all: a lane for each control of this track that has \
                                 automation",
                            ))
                            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                                this.open_every_lane(index, cx);
                            })),
                    ),
                )
            })
    }

    /// The button on a track's header that opens and closes its automation lanes: lit while
    /// they are open, in the track's colour while closed ones hold automation.
    fn lanes_button(&self, t: &Theme, ws: &WorkspaceHandle, index: usize) -> AnyElement {
        let track = &self.project.tracks[index];
        let open = self.lanes.contains_key(&track.id);
        let automated = crate::automation::has_automation(track);
        let ink = if open {
            t.accent
        } else if automated {
            t.track_color(track)
        } else {
            t.text_muted
        };
        let hover = t.control;
        let help: SharedString = match automated_names(track, &self.param_names) {
            Some(names) => tr_format!(
                "Automation of {names} [Click] open or close its lanes",
                names = names
            )
            .into(),
            None => tr(
                "Automation: how a control of this track moves over time [Click] open or close \
                 its lanes",
            )
            .into(),
        };
        div()
            .id(("track-lanes", index))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(theme::RADIUS_SMALL)
            .cursor_pointer()
            .when(open, |button| button.bg(widgets::menu_open(t)))
            .when(!open, |button| button.hover(move |style| style.bg(hover)))
            .child(crate::icons::icon(
                crate::icons::Icon::AutomationCurve,
                14.0,
                ink,
            ))
            .help(help)
            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_track_lanes(index, cx);
            }))
            .into_any_element()
    }

    /// The header of track `index`, `height` tall.
    fn header_row(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        index: usize,
        height: f32,
    ) -> gpui::Stateful<Div> {
        let project = &self.project;
        let track = &project.tracks[index];
        let drop_tint = widgets::mix_over(t.panel, t.accent, 0.22);
        let renaming = self.renaming.as_ref().filter(|(id, _)| *id == track.id);
        let name = match renaming {
            Some((_, typed)) => rename_field(t, typed, &self.field_bounds, RENAME_HEIGHT),
            None => div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(group_fold(t, ws, track, &self.folded_groups))
                .child(track_name(t, ws, index, track, silenced(project, track)))
                .children(crate::take_lanes::toggle(t, ws, track, &self.folded_takes))
                .into_any_element(),
        };
        let volume = justice_core::Param::TrackVolume(track.id);
        let pan = justice_core::Param::TrackPan(track.id);
        let knob = |param| {
            if crate::automation::is_automated(project, param) {
                let room = self.moving_knobs.place(param);
                crate::controls::small_knob(t, ws, project, param, room)
            } else if param == pan {
                crate::controls::pan_knob(t, ws, project, param)
            } else {
                crate::controls::volume_knob(t, ws, project, param)
            }
        };
        // While one of them turns, its value is written in the instrument's place.
        let turned = self
            .held_param
            .as_ref()
            .filter(|(param, _)| *param == volume || *param == pan)
            .map(|(_, value)| value.clone());
        let turning = turned.is_some();
        let sound = turned
            .or_else(|| place_in_groups(project, track))
            .unwrap_or_else(|| sound_name(track, &self.presets));
        let bus = track.kind == TrackKind::Bus;
        let controls = div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .when(!bus, |line| {
                line.child(knob(volume))
                    .child(knob(pan))
                    .child(div().flex_none().w(px(4.0)))
            })
            .child(self.lanes_button(t, ws, index));
        track_header(
            t,
            index,
            track,
            header_help(project, track),
            self.selected == Some(index) || self.also_selected.contains(&track.id),
            silenced(project, track),
            height,
            indent(project, track),
            name,
            if track.frozen.is_some() && !turning {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(ice(t))
                    .child(tr("Frozen"))
                    .child(crate::icons::icon(
                        crate::icons::Icon::Snowflake,
                        12.0,
                        ice(t),
                    ))
                    .into_any_element()
            } else {
                widgets::line(sound).into_any_element()
            },
            crate::monitoring::header_chips(index, track, t, ws),
            controls,
            crate::meters::header_meter(t, &self.meters, index).into_any_element(),
        )
        .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
            // Picking a track sets clips and notes aside:
            // Delete and Ctrl+D then act on the track, not
            // on what was chosen before.
            this.clips.selection = Default::default();
            this.piano.selection = Default::default();
            this.pane = crate::app::Pane::Arrangement;
            if event.click_count() >= 2 {
                this.open_track_devices(index, cx);
            } else if event.modifiers().shift {
                this.toggle_track_selection(index, cx);
            } else {
                this.select_track(index, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            ws.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                // Keep a multiple selection when the menu is
                // opened on one of its tracks.
                let id = this.project.tracks[index].id;
                if !this.also_selected.contains(&id) {
                    this.select_track(index, cx);
                }
                this.open_menu_at(
                    crate::menu::MenuKind::Track(index),
                    event.position,
                    window,
                    cx,
                );
            }),
        )
        .on_drag(crate::drag::DraggedTrack(track.id), {
            let (theme, name) = (t.clone(), track.name.clone());
            move |_, _, _, cx| crate::drag::track_ghost(&name, &theme, cx)
        })
        .drag_over::<crate::drag::DraggedTrack>(move |style, _, _, _| style.bg(drop_tint))
        .on_drop(
            ws.listener(move |this, dragged: &crate::drag::DraggedTrack, _, cx| {
                this.drop_track(dragged.0, Some(index), cx);
            }),
        )
        .drag_over::<Dragged>(move |style, _, _, _| style.bg(drop_tint))
        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_tint))
        .on_drop(ws.listener(move |this, dragged: &Dragged, _, cx| {
            this.drop_on_header(dragged, Some(index), cx);
        }))
        .on_drop(ws.listener(move |this, paths: &ExternalPaths, _, cx| {
            this.drop_paths_on_header(paths.paths(), Some(index), cx);
        }))
    }

    /// The last row: the master's automation lane, with its name, what it shows and its ×.
    fn master_lane_header(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        param: justice_core::Param,
    ) -> Div {
        let kind = crate::menu::MenuKind::Automation(self.project.tracks.len());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .relative()
            .h(px(crate::rows::LANE))
            .pl(px(12.0))
            .pr(px(4.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(4.0))
                    .bg(t.text),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(theme::FONT_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child(widgets::line(tr("Master"))),
            )
            .child(self.lane_chooser(
                t,
                ws,
                "master-lane-chooser".into(),
                kind,
                self.lane_name(param),
                104.0,
            ))
            .child(
                lane_close(t, "master-lane-close".into()).on_click(
                    ws.listener(|this, _: &ClickEvent, _, cx| this.close_master_lane(cx)),
                ),
            )
    }

    /// Left of the ruler: the button of the tempo lane, and the tempo at the playhead.
    fn tempo_cell(&self, t: &Theme, ws: &WorkspaceHandle) -> Div {
        let open = self.tempo_lane.is_some();
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .h(theme::RULER_HEIGHT)
            .px(px(5.0))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .id("tempo-lane-button")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(22.0))
                    .px(px(10.0))
                    .rounded(theme::RADIUS_SMALL)
                    .bg(if open { widgets::menu_open(t) } else { t.control })
                    .when(!open, |button| button.hover(move |style| style.bg(hover)))
                    .cursor_pointer()
                    .text_size(theme::FONT_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if open { t.accent } else { t.text_muted })
                    .child("♩")
                    .child(tr("Tempo"))
                    .hint(
                        tr("Tempo lane: the song's tempo and time signatures along it [Click] open or close it"),
                        Some(crate::palette::Command::ToggleTempoLane),
                    )
                    .on_click(
                        ws.listener(|this, _: &ClickEvent, _, cx| this.toggle_tempo_lane(cx)),
                    ),
            )
            .child(
                div()
                    .font_family(theme::mono_font())
                    .text_size(theme::FONT_TEXT)
                    .text_color(t.text)
                    .child(self.tempo.clone()),
            )
    }

    /// What a lane of `param` is headed: a plug-in's parameter by its own name.
    fn lane_name(&self, param: justice_core::Param) -> String {
        self.param_names
            .get(&param)
            .cloned()
            .unwrap_or_else(|| crate::names::lane_name(param))
    }

    /// What a lane shows, as a button that opens the list of what it could, `width` wide.
    fn lane_chooser(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        id: gpui::ElementId,
        kind: crate::menu::MenuKind,
        name: String,
        width: f32,
    ) -> gpui::Stateful<Div> {
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(4.0))
            .w(px(width))
            .h(px(22.0))
            .px(px(8.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(if self.open_menu == Some(kind) {
                widgets::menu_open(t)
            } else {
                t.control
            })
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .text_size(theme::FONT_TEXT)
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(widgets::line(name)),
            )
            .child(div().flex_none().text_color(t.text_muted).child("▾"))
            .help(tr(
                "Automation lane: the control of this track it shows [Click] choose another",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
                this.open_menu_at(kind, event.position(), window, cx);
            }))
    }

    fn timeline_view(&self, t: &Theme, ws: &WorkspaceHandle) -> impl IntoElement {
        let scene = Scene {
            project: self.project.project.clone(),
            timeline: self.timeline,
            rows: self.rows(),
            selected: self.selected,
            selected_clips: self.selected_clips.clone(),
            grid: self.grid,
            map: self.project.project.tempo_map(),
            tempo_lane: self.tempo_lane.clone(),
            theme: t.clone(),
            waveforms: self.waveforms.clone(),
            lanes: self.lanes.clone(),
            touched: self.touched,
            master_lane: self.master_lane,
            lane_pictures: self.lane_pictures.clone(),
            take_pick: self.take_pick,
            marker_flags: self.marker_flags.clone(),
        };
        let marker_field = crate::song_markers::rename_field(
            t,
            &self.project,
            &self.timeline,
            self.marker_renaming.as_ref(),
            &self.field_bounds,
        );
        let bounds_cell = self.bounds.0.clone();
        let scene = Rc::new(scene);
        let hit_scene = Rc::clone(&scene);
        let edge_cursor = self.edge_cursor.clone();
        let resized = ws.clone();

        div()
            .id("timeline")
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .overflow_hidden()
            .help(tr("Arrangement: the song's clips on their tracks [Drag] move a clip or its ends [Double-click] open it [Drag empty space] draw or select [Shift+drag] select [Ctrl+scroll] zoom"))
            .child(crate::ruler::strips())
            .when(self.tempo_lane.is_some(), |timeline| {
                timeline.child(crate::tempo_lane::strips())
            })
            .on_scroll_wheel(ws.listener(Workspace::on_timeline_scroll))
            .on_drop(ws.listener(|this, dragged: &Dragged, window, cx| {
                let pointer = window.mouse_position();
                let lane = this.lane_under(pointer.y);
                this.drop_on_timeline(dragged, lane, pointer.x, cx);
            }))
            // Files from the file manager, a whole song included.
            .on_drop(ws.listener(|this, paths: &ExternalPaths, window, cx| {
                let pointer = window.mouse_position();
                let lane = this.lane_under(pointer.y);
                this.drop_paths_on_timeline(paths.paths(), lane, pointer.x, cx);
            }))
            .on_mouse_down(MouseButton::Left, ws.listener(Workspace::on_timeline_click))
            .on_mouse_down(
                MouseButton::Right,
                ws.listener(Workspace::on_timeline_right_click),
            )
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
                if let Some(bounds) = this.timeline_bounds.0.get() {
                    this.hover_marker_lane(
                        f32::from(event.position.x - bounds.origin.x),
                        f32::from(event.position.y - bounds.origin.y),
                        event.modifiers.alt,
                        cx,
                    );
                }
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
                    move |bounds, window, cx| {
                        // The rows were placed for the last height: once more for this one,
                        // the headers' too.
                        let before = bounds_cell.replace(Some(bounds));
                        if before.is_none_or(|before| before.size.height != bounds.size.height) {
                            window.request_animation_frame();
                            resized.after_frame(cx, |_, cx| cx.notify());
                        }
                        let strips = strip_hitboxes(&hit_scene, bounds, window);
                        let lanes = lane_hitboxes(&hit_scene, bounds, window);
                        let flags = crate::song_markers::prepaint(
                            &hit_scene.project,
                            &hit_scene.timeline,
                            &hit_scene.theme,
                            &hit_scene.marker_flags,
                            bounds,
                            window,
                        );
                        (clip_edge_hitboxes(&hit_scene, bounds, window), strips, lanes, flags)
                    },
                    move |bounds, (edges, strips, lanes, (flags, flag_boxes)), window, cx| {
                        crate::help::over(strips, tr(crate::take_lanes::HELP), window);
                        crate::help::over(
                            lanes,
                            tr("Automation lane: how a control moves over time [Click] add a point [Drag] move it [Double-click] remove it [Shift+drag] bend the line"),
                            window,
                        );
                        crate::help::over(flag_boxes, crate::song_markers::help_text(), window);
                        edge_cursor.claim("clips", &edges, window);
                        paint_timeline(&scene, bounds, window, cx);
                        crate::song_markers::paint(flags, bounds, window, cx);
                    },
                )
                .size_full(),
            )
            .children(marker_field)
    }
}

/// Everything the timeline paint closure needs, captured by value.
struct Scene {
    project: Arc<Project>,
    timeline: Timeline,
    rows: Rows,
    selected: Option<usize>,
    selected_clips: Arc<BTreeSet<ClipId>>,
    grid: GridMode,
    /// The song's bars and beats.
    map: justice_core::TempoMap,
    tempo_lane: Option<crate::tempo_lane::LaneProps>,
    theme: Theme,
    waveforms: crate::waveform::Waveforms,
    lanes: crate::automation::OpenLanes,
    touched: Option<(justice_core::Param, u64)>,
    master_lane: Option<justice_core::Param>,
    lane_pictures: crate::automation::LanePictures,
    take_pick: Option<crate::take_lanes::TakePick>,
    marker_flags: crate::song_markers::Flags,
}

/// The takes' strips under each visible track, for the bar's text.
fn strip_hitboxes(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window) -> Vec<Hitbox> {
    let row = f32::from(theme::TRACK_ROW_HEIGHT);
    let rows = scene.rows.clone().in_lanes(bounds);
    let top = bounds.origin.y + px(rows.top);
    let lanes = Bounds::new(
        point(bounds.origin.x, top),
        size(bounds.size.width, px(rows.tracks_view())),
    );
    let visible = rows.visible_tracks(rows.tracks_view());
    window.with_content_mask(Some(ContentMask { bounds: lanes }), |window| {
        let mut strips = Vec::new();
        for (track, index) in scene.project.tracks[visible.clone()].iter().zip(visible) {
            let under = rows.room(index).takes;
            if under <= 0.0 {
                continue;
            }
            for clip in &track.clips {
                let Clip::Audio(audio) = clip else { continue };
                let x0 = scene.timeline.tick_to_x(clip.start_tick() as f64);
                let x1 = scene.timeline.tick_to_x(clip.end_tick() as f64);
                if audio.takes.len() < 2 || x1 < 0.0 || x0 > f32::from(bounds.size.width) {
                    continue;
                }
                let height = (audio.takes.len() as f32 * crate::take_lanes::STRIP).min(under);
                strips.push(window.insert_hitbox(
                    Bounds::new(
                        point(bounds.origin.x + px(x0), top + px(rows.top(index) + row)),
                        size(px(x1 - x0), px(height)),
                    ),
                    HitboxBehavior::Normal,
                ));
            }
        }
        strips
    })
}

/// The open automation lanes in view, for the bar's text.
fn lane_hitboxes(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window) -> Vec<Hitbox> {
    let rows = scene.rows.clone().in_lanes(bounds);
    let top = bounds.origin.y + px(rows.top);
    let lanes = Bounds::new(
        point(bounds.origin.x, top),
        size(bounds.size.width, px(rows.tracks_view())),
    );
    let place = |index: usize| {
        let count = rows.room(index).lanes;
        (count > 0).then(|| (rows.lane_top(index, 0), count as f32 * crate::rows::LANE))
    };
    let mut boxes: Vec<Hitbox> =
        window.with_content_mask(Some(ContentMask { bounds: lanes }), |window| {
            rows.visible_tracks(rows.tracks_view())
                .filter_map(place)
                .map(|(y, height)| lane_box(bounds, top + px(y), height, window))
                .collect()
        });
    // The returns' at the foot, and the master's, which is its whole row.
    let master = scene.master_lane.map(|_| {
        let index = scene.project.tracks.len();
        (rows.top(index), rows.row_height(index))
    });
    let all = Bounds::new(lanes.origin, size(bounds.size.width, px(rows.height)));
    window.with_content_mask(Some(ContentMask { bounds: all }), |window| {
        for (y, height) in rows.foot().filter_map(place).chain(master) {
            boxes.push(lane_box(bounds, top + px(y), height, window));
        }
    });
    boxes
}

fn lane_box(bounds: Bounds<Pixels>, top: Pixels, height: f32, window: &mut Window) -> Hitbox {
    window.insert_hitbox(
        Bounds::new(
            point(bounds.origin.x, top),
            size(bounds.size.width, px(height)),
        ),
        HitboxBehavior::Normal,
    )
}

/// A thin hitbox over the right end of each visible clip: the pointer shows it can be resized.
fn clip_edge_hitboxes(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window) -> Vec<Hitbox> {
    let ruler = px(scene.rows.top);
    let row = theme::TRACK_ROW_HEIGHT;
    let rows = scene.rows.clone().in_lanes(bounds);
    let top = bounds.origin.y + ruler;
    // Only the tracks have clips, and a pinned foot covers those under it.
    let lanes = Bounds::new(
        point(bounds.origin.x, top),
        size(bounds.size.width, px(rows.tracks_view())),
    );
    let visible = rows.visible_tracks(rows.tracks_view());
    window.with_content_mask(Some(ContentMask { bounds: lanes }), |window| {
        let mut edges = Vec::new();
        for (track, index) in scene.project.tracks[visible.clone()].iter().zip(visible) {
            let top = top + px(rows.top(index));
            if track.frozen.is_some() {
                continue;
            }
            for clip in &track.clips {
                let x0 = scene.timeline.tick_to_x(clip.start_tick() as f64);
                let x1 = scene.timeline.tick_to_x(clip.end_tick() as f64);
                if x1 < 0.0 || x1 > f32::from(bounds.size.width) {
                    continue;
                }
                let next = track
                    .clips
                    .iter()
                    .filter(|other| {
                        other.start_tick() >= clip.end_tick() && other.id() != clip.id()
                    })
                    .map(|other| scene.timeline.tick_to_x(other.start_tick() as f64))
                    .reduce(f32::min);
                let (from, to) = crate::clips::edge_zone(x0, x1, next);
                edges.push(window.insert_hitbox(
                    Bounds::new(
                        point(bounds.origin.x + px(from), top + px(4.0)),
                        size(px(to - from), row - px(9.0)),
                    ),
                    HitboxBehavior::Normal,
                ));
                // Its start, which trims it.
                let (from, to) = crate::clips::start_zone(x0, x1);
                if to > from {
                    edges.push(window.insert_hitbox(
                        Bounds::new(
                            point(bounds.origin.x + px(from), top + px(4.0)),
                            size(px(to - from), row - px(9.0)),
                        ),
                        HitboxBehavior::Normal,
                    ));
                }
            }
        }
        edges
    })
}

/// The time selection, the loop and the playhead, painted over the cached arrangement where
/// the timeline was last drawn.
///
/// One element with a few quads: during playback this, the clock and the window chrome are all
/// that is drawn again on each frame, and dragging a selection redraws only this.
/// A Shift+drag selection box: its two corners (a tick, a height under the ruler) and the
/// track scroll they are measured against.
pub(crate) type ClipBox = ((f64, f32), (f64, f32), f32);

#[allow(clippy::too_many_arguments)]
pub(crate) fn overlay(
    t: &Theme,
    timeline: Timeline,
    tick: f64,
    selection: Option<(f64, f64)>,
    // Whether the selection is what the keys act on (or loops); else it is drawn faintly.
    active: bool,
    looping: bool,
    resizing: bool,
    // A Shift+drag selection box: its two corners (tick, height under the ruler) and the
    // track scroll they are measured against.
    clip_box: Option<ClipBox>,
    // Where a click in the markers' lane would add one.
    marker_plus: Option<f32>,
    // Where the lanes begin under the timeline's top.
    lanes_top: f32,
    bounds: &BoundsCell,
    edge_cursor: crate::edge_cursor::EdgeCursor,
    // The playhead is being dragged by its head.
    grabbing: bool,
    // The fade handles of the audio clip under the pointer.
    rings: Option<crate::clips::FadeRings>,
) -> Canvas<(Vec<Hitbox>, Option<Hitbox>)> {
    let box_ink = t.text;
    let cell = bounds.0.clone();
    let prepaint_cell = bounds.0.clone();
    let color = t.record;
    // A plain selection is neutral; a looped one takes the accent, as Ableton's loop brace.
    let range = if looping { t.accent } else { t.text_muted };
    let accent = t.accent;
    canvas(
        // The selection's edges can be dragged: a thin hitbox over each shows the resize
        // cursor. They do not block the timeline's own mouse handling underneath.
        move |_, window, _| {
            let Some(bounds) = prepaint_cell.get() else {
                return (Vec::new(), None);
            };
            let width = f32::from(bounds.size.width);
            // The playhead's head shows a hand: it can be grabbed and moved. While it is,
            // the hand stays closed over the whole timeline.
            let head = {
                let x = timeline.tick_to_x(tick);
                let (w, h) = crate::icons::PLAYHEAD_SIZE;
                let area = if grabbing {
                    Some(bounds)
                } else {
                    (0.0..=width).contains(&x).then(|| {
                        Bounds::new(
                            point(
                                bounds.origin.x + px(x.floor() - w / 2.0),
                                bounds.origin.y + theme::RULER_HEIGHT - px(h),
                            ),
                            size(px(w + 1.0), px(h)),
                        )
                    })
                };
                area.map(|area| window.insert_hitbox(area, HitboxBehavior::Normal))
            };
            let Some((start, end)) = selection.filter(|_| active) else {
                return (Vec::new(), head);
            };
            let edges = window.with_content_mask(Some(ContentMask { bounds }), |window| {
                [start, end]
                    .into_iter()
                    .map(|tick| timeline.tick_to_x(tick))
                    .filter(|x| (0.0..=width).contains(x))
                    .map(|x| {
                        window.insert_hitbox(
                            Bounds::new(
                                point(bounds.origin.x + px(x - EDGE_GRAB), bounds.origin.y),
                                size(px(2.0 * EDGE_GRAB), bounds.size.height),
                            ),
                            HitboxBehavior::Normal,
                        )
                    })
                    .collect()
            });
            (edges, head)
        },
        move |_, (edges, head), window, cx| {
            if let Some(head) = &head {
                let hand = if grabbing {
                    gpui::CursorStyle::ClosedHand
                } else {
                    gpui::CursorStyle::OpenHand
                };
                window.set_cursor_style(hand, head);
            }
            // Justice's resize cursor shows over them, and while one is dragged.
            edge_cursor.claim("selection", &edges, window);
            let _ = resizing;
            let Some(bounds) = cell.get() else { return };
            let width = f32::from(bounds.size.width);
            if let Some(rings) = &rings {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    crate::clips::paint_fade_rings(window, bounds.origin, rings);
                });
            }
            if let Some((start, end)) = selection {
                let x0 = timeline.tick_to_x(start).clamp(0.0, width);
                let x1 = timeline.tick_to_x(end).clamp(0.0, width);
                if x1 > x0 {
                    paint_range(
                        window,
                        (bounds, lanes_top),
                        x0,
                        x1,
                        range,
                        accent,
                        active,
                        looping,
                    );
                    if active {
                        paint_clear(window, cx, bounds, x0, x1, box_ink);
                    }
                }
            }
            if let Some((from, to, scroll)) = clip_box {
                let height = f32::from(bounds.size.height);
                let ruler = lanes_top;
                let x = |tick: f64| timeline.tick_to_x(tick).clamp(0.0, width);
                let y = |at: f32| (at - scroll + ruler).clamp(ruler, height);
                let (x0, x1) = (x(from.0.min(to.0)), x(from.0.max(to.0)));
                let (y0, y1) = (y(from.1.min(to.1)), y(from.1.max(to.1)));
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    window.paint_quad(quad(
                        Bounds::from_corners(
                            point(bounds.origin.x + px(x0), bounds.origin.y + px(y0)),
                            point(bounds.origin.x + px(x1), bounds.origin.y + px(y1)),
                        ),
                        px(2.0),
                        Rgba { a: 0.08, ..box_ink },
                        px(1.0),
                        Rgba { a: 0.6, ..box_ink },
                        gpui::BorderStyle::default(),
                    ));
                });
            }
            if let Some(plus) = marker_plus.filter(|x| (0.0..=width).contains(x)) {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    paint_plus(window, cx, bounds, plus, box_ink);
                });
            }
            let x = timeline.tick_to_x(tick);
            if !(0.0..=width).contains(&x) {
                return;
            }
            let x = bounds.origin.x + px(x.floor());
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                // Its head ends at the lower strip's foot.
                let (_, head) = crate::icons::PLAYHEAD_SIZE;
                let top = bounds.origin.y + theme::RULER_HEIGHT - px(head);
                widgets::paint_playhead(
                    window,
                    cx,
                    x,
                    top,
                    bounds.size.height - (top - bounds.origin.y),
                    color,
                );
            });
        },
    )
}

/// The "×" at the active range's right end in the bar strip: a press there clears it.
fn paint_clear(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    x0: f32,
    x1: f32,
    ink: Rgba,
) {
    if !crate::ruler::on_clear(x1 - 1.0, x0, x1) {
        return;
    }
    let font = window.text_style().font();
    paint_text(
        window,
        cx,
        "×",
        &font,
        crate::theme::FONT_TEXT,
        with_alpha(ink, 0.75),
        point(
            bounds.origin.x + px(x1 - crate::ruler::CLEAR_WIDTH / 2.0),
            bounds.origin.y + px(crate::ruler::MARKER_LANE + 1.0),
        ),
        Align::Center,
    );
}

/// The "+" in the markers' lane where a click would add a marker.
fn paint_plus(window: &mut Window, cx: &mut App, bounds: Bounds<Pixels>, x: f32, ink: Rgba) {
    let font = window.text_style().font();
    paint_text(
        window,
        cx,
        "+",
        &font,
        crate::theme::FONT_TEXT,
        ink,
        point(bounds.origin.x + px(x), bounds.origin.y - px(1.0)),
        Align::Center,
    );
}

/// Half the width, in pixels, of the zone around a selection edge that grabs it.
const EDGE_GRAB: f32 = 5.0;

/// A time range. The active one: a band in the bar strip, a light tint over the lanes and a
/// 1 px outline in `accent` around them; a loop adds its brace in the lower strip. A loop
/// the keys have left (a track or clip was selected since) shows by its brace alone.
#[allow(clippy::too_many_arguments)]
fn paint_range(
    window: &mut Window,
    (bounds, top): (Bounds<Pixels>, f32),
    x0: f32,
    x1: f32,
    color: Rgba,
    accent: Rgba,
    active: bool,
    looping: bool,
) {
    let alpha = |a: f32| Rgba { a, ..color };
    let left = bounds.origin.x + px(x0);
    let width = px(x1 - x0);
    let lanes_top = bounds.origin.y + px(top);
    let lanes_height = (bounds.size.height - px(top)).max(px(0.0));
    if looping {
        let brace_top =
            bounds.origin.y + px(crate::ruler::MARKER_LANE + crate::ruler::BAR_STRIP + 2.0);
        window.paint_quad(fill(
            Bounds::new(point(left, brace_top), size(width, px(3.0))),
            Rgba { a: 0.9, ..accent },
        ));
        for x in [left, left + width - px(2.0)] {
            window.paint_quad(fill(
                Bounds::new(point(x, brace_top), size(px(2.0), px(6.0))),
                Rgba { a: 0.9, ..accent },
            ));
        }
    }
    if !active {
        return;
    }
    window.paint_quad(fill(
        Bounds::new(
            point(left, bounds.origin.y + px(crate::ruler::MARKER_LANE)),
            size(width, px(crate::ruler::BAR_STRIP)),
        ),
        alpha(0.35),
    ));
    window.paint_quad(fill(
        Bounds::new(point(left, lanes_top), size(width, lanes_height)),
        alpha(0.14),
    ));
    // The outline: both sides, and the lanes' top and bottom.
    window.paint_quad(quad(
        Bounds::new(point(left, lanes_top), size(width, lanes_height)),
        px(0.0),
        gpui::transparent_black(),
        px(1.0),
        accent,
        gpui::BorderStyle::default(),
    ));
}

impl Workspace {
    /// The tick under a timeline x, snapped to the visible grid unless `free` (Alt).
    pub(crate) fn tick_at(&self, x: f32, free: bool) -> f64 {
        let tick = self.timeline.x_to_tick(x).max(0.0);
        // Alt inverts snapping: free when snap is on, snapped when it is off.
        if free == self.snap {
            return tick;
        }
        crate::grid::snap_to_lines(
            tick,
            self.arrangement_grid,
            &self.timeline,
            self.transport.map(),
            12.0,
        )
    }

    pub(crate) fn on_timeline_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let delta = event.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let on_ruler = event.position.y - bounds.origin.y < px(self.lanes_top());
        if event.modifiers.control || on_ruler {
            // Scroll over the ruler, or Ctrl+Scroll anywhere: zoom in time at the pointer.
            self.auto_fit = false;
            let anchor = f32::from(event.position.x - bounds.origin.x);
            self.timeline
                .zoom_at((dy * 0.01).exp(), anchor, TICKS_PER_QUARTER);
        } else if event.modifiers.shift {
            // Shift+Scroll: time. Mice send vertical wheel deltas, so both axes count.
            self.auto_fit = false;
            self.timeline.scroll_by(-(dx + dy));
            self.follow_paused = true;
        } else {
            // Scroll: tracks, as in Ableton and FL; a horizontal swipe still moves in time.
            if dx != 0.0 {
                self.auto_fit = false;
                self.timeline.scroll_by(-dx);
                self.follow_paused = true;
            }
            self.scroll_tracks(-dy);
        }
        cx.notify();
    }

    /// Scrolling over the track headers moves the tracks, whatever the modifiers.
    pub(crate) fn on_track_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height());
        if event.modifiers.shift {
            // Shift+scroll over the names moves the selected tracks: a row per wheel notch,
            // a row per track height on a touchpad. (Shift turns the wheel sideways on some
            // systems, so both directions count.)
            let (dy, step) = match event.delta {
                // A notch can come as several lines (Wayland sends 3): one row each.
                gpui::ScrollDelta::Lines(lines) => {
                    let lines = lines.y + lines.x;
                    self.track_move_scroll = 0.0;
                    if lines != 0.0 {
                        self.move_selected_tracks(lines > 0.0, cx);
                    }
                    return;
                }
                gpui::ScrollDelta::Pixels(_) => (
                    f32::from(delta.y) + f32::from(delta.x),
                    f32::from(theme::TRACK_ROW_HEIGHT),
                ),
            };
            self.track_move_scroll += dy;
            while self.track_move_scroll.abs() >= step {
                let up = self.track_move_scroll > 0.0;
                self.track_move_scroll -= step.copysign(self.track_move_scroll);
                self.move_selected_tracks(up, cx);
            }
            return;
        }
        self.track_move_scroll = 0.0;
        self.scroll_tracks(-f32::from(delta.y));
        cx.notify();
    }

    /// Height of the lane area: the timeline below the ruler.
    fn lanes_height(&self) -> f32 {
        self.timeline_bounds.0.get().map_or(0.0, |bounds| {
            f32::from(bounds.size.height) - self.lanes_top()
        })
    }

    /// Scrolls the track lanes, keeping the last track at the bottom at most.
    pub(crate) fn scroll_tracks(&mut self, by: f32) {
        self.track_scroll = (self.track_scroll + by).clamp(0.0, self.rows().max_scroll());
    }

    /// Where the arrangement's rows are.
    pub(crate) fn rows(&self) -> Rows {
        let tracks = arrange::first_return(&self.project.tracks);
        let rooms = crate::rows::rooms(
            &self.project.tracks,
            &self.folded_takes,
            &self.folded_groups,
            &self.automation.open,
            self.automation.master,
        );
        let mut rows = Rows::new(rooms, tracks);
        rows.scroll = self.track_scroll;
        rows.height = self.lanes_height();
        rows.top = self.lanes_top();
        rows
    }

    /// Where the arrangement's lanes begin under its top: the ruler, and the tempo lane when
    /// it is shown.
    pub(crate) fn lanes_top(&self) -> f32 {
        f32::from(theme::RULER_HEIGHT)
            + if self.tempo_lane {
                crate::tempo_lane::HEIGHT
            } else {
                0.0
            }
    }

    /// Scrolls so that a track's row is fully visible.
    pub(crate) fn reveal_track(&mut self, index: usize) {
        self.track_scroll = self.rows().scroll_to(index);
    }

    /// Right-click on a clip: select it (keeping a selection it is part of) and open its
    /// menu.
    pub(crate) fn on_timeline_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let y = event.position.y - bounds.origin.y;
        if y < px(self.lanes_top()) {
            let menu = self.ruler_menu(x, f32::from(y));
            self.open_menu_at(menu, event.position, window, cx);
            return;
        }
        let Some(lane) = self.lane_under(event.position.y) else {
            return;
        };
        if self.project.tracks[lane].frozen.is_some() {
            self.select_track(lane, cx);
            self.open_menu_at(MenuKind::Track(lane), event.position, window, cx);
            return;
        }
        let tick = self.timeline.x_to_tick(x).max(0.0) as u64;
        let on_lane = self.on_lane(lane, event.position.y);
        // On a crossfade: its curve.
        let timing = justice_core::Timing::of(&self.project);
        if !on_lane
            && let Some(id) = self
                .project
                .tracks
                .get(lane)
                .and_then(|track| crate::crossfades::span_at(track, x, &self.timeline, &timing))
        {
            self.open_menu_at(
                crate::menu::MenuKind::Crossfade(id),
                event.position,
                window,
                cx,
            );
            return;
        }
        let Some(clip) =
            justice_core::arrange::clip_at(&self.project.tracks, lane, tick).filter(|_| !on_lane)
        else {
            // Beside the clips, or on an automation lane: the track's menu, as on its header.
            if let Some(id) = self.project.tracks.get(lane).map(|track| track.id) {
                if !self.also_selected.contains(&id) {
                    self.select_track(lane, cx);
                }
                self.open_menu_at(
                    crate::menu::MenuKind::Track(lane),
                    event.position,
                    window,
                    cx,
                );
            }
            return;
        };
        let id = clip.id();
        if !self.clips.selection.contains(&id) {
            self.clips.selection = Arc::new(std::collections::BTreeSet::from([id]));
        }
        self.clips.focused = true;
        self.clips.menu_take = self
            .take_under(
                lane,
                x,
                f32::from(event.position.y - bounds.origin.y) - self.lanes_top(),
            )
            .map(|(_, take)| take);
        self.clips.menu_tick = self.snap_tick(self.timeline.x_to_tick(x).max(0.0), false) as u64;
        self.select_track(lane, cx);
        self.open_menu_at(crate::menu::MenuKind::Clip(id), event.position, window, cx);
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
        let free = event.modifiers.alt;
        // The ruler's three strips (`crate::ruler`).
        if y < theme::RULER_HEIGHT && self.press_ruler(x, f32::from(y), event.click_count, free, cx)
        {
            return;
        }
        let lanes_top = self.lanes_top();
        // The tempo lane, between the ruler and the tracks.
        if y >= theme::RULER_HEIGHT && f32::from(y) < lanes_top {
            let in_lane = f32::from(y - theme::RULER_HEIGHT);
            self.press_tempo_lane(x, in_lane, event.click_count, free, cx);
            return;
        }
        let y_in_lanes = f32::from(y) - lanes_top;
        let lane = (y_in_lanes >= 0.0)
            .then(|| self.rows().at(y_in_lanes))
            .flatten();
        self.automation.touched = None;
        // The master's lane, after the last track.
        if self.automation.master
            && lane == Some(self.project.tracks.len())
            && self.press_automation(
                self.project.tracks.len(),
                x,
                event.position.y,
                event.click_count,
                free,
                event.modifiers.shift,
                cx,
            )
        {
            cx.notify();
            return;
        }
        let lane = lane.filter(|lane| *lane < self.project.tracks.len());

        // An automation lane: the pointer edits it, whatever the tool.
        if let Some(lane) = lane
            && self.press_automation(
                lane,
                x,
                event.position.y,
                event.click_count,
                free,
                event.modifiers.shift,
                cx,
            )
        {
            self.select_track(lane, cx);
            cx.notify();
            return;
        }

        // A frozen track's clips are under its recording: a press picks the track, and a
        // double-click says how to get at them.
        if let Some(index) = lane
            && let Some(track) = self.project.tracks.get(index)
            && track.frozen.is_some()
        {
            let name = track.name.clone();
            self.clips.selection = Arc::default();
            self.select_track(index, cx);
            if event.click_count >= 2 {
                self.say_frozen(&name, cx);
            }
            return;
        }

        // The slice and mute tools act on the lanes.
        if let Some(lane) = lane
            && self.press_with_tool(lane, x, free, cx)
        {
            self.select_track(lane, cx);
            cx.notify();
            return;
        }
        if event.click_count == 1
            && let Some(anchor) = self.selection_edge_at(x)
        {
            // An edge of the selection: drag it, the other edge stays.
            self.drag = Some(Drag::Select {
                anchor,
                lane: None,
                clip: None,
                moved: true,
                resizing: true,
            });
            cx.notify();
            return;
        }

        if event.click_count >= 2 {
            // Double-click and drag: select a time range, which Ctrl+L loops. Without a drag,
            // a double-click opens the clip under the pointer in its editor (the piano roll,
            // the sequencer or the audio clip editor), or else the track's devices.
            let raw = self.timeline.x_to_tick(x).max(0.0) as u64;
            let clip = lane.and_then(|lane| {
                self.project.tracks[lane].clips.iter().find_map(|clip| {
                    (clip.start_tick()..clip.start_tick() + clip.length_ticks())
                        .contains(&raw)
                        .then(|| clip.id())
                })
            });
            self.drag = Some(Drag::Select {
                anchor: self.tick_at(x, free),
                lane,
                clip,
                moved: false,
                resizing: false,
            });
            return;
        }

        // A take's strip: that take plays there.
        if let Some(lane) = lane
            && !event.modifiers.shift
            && self.press_take(lane, x, y_in_lanes, free, cx)
        {
            return;
        }

        // A drag from empty space is a selection box: below the tracks and on audio and
        // return tracks, where nothing can be drawn, and with Shift anywhere, adding to the
        // selection.
        let on_clip = lane.is_some_and(|lane| {
            justice_core::arrange::clip_at(
                &self.project.tracks,
                lane,
                self.timeline.x_to_tick(x).max(0.0) as u64,
            )
            .is_some()
        });
        let shift = event.modifiers.shift;
        let draws = lane.is_some_and(|lane| {
            self.project.tracks[lane].kind == justice_core::TrackKind::Instrument
        });
        if !on_clip && (shift || !draws) && !lane.is_some_and(|lane| self.on_clip_edge(lane, x)) {
            if !shift {
                self.clips.selection = Arc::default();
            }
            let at = (
                self.timeline.x_to_tick(x).max(0.0),
                y_in_lanes + self.track_scroll,
            );
            self.drag = Some(Drag::ClipBox { from: at, to: at });
            self.clips.box_base = Arc::clone(&self.clips.selection);
            if let Some(lane) = lane {
                // Keep the clips: Shift adds to them.
                let clips = Arc::clone(&self.clips.selection);
                self.select_track(lane, cx);
                self.clips.selection = clips;
            }
            cx.notify();
            return;
        }

        if let Some(lane) = lane
            && !self.press_clip(
                lane,
                x,
                y_in_lanes - self.rows().top(lane),
                event.modifiers.shift,
                event.modifiers.control,
                cx,
            )
        {
            // Empty lane: select the track, and clear the clips unless Shift adds to them.
            // Dragging on from here draws a new clip on an instrument track.
            if !event.modifiers.shift {
                self.clips.selection = Arc::default();
                if self.project.tracks[lane].kind == justice_core::TrackKind::Instrument {
                    let tick = self.timeline.x_to_tick(x).max(0.0);
                    // On the grid line before the press, in the bars there.
                    let start = if free {
                        tick
                    } else {
                        crate::grid::floor(
                            tick,
                            self.arrangement_grid,
                            &self.timeline,
                            self.transport.map(),
                            12.0,
                        )
                    };
                    self.drag = Some(Drag::DrawClip {
                        lane,
                        start: start as u64,
                        press_x: x,
                        clip: None,
                    });
                }
            }
            self.select_track(lane, cx);
        }
    }

    /// Whether `x` (timeline pixels) grabs the edge of a clip on `lane`, from outside too.
    fn on_clip_edge(&self, lane: usize, x: f32) -> bool {
        let tracks = &self.project.tracks;
        crate::clips::clip_edge_at(tracks, lane, x, &self.timeline).is_some()
            || crate::clips::clip_start_at(tracks, lane, x, &self.timeline).is_some()
    }

    /// If `x` (timeline pixels) is on an edge of the selection, the opposite edge: the one
    /// that stays while this one is dragged.
    pub(crate) fn selection_edge_at(&self, x: f32) -> Option<f64> {
        // Only while it is what is selected: a range left behind must not catch presses.
        let (start, end) = self.selection.filter(|_| self.range_active)?;
        let near = |tick: f64| (self.timeline.tick_to_x(tick) - x).abs() <= EDGE_GRAB;
        // Both edges in reach (a very short selection): take the nearer one.
        match (near(start), near(end)) {
            (true, true) => {
                let to = |tick: f64| (self.timeline.tick_to_x(tick) - x).abs();
                Some(if to(start) < to(end) { end } else { start })
            }
            (true, false) => Some(end),
            (false, true) => Some(start),
            (false, false) => None,
        }
    }

    /// Drags on the timeline: the time cursor along the ruler, or a selection's free end.
    pub(crate) fn drag_timeline(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let tick = self.tick_at(x, event.modifiers.alt);
        match self.drag {
            Some(Drag::Cursor) if (tick - self.transport.marker_tick).abs() > f64::EPSILON => {
                self.locate(tick, cx);
            }
            Some(Drag::Select {
                anchor,
                lane,
                clip,
                resizing,
                ..
            }) => {
                let moved = (tick - anchor).abs() > f64::EPSILON;
                self.drag = Some(Drag::Select {
                    anchor,
                    lane,
                    clip,
                    moved,
                    resizing,
                });
                self.set_selection(moved.then(|| (anchor.min(tick), anchor.max(tick))));
                if moved && !resizing {
                    // The time is what is selected now, not the clip pressed first.
                    self.clips.selection = Arc::default();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Ends a timeline drag: a double-click that selected nothing opens the clip under it in
    /// the piano roll or creates one on an empty lane, or on the ruler clears the selection.
    pub(crate) fn end_timeline_drag(&mut self, drag: Drag, cx: &mut Context<'_, Self>) {
        if let Drag::Bars { press_x, .. } = drag {
            self.click_bars(press_x, cx);
            return;
        }
        if let Drag::Select {
            lane,
            clip,
            moved: false,
            ..
        } = drag
        {
            match (lane, clip) {
                (Some(lane), Some(clip)) => {
                    let track = self.project.tracks[lane].id;
                    self.select_track(lane, cx);
                    self.open_clip(track, clip, cx);
                }
                (Some(lane), None) => {
                    if let Drag::Select { anchor, .. } = drag {
                        self.create_clip(lane, anchor, cx);
                    }
                }
                (None, _) => self.set_selection(None),
            }
        }
    }
}

/// A view's grid as a header button: a magnet, lit while the pointer snaps, and the grid's
/// step. A click opens the grid menu; while it is open the button is lit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn grid_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: &'static str,
    step: String,
    mode: GridMode,
    snap: bool,
    kind: MenuKind,
    open: bool,
) -> gpui::Stateful<Div> {
    let hover = t.control;
    // A fixed grid reads brighter than the adaptive one; without snapping all of it fades.
    let (magnet, label) = match (snap, mode) {
        (false, _) => (t.text_disabled, t.text_disabled),
        (true, GridMode::Adaptive) => (t.accent, t.text_muted),
        (true, GridMode::Fixed(_)) => (t.accent, t.text),
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(26.0))
        .px(px(7.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        // Beside the tools' control, in its style: the magnet, the step and the menu's arrow.
        .when(open, |button| button.bg(widgets::menu_open(t)))
        .when(!open, |button| {
            button.bg(t.canvas).hover(move |style| style.bg(hover))
        })
        .text_size(crate::theme::FONT_TEXT)
        .text_color(label)
        .child(crate::icons::icon(crate::icons::Icon::Magnet, 16.0, magnet))
        .child(if snap { step } else { tr_format!("{step} · off", step = step) })
        .child(crate::icons::icon(crate::icons::Icon::ChevronDown, 10.0, label))
        .hint(
            tr("Grid and snapping: the step clips and notes move by; Alt while dragging goes off it"),
            None,
        )
        .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
            this.toggle_menu(kind, event, window, cx);
        }))
}

/// Below the last track: a quiet row that adds an instrument track (Ctrl+T), or at its right
/// an audio track.
fn add_track_row(t: &Theme, ws: &WorkspaceHandle) -> gpui::Stateful<Div> {
    div()
        .id("add-track")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(crate::rows::ADD_TRACK))
        .px(px(12.0))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .cursor_pointer()
        .hover(|style| style.bg(t.elevated).text_color(t.text))
        .child(crate::icons::icon(
            crate::icons::Icon::Plus,
            14.0,
            t.text_muted,
        ))
        .child(div().flex_none().child(tr("Add track")))
        // Only in the bar, here and below: a tooltip would lie over the new track's buttons.
        .help(crate::help::with_keys(
            tr("Add an instrument track"),
            crate::palette::Command::AddTrack,
        ))
        .child(
            div()
                .id("add-audio-track")
                // The rest of the row: `line` has no width of its own.
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(3.0))
                .rounded(theme::RADIUS_SMALL)
                .text_size(crate::theme::FONT_TEXT)
                .hover(|style| style.bg(t.control))
                .child(widgets::line(tr("Audio track")))
                .help(crate::help::with_keys(
                    tr("Add an audio track"),
                    crate::palette::Command::AddAudioTrack,
                ))
                .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.add_audio_track(cx);
                    // The new track is under the pointer now, not this button.
                    this.show_help(SharedString::default(), cx);
                })),
        )
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
            this.add_track(cx);
            this.show_help(SharedString::default(), cx);
        }))
        .on_drop(ws.listener(|this, dragged: &Dragged, _, cx| {
            this.drop_on_header(dragged, None, cx);
        }))
        .on_drop(ws.listener(|this, paths: &ExternalPaths, _, cx| {
            this.drop_paths_on_header(paths.paths(), None, cx);
        }))
}

/// Under the returns: the button that adds one.
fn add_return_row(t: &Theme, ws: &WorkspaceHandle) -> gpui::Stateful<Div> {
    div()
        .id("add-return")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(crate::rows::ADD_RETURN))
        .px(px(12.0))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .bg(t.panel)
        .cursor_pointer()
        .hover(|style| style.bg(t.elevated).text_color(t.text))
        .child(crate::icons::icon(
            crate::icons::Icon::Plus,
            12.0,
            t.text_muted,
        ))
        .child(tr("Add return"))
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.add_return_track(cx)))
}

/// Whether a track is out of the mix: muted, itself or with its group, or another track is
/// soloed and neither it nor its group is.
pub(crate) fn silenced(project: &Project, track: &Track) -> bool {
    use justice_core::groups::{groups_of, solo_lets_through};
    track.mute
        || groups_of(project, track).iter().any(|group| group.mute)
        || (project.tracks.iter().any(|other| other.solo) && !solo_lets_through(project, track))
}

/// A track's name, as wide as its text: double-click it (or press F2) to rename the track.
/// The empty room after it is the header's.
fn track_name(
    t: &Theme,
    ws: &WorkspaceHandle,
    index: usize,
    track: &Track,
    dimmed: bool,
) -> AnyElement {
    div()
        .id(("track-name", index))
        .text_size(crate::theme::FONT_TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if dimmed { t.text_muted } else { t.text })
        .relative()
        .min_w(px(0.0))
        .h(px(18.0))
        .overflow_hidden()
        // Unseen: it gives the element the text's width; `line` draws it, shortened if need be.
        .child(
            div()
                .invisible()
                .whitespace_nowrap()
                .pr(px(2.0))
                .child(track.name.clone()),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(widgets::line(track.name.clone())),
        )
        .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() >= 2 {
                cx.stop_propagation();
                this.rename_track(index, cx);
            }
        }))
        .into_any_element()
}

/// Height of the field that renames a track.
pub(crate) const RENAME_HEIGHT: f32 = 20.0;

/// The name being typed while a track is renamed, with a caret. Enter keeps it, Escape
/// gives it up.
pub(crate) fn rename_field(
    t: &Theme,
    typed: &crate::text_input::Typed,
    bounds: &BoundsCell,
    height: f32,
) -> AnyElement {
    let cell = bounds.0.clone();
    let text_size = if height < RENAME_HEIGHT { 10.0 } else { 12.0 };
    div()
        .relative()
        .flex()
        .items_center()
        .h(px(height))
        .mx(px(-4.0))
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.canvas)
        .border_1()
        .border_color(t.accent)
        .text_size(px(text_size))
        .text_color(t.text)
        .whitespace_nowrap()
        .overflow_hidden()
        // A text longer than the field shows the end the caret is at.
        .when(typed.cursor * 2 >= typed.text.len(), |field| {
            field.justify_end()
        })
        .child(div().flex_none().min_w_full().child(widgets::edited_text(
            t,
            typed,
            text_size + 2.0,
        )))
        .child(
            canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .into_any_element()
}

/// What a track plays, for its header: the preset or the instrument.
pub(crate) fn sound_name(
    track: &Track,
    presets: &crate::user_presets::UserPresets,
) -> SharedString {
    use justice_core::Instrument;
    match (track.kind, &track.instrument) {
        (TrackKind::Audio, _) => tr("Audio").into(),
        (TrackKind::Bus, _) => tr("Return").into(),
        (TrackKind::Group, _) => tr("Group").into(),
        (_, Some(Instrument::Subtractive(settings))) => presets
            .name_of(settings)
            .unwrap_or_else(|| tr("Subtractive").into()),
        (_, Some(Instrument::Drums(_))) => tr("Drums").into(),
        (_, Some(Instrument::Sampler(_))) => tr("Sampler").into(),
        (_, Some(Instrument::Piano(_))) => tr("Piano").into(),
        (_, Some(Instrument::Plugin(plugin))) => plugin.name.clone().into(),
        // Short: beside the volume, "No instrument" is cut. The device panel says it whole.
        (_, None) => tr("No sound").into(),
    }
}

/// How far the header of a track inside groups is set in.
fn indent(project: &Project, track: &Track) -> f32 {
    [0.0, 18.0, 28.0, 38.0][justice_core::groups::groups_of(project, track).len().min(3)]
}

/// Under the name, in a song with groups: what a group holds, the group a track is in, or
/// that it plays into the master. None without groups: the sound's name.
fn place_in_groups(project: &Project, track: &Track) -> Option<SharedString> {
    let is_group = |track: &Track| track.kind == TrackKind::Group;
    if track.kind == TrackKind::Bus || !project.tracks.iter().any(|track| is_group(track)) {
        return None;
    }
    let outer = justice_core::groups::group_of(project, track);
    Some(if is_group(track) {
        let count = project
            .tracks
            .iter()
            .filter(|inner| inner.output == Some(track.id))
            .count();
        tr_plural!("{n} track", "{n} tracks", count).into()
    } else if let Some(outer) = outer {
        tr_format!("in {group}", group = outer.name).into()
    } else {
        format!("→ {}", tr("Master")).into()
    })
}

/// The help bar's text over a track's header; a group's tells where it plays.
fn header_help(project: &Project, track: &Track) -> SharedString {
    if track.kind != TrackKind::Group {
        return tr(
            "Track: its name, sound and level [Click] select [Double-click] its devices [Double-click the name] rename [Drag] move [Right-click] more",
        )
        .into();
    }
    let output = justice_core::groups::group_of(project, track)
        .map_or_else(|| tr("Master").to_owned(), |outer| outer.name.clone());
    tr_format!(
        "Group: plays into {output} [Click] select [Double-click] its devices [Double-click the name] rename [Drag] move [Right-click] more",
        output = output
    )
    .into()
}

/// The arrow before a group's name: folds its members away, or shows them.
fn group_fold(
    t: &Theme,
    ws: &WorkspaceHandle,
    track: &Track,
    folded: &crate::take_lanes::FoldedTakes,
) -> Option<AnyElement> {
    if track.kind != TrackKind::Group {
        return None;
    }
    let id = track.id;
    let mark = if folded.contains(&id) {
        crate::icons::Icon::ChevronRight
    } else {
        crate::icons::Icon::ChevronDown
    };
    Some(
        div()
            .id(("group-fold", id.get()))
            .flex()
            .flex_none()
            .items_center()
            .h(px(18.0))
            .cursor_pointer()
            .hint(tr("Show or hide the tracks inside"), None)
            .child(crate::icons::icon(mark, 12.0, t.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let folded = Arc::make_mut(&mut this.folded_groups);
                if !folded.remove(&id) {
                    folded.insert(id);
                }
                this.scroll_tracks(0.0);
                cx.notify();
            }))
            .into_any_element(),
    )
}

/// What a group's members play, in its own lane: their clips as thin bars in their colours,
/// one track under the other, on a band from the first to the last.
#[allow(clippy::too_many_arguments)]
fn paint_group(
    window: &mut Window,
    t: &Theme,
    project: &Project,
    group: &Track,
    timeline: &Timeline,
    origin_x: Pixels,
    top: Pixels,
    width: f32,
) {
    let inner: Vec<&Arc<Track>> = project
        .tracks
        .iter()
        .filter(|track| {
            !track.clips.is_empty() && justice_core::groups::is_inside(project, track, group.id)
        })
        .collect();
    let clips = || inner.iter().flat_map(|track| &track.clips);
    let (Some(start), Some(end)) = (
        clips().map(Clip::start_tick).min(),
        clips().map(Clip::end_tick).max(),
    ) else {
        return;
    };
    let mut bar = |from: u64, to: u64, y: f32, height: f32, color: Rgba, radius: f32| {
        let x0 = (timeline.tick_to_x(from as f64) + 1.0).max(-8.0);
        let x1 = (timeline.tick_to_x(to as f64) - 1.0).min(width + 8.0);
        if x1 > x0 {
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(origin_x + px(x0), top + px(y)),
                        size(px(x1 - x0), px(height)),
                    ),
                    color,
                )
                .corner_radii(px(radius)),
            );
        }
    };
    let quiet = silenced(project, group);
    let band = widgets::mix_over(
        t.panel,
        t.track_color(group),
        if quiet { 0.1 } else { 0.22 },
    );
    let height = f32::from(theme::TRACK_ROW_HEIGHT) - 9.0;
    bar(start, end, 4.0, height, band, 4.0);
    // Past a dozen tracks the bars share their places.
    let places = inner.len().min(12);
    let step = (height - 8.0) / places as f32;
    let thick = (step - 1.0).clamp(2.0, 8.0);
    let first = 4.0 + (height - step.min(thick + 2.0) * places as f32) / 2.0;
    for (at, track) in inner.iter().enumerate() {
        let strength = if quiet || silenced(project, track) {
            0.35
        } else {
            0.85
        };
        let color = widgets::mix_over(band, t.track_color(track), strength);
        let y = first + (at % places) as f32 * step.min(thick + 2.0);
        for clip in &track.clips {
            bar(clip.start_tick(), clip.end_tick(), y, thick, color, 1.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn track_header(
    t: &Theme,
    index: usize,
    track: &Track,
    help: SharedString,
    selected: bool,
    silenced: bool,
    height: f32,
    indent: f32,
    name: AnyElement,
    sound: AnyElement,
    chips: Div,
    controls: Div,
    meter: AnyElement,
) -> gpui::Stateful<Div> {
    let color = t.track_color(track);
    let full = height >= f32::from(theme::TRACK_ROW_HEIGHT);
    let card = selected_header(t, color);
    let muted = if selected {
        t.muted_on(card)
    } else {
        t.text_muted
    };
    div()
        .id(("track-header", index))
        .relative()
        .help(help)
        .flex()
        .flex_none()
        .items_center()
        .h(px(height))
        // The takes' strips stand under the header's own content.
        .pb(px((height - f32::from(theme::TRACK_ROW_HEIGHT)).max(0.0)))
        .gap(px(8.0))
        .pl(px(12.0 + indent))
        .pr(px(4.0))
        .border_b_1()
        .border_color(t.border)
        // No fill at rest: the column behind is the same panel (gpui.md rule 11). Nothing
        // scrolls under a header: the foot stands below the list, and a dragged track is
        // its own ghost.
        // Selected: a rounded, lighter card, faintly of its own colour, clear of the stripe
        // and the row's border.
        .when(selected, |header| {
            header.child(
                div()
                    .absolute()
                    .left(px(6.0 + indent))
                    .right(px(2.0))
                    .top(px(2.0))
                    .bottom(px(3.0))
                    .rounded(theme::RADIUS)
                    .bg(card),
            )
        })
        .when(!selected, |header| {
            header.hover(|style| style.bg(t.elevated))
        })
        .cursor_pointer()
        // The track's colour, a stripe down the whole row.
        .child(
            div()
                .absolute()
                .left(px(indent))
                .top_0()
                .bottom_0()
                .w(px(4.0))
                .bg(if silenced {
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
                // Not heard: muted, or another track is soloed.
                .when(silenced, |column| column.opacity(0.5))
                .child(name)
                // A half-height row has room for the name alone.
                .when(full, |column| {
                    column.gap(px(3.0)).child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(22.0))
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(muted)
                            .child(div().flex().flex_1().min_w(px(0.0)).child(sound)),
                    )
                }),
        )
        // M, S, arm (and the monitor); under them the volume and pan, and the button of the
        // automation lanes at the right, under the arm button.
        .child(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .items_end()
                .gap(px(3.0))
                .child(chips)
                .when(full, |column| column.child(controls)),
        )
        .child(div().flex_none().h_full().py(px(3.0)).child(meter))
}

/// A selected track header: a card lighter than the headers' panel, faintly of the track's
/// colour.
pub(crate) fn selected_header(t: &Theme, color: Rgba) -> Rgba {
    widgets::mix_over(t.elevated, color, 0.10)
}

fn paint_timeline(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let t = &scene.theme;
    let origin = bounds.origin;
    let width = f32::from(bounds.size.width);
    let height = bounds.size.height;
    // Where the lanes begin: under the ruler, and under the tempo lane when it is shown.
    let ruler = px(scene.rows.top);
    let row = theme::TRACK_ROW_HEIGHT;
    let timeline = scene.timeline;
    let (first_tick, last_tick) = timeline.visible_range(width);
    let ui_font = window.text_style().font();
    let mono = Font {
        family: theme::mono_font(),
        ..ui_font.clone()
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_quad(fill(bounds, t.panel));

        // Only the rows on screen are painted: lanes, then their clips. The foot (the returns
        // and the master's lane) stays in view, and the tracks stop above it.
        let rows = scene.rows.clone().in_lanes(bounds);
        let visible = rows.visible_tracks(rows.tracks_view());
        let lane_top = |index: usize| origin.y + ruler + px(rows.top(index));
        let tracks_area = Bounds::new(
            point(origin.x, origin.y + ruler),
            size(bounds.size.width, px(rows.tracks_view())),
        );

        // Lanes.
        let paint_lane = |index: usize, window: &mut Window| {
            let (top, row) = (lane_top(index), px(rows.row_height(index)));
            let lane = Bounds::new(point(origin.x, top), size(bounds.size.width, row));
            let shade = if scene.selected == Some(index) {
                widgets::mix_over(t.panel, t.accent, 0.07)
            } else if index % 2 == 1 {
                widgets::mix_over(t.panel, t.text, 0.015)
            } else {
                t.panel
            };
            // The lanes' ground is already this colour: painting it again costs a full lane of
            // fill rate on every frame (docs/gpui.md rule 6).
            if shade != t.panel {
                window.paint_quad(fill(lane, shade));
            }
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x, top + row - px(1.0)),
                    size(bounds.size.width, px(1.0)),
                ),
                t.border,
            ));
        };
        window.with_content_mask(
            Some(ContentMask {
                bounds: tracks_area,
            }),
            |window| {
                for index in visible.clone() {
                    if !rows.room(index).is_hidden() {
                        paint_lane(index, window);
                    }
                }
            },
        );
        for index in rows.foot() {
            paint_lane(index, window);
        }
        // The foot's top edge.
        window.paint_quad(fill(
            Bounds::new(
                point(origin.x, origin.y + ruler + px(rows.foot_top() - 1.0)),
                size(bounds.size.width, px(1.0)),
            ),
            t.border,
        ));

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

        // Grid, over the tracks only (none under the last): every other 4-bar phrase
        // lightly shaded, then bar lines clear, beats faint, and the grid step and a finer
        // layer only where they are not crowded (`grid::calm`; snapping still uses them).
        let grid_height = if rows.tracks == 0 {
            px(0.0)
        } else {
            let last = rows.tracks - 1;
            px((rows.top(last) + rows.row_height(last))
                .min(rows.tracks_view())
                .max(0.0))
        };
        for (from, to) in crate::grid::shaded_phrases(&scene.map, (first_tick, last_tick)) {
            let (x0, x1) = (
                timeline.tick_to_x(from as f64).max(0.0),
                timeline.tick_to_x(to as f64).min(width),
            );
            if x1 > x0 {
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin.x + px(x0), origin.y + ruler),
                        size(px(x1 - x0), grid_height),
                    ),
                    phrase_shade(t),
                ));
            }
        }
        let marks = crate::grid::calm(
            crate::grid::marks(
                scene.grid,
                &timeline,
                &scene.map,
                12.0,
                (first_tick, last_tick),
            ),
            &timeline,
        );
        for (tick, mark) in marks {
            let x = timeline.tick_to_x(tick as f64);
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + px(x.floor()), origin.y + ruler),
                    size(px(1.0), grid_height),
                ),
                grid_color(t, mark),
            ));
        }

        // Clips. The song's time: where audio clips are in their files, and how long fades are.
        let timing = justice_core::Timing::of(&scene.project);
        let map = scene.project.tempo_map();
        window.with_content_mask(
            Some(ContentMask {
                bounds: tracks_area,
            }),
            |window| {
                for (track, index) in scene.project.tracks[visible.clone()]
                    .iter()
                    .zip(visible.clone())
                {
                    if rows.room(index).is_hidden() {
                        continue;
                    }
                    let top = lane_top(index);
                    if track.kind == TrackKind::Group {
                        paint_group(
                            window,
                            t,
                            &scene.project,
                            track,
                            &timeline,
                            origin.x,
                            top,
                            width,
                        );
                        continue;
                    }
                    if let Some(frozen) = &track.frozen {
                        let mut clip = frozen.clip.clone();
                        clip.name.clone_from(&track.name);
                        let x1 = timeline.tick_to_x(clip.length_ticks as f64);
                        let bounds = Bounds::from_corners(
                            point(origin.x + px(timeline.tick_to_x(0.0) + 1.0), top + px(4.0)),
                            point(origin.x + px(x1 - 1.0), top + row - px(5.0)),
                        );
                        if x1 > 0.0 {
                            paint_clip(
                                window,
                                cx,
                                t,
                                &ui_font,
                                &Clip::Audio(clip),
                                track,
                                bounds,
                                false,
                                &scene.waveforms,
                                &timing,
                            );
                        }
                        continue;
                    }
                    let has_strips = rows.room(index).takes > 0.0;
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
                            track,
                            Bounds::from_corners(
                                point(origin.x + px(x0 + 1.0), top + px(4.0)),
                                point(origin.x + px(x1 - 1.0), top + row - px(5.0)),
                            ),
                            scene.selected_clips.contains(&clip.id()),
                            &scene.waveforms,
                            &timing,
                        );
                        if let Clip::Audio(audio) = clip {
                            paint_fades(window, t, audio, track, &timeline, origin.x, top, &map);
                        }
                        // After the last clip: the crossfades over them.
                        if std::ptr::eq(clip, track.clips.last().unwrap_or(clip)) {
                            crate::crossfades::paint(
                                window,
                                t,
                                track,
                                &timeline,
                                origin.x,
                                top,
                                &timing,
                                &scene.waveforms,
                            );
                        }
                        if let Clip::Audio(audio) = clip
                            && has_strips
                        {
                            crate::take_lanes::paint(
                                window,
                                cx,
                                t,
                                &ui_font,
                                audio,
                                track,
                                (origin.x + px(x0 + 1.0), origin.x + px(x1 - 1.0)),
                                top + row,
                                &scene.waveforms,
                                &audio.clip_time(&timing),
                                origin.x,
                                scene.take_pick.as_ref(),
                            );
                        }
                    }
                }
            },
        );

        // Automation: the lanes open under the tracks, then those at the foot.
        let lanes_of = |rows_shown: Range<usize>| -> Vec<crate::automation::LaneAt> {
            let mut shown = Vec::new();
            for row in rows_shown {
                let Some(track) = scene.project.tracks.get(row) else {
                    shown.extend(scene.master_lane.map(|param| crate::automation::LaneAt {
                        row,
                        place: 0,
                        param,
                        top: lane_top(row),
                        height: rows.row_height(row),
                    }));
                    continue;
                };
                if rows.room(row).lanes == 0 {
                    continue;
                }
                let open = scene.lanes.get(&track.id).map_or(&[][..], Vec::as_slice);
                for (place, param) in open.iter().enumerate() {
                    shown.push(crate::automation::LaneAt {
                        row,
                        place,
                        param: *param,
                        top: origin.y + ruler + px(rows.lane_top(row, place)),
                        height: crate::rows::LANE,
                    });
                }
            }
            shown
        };
        let under_tracks = lanes_of(visible.clone());
        let at_foot = lanes_of(rows.foot());
        let mut paint = |lanes: &[crate::automation::LaneAt], window: &mut Window| {
            crate::automation::paint_lanes(
                t,
                &scene.project,
                lanes,
                scene.touched,
                &timeline,
                origin.x,
                width,
                &scene.lane_pictures,
                window,
                cx,
            );
        };
        window.with_content_mask(
            Some(ContentMask {
                bounds: tracks_area,
            }),
            |window| paint(&under_tracks, window),
        );
        // Too tall to stay in view, the foot scrolls too: its lanes stop at the ruler.
        window.with_content_mask(
            Some(ContentMask {
                bounds: Bounds::new(
                    point(origin.x, origin.y + ruler),
                    size(bounds.size.width, px(rows.height)),
                ),
            }),
            |window| paint(&at_foot, window),
        );
        scene.lane_pictures.sweep(window);

        // Ruler.
        // Three strips: the markers' lane, the bar numbers, and the start marker's strip.
        let ruler_bounds = Bounds::new(origin, size(bounds.size.width, theme::RULER_HEIGHT));
        window.paint_quad(fill(ruler_bounds, t.panel));
        let lower_top = origin.y + px(crate::ruler::MARKER_LANE + crate::ruler::BAR_STRIP);
        window.paint_quad(fill(
            Bounds::new(
                point(origin.x, lower_top),
                size(bounds.size.width, px(crate::ruler::LOWER_STRIP)),
            ),
            widgets::mix_over(t.panel, t.canvas, 0.6),
        ));
        for y in [origin.y + px(crate::ruler::MARKER_LANE), lower_top] {
            window.paint_quad(fill(
                Bounds::new(point(origin.x, y), size(bounds.size.width, px(1.0))),
                with_alpha(t.border, 0.6),
            ));
        }
        window.paint_quad(fill(
            Bounds::new(
                point(origin.x, origin.y + theme::RULER_HEIGHT - px(1.0)),
                size(bounds.size.width, px(1.0)),
            ),
            t.border,
        ));
        let map = &scene.map;
        let first = first_tick.max(0.0) as u64;
        // The shortest bar in view sets how far apart the numbers are.
        let shortest = crate::grid::spans(map, first_tick, last_tick)
            .iter()
            .map(|span| span.bar)
            .min()
            .unwrap_or_else(|| map.bar_length_at(first));
        let label_every = (1..)
            .map(|n: u64| n.next_power_of_two())
            .find(|n| *n as f32 * shortest as f32 * timeline.px_per_tick >= 36.0)
            .unwrap_or(1);
        let mut bar = map.bar_beat(first).bar;
        bar -= bar % label_every;
        // Room for "12.3" (two digits at least, so the numbers shown do not change from
        // bar 9 to bar 10).
        let digits = (map.bar_beat(last_tick.max(0.0) as u64).bar + 1)
            .to_string()
            .len()
            .max(2);
        let room = (digits + 2) as f32 * 6.5 + 4.0 + crate::beat_labels::GAP;
        while map.bar_start(bar) as f64 <= last_tick {
            let start = map.bar_start(bar);
            let mut beats = Vec::new();
            if label_every == 1 {
                let length = map.bar_start(bar + 1) - start;
                beats = crate::step_grid::beat_marks(map, start, length);
                let count = beats.len() as u64;
                let beat_px = length as f32 * timeline.px_per_tick / count.max(1) as f32;
                let numbered = crate::beat_labels::numbered(count, beat_px, room);
                beats.retain(|mark| mark.beat > 1 && numbered.contains(&mark.beat));
            }
            let x = timeline.tick_to_x(start as f64);
            let at = (origin, lower_top, x);
            paint_bar_number(window, cx, t, &mono, at, bar + 1, !beats.is_empty());
            for mark in beats {
                let x = timeline.tick_to_x((start + mark.tick) as f64);
                let name = crate::beat_labels::name(bar + 1, mark.beat);
                paint_beat_number(window, cx, t, &mono, (origin, lower_top, x), &name);
            }
            bar += label_every;
        }
        match &scene.tempo_lane {
            Some(lane) => crate::tempo_lane::paint(
                window,
                cx,
                t,
                &mono,
                lane,
                &timeline,
                Bounds::new(
                    point(origin.x, origin.y + theme::RULER_HEIGHT),
                    size(bounds.size.width, px(crate::tempo_lane::HEIGHT)),
                ),
            ),
            None if !scene.project.tempo_changes.is_empty()
                || !scene.project.signature_changes.is_empty() =>
            {
                crate::tempo_lane::paint_hidden_marks(
                    window,
                    t,
                    &justice_core::SongTime::of(&scene.project),
                    &timeline,
                    (origin, f32::from(theme::RULER_HEIGHT)),
                    width,
                );
            }
            None => {}
        }
    });
}

/// A bar number on the ruler at `x`, with its tick down to the lower strip at `lower_top`.
fn paint_bar_number(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    mono: &Font,
    (origin, lower_top, x): (Point<Pixels>, Pixels, f32),
    number: u64,
    with_beats: bool,
) {
    // Every 4th bar (1, 5, 9…) in the text colour, the others muted; among beat numbers
    // every bar, to stand out from them.
    let ink = if with_beats || (number - 1).is_multiple_of(4) {
        t.text
    } else {
        t.text_muted
    };
    window.paint_quad(fill(
        Bounds::new(
            point(origin.x + px(x.floor()), lower_top - px(6.0)),
            size(px(1.0), px(6.0)),
        ),
        ink,
    ));
    paint_text(
        window,
        cx,
        &format!("{number}"),
        mono,
        crate::theme::FONT_TEXT,
        ink,
        point(
            origin.x + px(x + 4.0),
            origin.y + px(crate::ruler::MARKER_LANE + 1.0),
        ),
        Align::Left,
    );
}

/// A beat's number ("1.3") on the ruler at `x`: smaller and quieter than a bar's, with a
/// shorter tick.
fn paint_beat_number(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    mono: &Font,
    (origin, lower_top, x): (Point<Pixels>, Pixels, f32),
    name: &str,
) {
    window.paint_quad(fill(
        Bounds::new(
            point(origin.x + px(x.floor()), lower_top - px(3.0)),
            size(px(1.0), px(3.0)),
        ),
        t.text_muted,
    ));
    paint_text(
        window,
        cx,
        name,
        mono,
        crate::theme::FONT_SMALL,
        t.text_muted,
        point(
            origin.x + px(x + 4.0),
            origin.y + px(crate::ruler::MARKER_LANE + 2.5),
        ),
        Align::Left,
    );
}

/// The light shade over every other 4-bar phrase.
fn phrase_shade(t: &Theme) -> Rgba {
    with_alpha(
        t.text,
        if t.mode == theme::Mode::Light {
            0.035
        } else {
            0.025
        },
    )
}

/// The colour of a grid line: bars strongest, beats, the grid step, then the finer layer.
fn grid_color(t: &Theme, mark: crate::grid::Mark) -> Rgba {
    match mark {
        crate::grid::Mark::Bar => widgets::mix_over(t.border, t.text, 0.22),
        crate::grid::Mark::Beat => with_alpha(t.border, 0.45),
        crate::grid::Mark::Step => with_alpha(t.border, 0.3),
        crate::grid::Mark::Fine => with_alpha(t.border, 0.13),
    }
}

/// The colour of what is frozen: the theme's text, turned to ice.
fn ice(t: &Theme) -> Rgba {
    widgets::mix_over(t.text, gpui::rgb(0x4f_9f_bf), 0.7)
}

#[allow(clippy::too_many_arguments)]
fn paint_clip(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    clip: &Clip,
    track: &Track,
    bounds: Bounds<Pixels>,
    selected: bool,
    waveforms: &crate::waveform::Waveforms,
    timing: &justice_core::Timing,
) {
    if bounds.size.width <= px(1.0) {
        return;
    }
    // A muted clip is grey: hatched, a dashed outline, its name with "· muted".
    let muted = clip.muted();
    let frozen = track.frozen.is_some();
    let color = if muted {
        t.text_muted
    } else if frozen {
        ice(t)
    } else {
        t.track_color(track)
    };
    // A solid title strip in the track colour, its name in the ink that reads there; the
    // content (notes, waveform) under it in the full colour, on a body of the colour faint
    // over the lane. Hit-testing (the fade handles) measures from the same strip.
    let title_height = px(crate::clips::CLIP_TITLE);
    let radius = theme::RADIUS;

    // Selected: a 2 px ring just outside the clip, in the text colour, and a stronger body.
    if selected {
        window.paint_quad(quad(
            bounds.dilate(px(2.0)),
            radius + px(2.0),
            gpui::transparent_black(),
            px(2.0),
            t.text,
            gpui::BorderStyle::default(),
        ));
    }
    let body_color = if muted {
        t.panel
    } else {
        t.clip_body(color, selected)
    };
    window.paint_quad(quad(
        bounds,
        radius,
        body_color,
        px(1.0),
        color,
        if muted {
            gpui::BorderStyle::Dashed
        } else {
            gpui::BorderStyle::Solid
        },
    ));
    let title = Bounds::new(
        bounds.origin,
        size(bounds.size.width, title_height.min(bounds.size.height)),
    );
    // A muted clip keeps no strip: grey and hatched, the quietest thing in the lanes.
    if !muted {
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
    }
    if muted {
        paint_hatch(
            window,
            cx,
            bounds.dilate(px(-1.0)),
            with_alpha(t.text_muted, 0.35),
        );
    }
    let ink = if muted { t.text_muted } else { t.ink_on(color) };
    window.with_content_mask(Some(ContentMask { bounds: title }), |window| {
        // Reversed: it says so before its name.
        let shown = if matches!(clip, Clip::Audio(audio) if audio.reversed) {
            format!("\u{25c2} {}", clip.name())
        } else {
            clip.name().to_owned()
        };
        let name = if muted {
            tr_format!("{name} · muted", name = shown)
        } else {
            shown
        };
        paint_text(
            window,
            cx,
            &name,
            font,
            crate::theme::FONT_TEXT,
            ink,
            point(
                bounds.origin.x + px(if frozen { 21.0 } else { 6.0 }),
                bounds.origin.y + px(1.0),
            ),
            Align::Left,
        );
        if frozen {
            let flake = Bounds::new(
                point(bounds.origin.x + px(6.0), bounds.origin.y + px(2.0)),
                size(px(12.0), px(12.0)),
            );
            window
                .paint_svg(
                    flake,
                    crate::icons::Icon::Snowflake.path().into(),
                    gpui::TransformationMatrix::unit(),
                    ink.into(),
                    cx,
                )
                .ok();
        }
    });
    // Audio: the file's waveform, at the clip's zoom.
    if let Clip::Audio(audio) = clip {
        let body = Bounds::from_corners(
            point(bounds.origin.x, bounds.origin.y + title_height + px(2.0)),
            point(bounds.right(), bounds.bottom() - px(2.0)),
        );
        let ticks_per_px = audio.length_ticks as f64 / f64::from(bounds.size.width).max(1.0);
        let time = audio.clip_time(timing);
        let content = if muted {
            color
        } else {
            t.clip_content(color, selected)
        };
        let wave = crate::waveform::WaveColors::on_clip(t, content, muted);
        if !audio.takes.is_empty() {
            crate::audio_editor::paint_comp(window, body, audio, waveforms, &time, wave);
            return;
        }
        let Some(peaks) = waveforms.get(&audio.source) else {
            return;
        };
        window.with_content_mask(Some(ContentMask { bounds: body }), |window| {
            // The waveform shrinks and grows with the clip's gain and volume line (both set
            // in the audio clip editor).
            crate::waveform::paint_played(
                window,
                body,
                peaks,
                audio.offset_frames as f64,
                (ticks_per_px, audio.stretch),
                &time,
                (wave, audio.reversed),
                &|x| audio.level_at(f64::from(x) * ticks_per_px),
            );
        });
        return;
    }

    // Note preview, scaled to the clip's own pitch range.
    let Some(notes) = clip.notes() else { return };
    // Only what the clip plays: notes past its end are the piano roll's business.
    let played = || {
        notes
            .iter()
            .filter(|note| !note.muted && note.start_tick < clip.length_ticks())
    };
    if played().next().is_none() {
        return;
    }
    let (low, high) = played().fold((u8::MAX, u8::MIN), |(lo, hi), note| {
        (lo.min(note.pitch), hi.max(note.pitch))
    });
    // Short bars placed by pitch over the body's height, the highest at its top and the
    // lowest at its foot, so a melody reads as one; a single pitch sits in the middle.
    let body_top = bounds.origin.y + title_height + px(2.0);
    let body_height = f32::from(bounds.size.height - title_height) - 5.0;
    let note_height = NOTE_BAR;
    let x_scale = f32::from(bounds.size.width) / clip.length_ticks() as f32;
    let note_color = if muted {
        with_alpha(color, 0.5)
    } else {
        t.clip_content(color, selected)
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_layer(bounds, |window| {
            let visible = window.content_mask().bounds;
            for note in played() {
                let y = preview_y(note.pitch, (low, high), body_height - note_height);
                let x = note.start_tick as f32 * x_scale;
                let w = (note.duration_ticks as f32 * x_scale - 1.0).max(1.0);
                // Notes outside the visible part of a long clip cost a primitive each otherwise.
                let left = bounds.origin.x + px(x);
                if left > visible.right() || left + px(w) < visible.left() {
                    continue;
                }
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
    });
}

/// Diagonal hatching over `bounds`, in tiles of the hatch picture as tall as the bounds.
fn paint_hatch(window: &mut Window, cx: &mut App, bounds: Bounds<Pixels>, color: Rgba) {
    let height = f32::from(bounds.size.height);
    if height <= 0.0 {
        return;
    }
    let tile = height * crate::icons::HATCH_ASPECT;
    let unit = gpui::TransformationMatrix::unit();
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let visible = window.content_mask().bounds;
        // From the first tile that touches the visible part: a long clip zoomed in has
        // thousands outside it.
        let left = f32::from(bounds.left());
        let skipped = ((f32::from(visible.left()) - left) / tile).floor().max(0.0);
        let mut x = left + skipped * tile;
        let end = f32::from(bounds.right()).min(f32::from(visible.right()));
        while x < end {
            let piece = Bounds::new(
                point(px(x), bounds.top()),
                size(px(tile), bounds.size.height),
            );
            if piece.right() >= visible.left() && piece.left() <= visible.right() {
                window
                    .paint_svg(piece, crate::icons::HATCH.into(), unit, color.into(), cx)
                    .ok();
            }
            x += tile;
        }
    });
}

/// How tall a note's bar is in a clip's preview.
const NOTE_BAR: f32 = 2.0;

/// Where a note's bar sits in a preview `room` pixels tall: by its pitch between the
/// clip's lowest and highest, the highest at the top; the middle when all share one pitch.
fn preview_y(pitch: u8, (low, high): (u8, u8), room: f32) -> f32 {
    let room = room.max(0.0);
    if high == low {
        return room / 2.0;
    }
    f32::from(high - pitch) / f32::from(high - low) * room
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: color.a * alpha,
        ..color
    }
}

/// The automation button in the arrangement's tools, lit while any lane shows.
pub(crate) fn automation_button(t: &Theme, ws: &WorkspaceHandle, on: bool) -> impl IntoElement {
    let hover = t.control;
    div()
        .id("automation-view")
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .when(on, |button| button.bg(widgets::menu_open(t)))
        .when(!on, |button| button.hover(move |style| style.bg(hover)))
        .child(crate::icons::icon(
            crate::icons::Icon::AutomationCurve,
            16.0,
            if on { t.accent } else { t.text_muted },
        ))
        .hint(
            if on {
                tr("Automation: lanes are open [Click] close them all [Right-click] whether it follows clips")
            } else {
                tr("Automation: how controls move over time [Click] open the lanes of every track that has some [Right-click] whether it follows clips")
            },
            Some(crate::palette::Command::ToggleAutomation),
        )
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.toggle_automation_view(cx)))
        .on_mouse_down(
            MouseButton::Right,
            ws.listener(|this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_menu_at(MenuKind::AutomationTool, event.position, window, cx);
            }),
        )
}

/// The square that a fade is dragged by, centred on `x`, `y`.
pub(crate) fn paint_fade_handle(window: &mut Window, t: &Theme, x: Pixels, y: Pixels, color: Rgba) {
    window.paint_quad(quad(
        Bounds::new(point(x - px(3.5), y - px(3.5)), size(px(7.0), px(7.0))),
        px(1.5),
        color,
        px(1.0),
        Rgba { a: 0.6, ..t.panel },
        gpui::BorderStyle::default(),
    ));
}

/// Shades a clip from `x0` to `x1` where it fades: down to where the level is at that
/// moment. The fade-in ends at `in_end`, the fade-out starts at `out_start`, all in pixels
/// from `origin_x`; the body is `body_height` tall from `body_top`.
pub(crate) fn shade_fades(
    window: &mut Window,
    shade: Rgba,
    origin_x: Pixels,
    (x0, x1): (f32, f32),
    (in_end, out_start): (f32, f32),
    (body_top, body_height): (f32, f32),
) {
    let column = |window: &mut Window, x: f32, quiet: f32| {
        if quiet > 0.0 {
            window.paint_quad(fill(
                Bounds::new(
                    point(origin_x + px(x), px(body_top)),
                    size(px(1.0), px(body_height * quiet.min(1.0))),
                ),
                shade,
            ));
        }
    };
    if in_end > x0 + 0.5 {
        let mut x = x0.max(-1.0).floor();
        while x < in_end.min(x1) {
            column(window, x, 1.0 - (x + 0.5 - x0) / (in_end - x0));
            x += 1.0;
        }
    }
    if out_start < x1 - 0.5 {
        let mut x = out_start.max(x0).floor();
        while x < x1 {
            column(window, x, 1.0 - (x1 - x - 0.5) / (x1 - out_start));
            x += 1.0;
        }
    }
}

/// An audio clip's fades, shaded over its body (darker where quieter), and their handles
/// under its title bar. `top` is its lane's top.
#[allow(clippy::too_many_arguments)]
fn paint_fades(
    window: &mut Window,
    t: &Theme,
    audio: &justice_core::AudioClip,
    _track: &Track,
    timeline: &Timeline,
    origin_x: Pixels,
    top: Pixels,
    map: &justice_core::TempoMap,
) {
    let x0 = timeline.tick_to_x(audio.start_tick as f64);
    let x1 = timeline.tick_to_x((audio.start_tick + audio.length_ticks) as f64);
    if x1 - x0 < 12.0 {
        return;
    }
    let body_top = f32::from(top) + 4.0 + crate::clips::CLIP_TITLE;
    let body_height = f32::from(theme::TRACK_ROW_HEIGHT) - 9.0 - crate::clips::CLIP_TITLE;
    let shade = Rgba { a: 0.55, ..t.panel };
    let (in_end, out_start) = crate::clips::fade_ends(audio, map);
    let (in_end, out_start) = (timeline.tick_to_x(in_end), timeline.tick_to_x(out_start));
    shade_fades(
        window,
        shade,
        origin_x,
        (x0, x1),
        (in_end, out_start),
        (body_top, body_height),
    );
    // The handles themselves show only under the pointer: the overlay draws them.
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_help_bar_tells_where_a_group_plays() {
        use super::*;
        let mut project = justice_core::demo_project(
            "Groups",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let mut add = |id, name: &str, kind, output| {
            let mut track = Track::new(justice_core::TrackId::new(id), name, kind);
            track.output = output;
            project.tracks.push(Arc::new(track));
        };
        let band = justice_core::TrackId::new(9_001);
        add(9_001, "Band", TrackKind::Group, None);
        add(9_002, "Strings", TrackKind::Group, Some(band));
        add(9_003, "Viola", TrackKind::Audio, Some(band));
        let help = |id| {
            let track = project
                .track(justice_core::TrackId::new(id))
                .expect("there");
            super::header_help(&project, track).to_string()
        };
        assert!(help(9_001).starts_with("Group: plays into Master ["));
        assert!(help(9_002).starts_with("Group: plays into Band ["));
        assert!(help(9_003).starts_with("Track: "));
    }

    #[test]
    fn a_preview_spreads_its_notes_by_pitch_over_its_height() {
        assert_eq!(super::preview_y(72, (60, 72), 30.0), 0.0);
        assert_eq!(super::preview_y(60, (60, 72), 30.0), 30.0);
        assert_eq!(super::preview_y(66, (60, 72), 30.0), 15.0);
        // One pitch: in the middle.
        assert_eq!(super::preview_y(64, (64, 64), 30.0), 15.0);
    }
}
