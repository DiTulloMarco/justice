//! Automation in the arrangement: lanes in rows of their own under a track, opened by the
//! button on its header, each drawing one parameter as a line that the pointer edits. The
//! clips above stay in sight and in use. Alt+A, or the button in the arrangement's tools,
//! opens the lanes of every track that has automation, or closes them all. The master's one
//! lane is a row of its own, the last.
//!
//! - A press on the lane adds a point there (on the grid; Alt for anywhere) and drags it.
//! - A press on a point drags it, between its neighbours; a double-click removes it.
//! - Shift and a drag up or down between two points bends the line between them into a
//!   curve; Shift and a double-click there makes it straight again.
//! - A lane's header picks which parameter it shows, and closes it: what it holds plays on.
//!
//! A knob whose parameter has automation shows the value at the playhead, and turning it
//! writes a point there; during playback a turn writes as the song plays, replacing what was
//! there (touch recording). Right-click a knob for "Show automation" and "Clear automation".

use crate::{
    app::{Drag, Workspace},
    region::ProjectRef,
    theme::{self, Theme},
    timeline::Timeline,
    widgets,
};
use gpui::{
    App, Bounds, Context, MouseMoveEvent, Pixels, Rgba, Window, fill, point, px, quad, size,
};
use justice_core::{AutomationLane, Coalesce, Param, Project, Track, TrackId};
use justice_i18n::{msg, tr};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// How close, in pixels, a press must be to a point to take it.
const POINT_GRAB: f32 = 7.0;
/// The label of an edit that puts a point.
const PUT: &str = msg("Automate");
/// Pixels of drag that bend a segment from straight to its steepest curve.
const BEND_DRAG: f32 = 60.0;
/// The value area's inset from the lane's top and bottom.
const INSET: f32 = 10.0;

/// The automation lanes open under each track, from the top: what each shows. A track with
/// none is not in it.
pub(crate) type OpenLanes = Arc<HashMap<TrackId, Vec<Param>>>;

/// Workspace state for automation.
#[derive(Default)]
pub(crate) struct AutomationState {
    /// The lanes open under the tracks.
    pub open: OpenLanes,
    /// The lanes a track had when its button closed them, to open again.
    closed: HashMap<TrackId, Vec<Param>>,
    /// Parameters whose lanes were asked for by name: a turn while playing starts their
    /// automation. A lane that merely opened does not.
    asked: HashSet<Param>,
    /// The point last pressed or dragged, whose value is written beside it.
    pub touched: Option<(Param, u64)>,
    /// The master's lane is open.
    pub master: bool,
    /// The parameter the master's lane shows, when chosen.
    pub master_shown: Option<Param>,
    /// A knob turned during playback: its parameter and the last tick it wrote.
    pub writing: Option<(Param, u64)>,
    /// The project with automated values at the playhead, for the knobs: the values it was
    /// made for, and a revision counter for its regions.
    controls: Option<(Arc<Project>, Vec<u64>)>,
    controls_revision: u64,
}

/// What a lane's picture was drawn from: while this stays the same, so does the picture.
#[derive(Clone, PartialEq)]
struct Drawn {
    lane: Option<AutomationLane>,
    param: Param,
    /// The parameter's own value, shown while the lane has no points.
    value: f64,
    timeline: Timeline,
    width: f32,
    scale: f32,
    ink: Rgba,
    under: Rgba,
}

/// A lane's picture, and whether the paint going on used it.
struct Kept {
    drawn: Drawn,
    picture: crate::curve::Picture,
    used: bool,
}

/// The pictures of the lanes in view, by row and place in it, kept between frames: a drag draws one lane
/// again, not all. Shared with the arrangement's paint, the same for the workspace's life.
#[derive(Clone, Default)]
pub(crate) struct LanePictures(std::rc::Rc<std::cell::RefCell<HashMap<(usize, usize), Kept>>>);

impl PartialEq for LanePictures {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl LanePictures {
    /// Paints lane `index` into `area`: the picture kept, or one made by `draw`.
    fn paint(
        &self,
        index: (usize, usize),
        drawn: Drawn,
        area: Bounds<Pixels>,
        window: &mut Window,
        draw: impl FnOnce(&Window) -> crate::curve::Picture,
    ) {
        let mut kept = self.0.borrow_mut();
        let same = kept
            .get_mut(&index)
            .filter(|kept| kept.drawn == drawn)
            .map(|kept| kept.used = true)
            .is_some();
        if !same {
            let picture = draw(window);
            let new = Kept {
                drawn,
                picture,
                used: true,
            };
            if let Some(old) = kept.insert(index, new) {
                old.picture.free(window);
            }
        }
        if let Some(kept) = kept.get(&index) {
            kept.picture.paint(window, area);
        }
    }

    /// After every lane in view is painted: frees the pictures of the others.
    pub(crate) fn sweep(&self, window: &mut Window) {
        let mut kept = self.0.borrow_mut();
        let gone: Vec<(usize, usize)> = kept
            .iter_mut()
            .filter_map(|(index, kept)| (!std::mem::take(&mut kept.used)).then_some(*index))
            .collect();
        for index in gone {
            if let Some(old) = kept.remove(&index) {
                old.picture.free(window);
            }
        }
    }
}

/// The value area of a lane whose top is `top` (pixels) and height `row`.
fn value_area(top: f32, row: f32) -> (f32, f32) {
    (top + INSET, (row - 2.0 * INSET).max(1.0))
}

fn value_to_y(param: Param, value: f64, top: f32, row: f32) -> f32 {
    let (area_top, height) = value_area(top, row);
    let normalized = param.spec().to_normalized(value) as f32;
    area_top + (1.0 - normalized.clamp(0.0, 1.0)) * height
}

fn y_to_value(param: Param, y: f32, top: f32, row: f32) -> f64 {
    let (area_top, height) = value_area(top, row);
    let normalized = 1.0 - ((y - area_top) / height).clamp(0.0, 1.0);
    let spec = param.spec();
    spec.quantize(spec.from_normalized(f64::from(normalized)))
}

/// The lane of `track` for `param`, if it has one.
pub(crate) fn lane_of(track: &Track, param: Param) -> Option<&AutomationLane> {
    find_lane(&track.automation, param)
}

fn find_lane(lanes: &[AutomationLane], param: Param) -> Option<&AutomationLane> {
    lanes.iter().find(|lane| lane.param == param)
}

/// The lane for `param` wherever it is: on its track, or the master's.
pub(crate) fn project_lane(project: &Project, param: Param) -> Option<&AutomationLane> {
    match param.track() {
        Some(id) => lane_of(project.track(id)?, param),
        None => find_lane(&project.master_automation, param),
    }
}

/// The lanes of row `row` of the automation view: a track's, or, in the row after the last
/// track, the master's.
pub(crate) fn row_lanes(project: &Project, row: usize) -> Option<&[AutomationLane]> {
    match project.tracks.get(row) {
        Some(track) => Some(&track.automation),
        None if row == project.tracks.len() => Some(&project.master_automation),
        None => None,
    }
}

fn has_points(lanes: &[AutomationLane], param: Param) -> bool {
    find_lane(lanes, param).is_some_and(|lane| !lane.points.is_empty())
}

/// The automated parameters of `track` that a lane can show.
pub(crate) fn automated(track: &Track) -> impl Iterator<Item = Param> {
    track
        .automation
        .iter()
        .filter(|lane| !lane.points.is_empty() && effect_is_there(&track.effects, lane.param))
        .map(|lane| lane.param)
}

/// Whether the track has any automation.
pub(crate) fn has_automation(track: &Track) -> bool {
    automated(track).next().is_some()
}

/// The automated parameters of `track` without a lane among `open`.
pub(crate) fn unopened(track: &Track, open: &[Param]) -> Vec<Param> {
    automated(track)
        .filter(|param| !open.contains(param))
        .collect()
}

/// Whether the effect `param` belongs to is among `effects`; true for what is no effect's.
/// A deleted effect's points stay in the song, out of sight.
fn effect_is_there(effects: &[justice_core::Effect], param: Param) -> bool {
    match param {
        Param::Effect(_, id, _) | Param::Plugin(_, Some(id), _) => {
            effects.iter().any(|effect| effect.id == id)
        }
        _ => true,
    }
}

/// Whether `track` has `param` to show in a lane: one of its controls, or automation that
/// outlives its instrument. Not that of an effect since deleted.
fn is_there(track: &Track, param: Param) -> bool {
    use justice_core::{EffectKind, Instrument};
    let plugin = match param {
        Param::Plugin(_, None, _) => matches!(track.instrument, Some(Instrument::Plugin(_))),
        Param::Plugin(_, Some(id), _) => track
            .effects
            .iter()
            .any(|effect| effect.id == id && matches!(effect.kind, EffectKind::Plugin(_))),
        _ => false,
    };
    effect_is_there(&track.effects, param)
        && (plugin
            || has_points(&track.automation, param)
            || justice_core::automatable(track)
                .iter()
                .any(|(_, params)| params.contains(&param)))
}

/// Whether `param` has automation points.
pub(crate) fn is_automated(project: &Project, param: Param) -> bool {
    project_lane(project, param).is_some_and(|lane| !lane.points.is_empty())
}

/// The first point of a lane that a turn begins at `tick`: the value from before the turn,
/// just ahead of it, so that the song up to there sounds as it did.
fn begin_lane(lane: &mut AutomationLane, tick: u64, before: Option<f64>) {
    if let Some(before) = before {
        lane.put(tick.saturating_sub(1), before);
    }
}

/// Sets track parameters in `project`: an automated one gets a point at `tick`, replacing
/// those passed since `from`, any other its own value. False when one is not there.
fn write_values(
    project: &mut Project,
    values: &[(Param, f64)],
    tick: u64,
    from: Option<u64>,
) -> bool {
    values.iter().all(|&(param, value)| {
        let lane = project
            .tracks
            .iter_mut()
            .filter(|track| Some(track.id) == param.track())
            .filter(|track| lane_of(track, param).is_some_and(|lane| !lane.points.is_empty()))
            .find_map(|track| {
                let lanes = &mut Arc::make_mut(track).automation;
                lanes.iter_mut().find(|lane| lane.param == param)
            });
        match lane {
            Some(lane) => {
                if let Some(from) = from {
                    lane.clear_between(from, tick);
                }
                lane.put(tick, value);
                true
            }
            None => param.set(project, param.spec().quantize(value)).is_ok(),
        }
    })
}

/// What a lane shows at `tick`: its automation, or the parameter's own value.
fn shown_value(project: &Project, lanes: &[AutomationLane], param: Param, tick: f64) -> f64 {
    find_lane(lanes, param)
        .and_then(|lane| lane.value_at(tick))
        .or_else(|| param.get(project).ok())
        .unwrap_or(param.spec().default)
}

/// The index of the point that starts the segment holding `tick`, if `tick` is between two
/// points.
fn segment_at(lane: &AutomationLane, tick: f64) -> Option<usize> {
    let after = lane.points.partition_point(|p| (p.tick as f64) <= tick);
    (after > 0 && after < lane.points.len()).then(|| after - 1)
}

/// The curve of a segment that rises by `rise` (normalized, negative falling) after a bend
/// drag `up` pixels (negative down) from `start`: up bows the line up whichever way it runs.
/// A flat segment cannot bend.
fn bent_curve(start: f64, rise: f64, up: f32) -> f64 {
    if rise.abs() < 1e-9 {
        return start;
    }
    // Rising, a bow up is fast then slow (below 0); falling, slow then fast.
    let delta = -rise.signum() * f64::from(up / BEND_DRAG);
    (start + delta).clamp(-1.0, 1.0)
}

/// A lane to paint: of row `row`, the `place`th there, showing `param` from `top` (window
/// pixels) over `height`.
pub(crate) struct LaneAt {
    pub row: usize,
    pub place: usize,
    pub param: Param,
    pub top: Pixels,
    pub height: f32,
}

/// Paints lanes: each one's line with a faint fill under it, its points,
/// and the value of the point `touched` last. The lines are smooth curves, kept as pictures.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_lanes(
    t: &Theme,
    project: &Project,
    shown: &[LaneAt],
    touched: Option<(Param, u64)>,
    timeline: &Timeline,
    origin_x: Pixels,
    width: f32,
    pictures: &LanePictures,
    window: &mut Window,
    cx: &mut App,
) {
    for at in shown {
        let Some(lanes) = row_lanes(project, at.row) else {
            continue;
        };
        let (param, row) = (at.param, at.height);
        let top = f32::from(at.top);
        let color = project
            .tracks
            .get(at.row)
            .map_or(t.text, |track| t.track_color(track));
        let lane = find_lane(lanes, param).filter(|lane| !lane.points.is_empty());
        window.paint_quad(fill(
            Bounds::new(point(origin_x, px(top)), size(px(width), px(row - 2.0))),
            t.canvas,
        ));
        let line = if lane.is_some() {
            widgets::mix_over(color, t.text, 0.35)
        } else {
            // No automation yet: the parameter's own value, faint.
            Rgba {
                a: 0.45,
                ..t.text_muted
            }
        };
        let area = Bounds::new(point(origin_x, px(top)), size(px(width), px(row)));
        let under = Rgba { a: 0.16, ..color };
        let drawn = Drawn {
            lane: lane.cloned(),
            param,
            value: shown_value(project, lanes, param, 0.0),
            timeline: *timeline,
            width,
            scale: window.scale_factor(),
            ink: line,
            under,
        };
        pictures.paint((at.row, at.place), drawn, area, window, |window| {
            let ys = crate::curve::sample(window, area, |across| {
                let tick = timeline.x_to_tick(across * width).max(0.0);
                value_to_y(param, shown_value(project, lanes, param, tick), 0.0, row) / row
            });
            let fill = lane.is_some().then_some(((row - INSET) / row, under));
            crate::curve::Picture::new(window, area.size.height, &ys, 1.5, line, fill)
        });
        let Some(lane) = lane else {
            continue;
        };
        for point_at in &lane.points {
            let x = timeline.tick_to_x(point_at.tick as f64);
            if x < -POINT_GRAB || x > width + POINT_GRAB {
                continue;
            }
            let y = value_to_y(param, point_at.value, top, row);
            window.paint_quad(quad(
                Bounds::new(
                    point(origin_x + px(x - 4.0), px(y - 4.0)),
                    size(px(8.0), px(8.0)),
                ),
                px(4.0),
                t.text,
                px(1.5),
                widgets::mix_over(color, t.canvas, 0.2),
                gpui::BorderStyle::default(),
            ));
            if touched == Some((param, point_at.tick)) {
                // Right of the point, or left of it at the lane's end; clear of its edges.
                let text = crate::names::param_value(param, point_at.value);
                let run = gpui::TextRun {
                    len: text.len(),
                    font: gpui::font(theme::mono_font()),
                    color: t.text.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let text =
                    window
                        .text_system()
                        .shape_line(text.into(), theme::FONT_SMALL, &[run], None);
                let wide = f32::from(text.width);
                let left = if x + 10.0 + wide <= width {
                    x + 10.0
                } else {
                    x - 10.0 - wide
                };
                let line = 14.0;
                let under = y + 6.0;
                let down = if under + line <= top + row {
                    under
                } else {
                    y - 6.0 - line
                };
                text.paint(point(origin_x + px(left), px(down)), px(line), window, cx)
                    .ok();
            }
        }
    }
}

impl Workspace {
    /// Whether any automation lane shows.
    pub(crate) fn automation_shown(&self) -> bool {
        self.automation.master || !self.automation.open.is_empty()
    }

    /// Alt+A: opens the lanes of every track that has automation, the master's too; or
    /// closes every lane that is open.
    pub(crate) fn toggle_automation_view(&mut self, cx: &mut Context<'_, Self>) {
        if self.automation_shown() {
            let open = std::mem::take(&mut self.automation.open);
            self.automation
                .closed
                .extend(open.iter().map(|(id, lanes)| (*id, lanes.clone())));
            self.automation.master = false;
        } else {
            self.automation.master = self.project.master_automation.iter().any(|lane| {
                !lane.points.is_empty() && effect_is_there(&self.project.master.effects, lane.param)
            });
            let tracks: Vec<usize> = (0..self.project.tracks.len())
                .filter(|&index| has_automation(&self.project.tracks[index]))
                .collect();
            for index in tracks {
                self.open_track_lanes(index);
            }
            if !self.automation_shown() {
                self.notify_user(
                    tr("No track has automation yet: open a lane with the curve on a track's header."),
                    cx,
                );
            }
        }
        self.lanes_changed(cx);
    }

    /// The button on a track's header: opens its lanes, those it had or one; or closes them.
    pub(crate) fn toggle_track_lanes(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(id) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        match Arc::make_mut(&mut self.automation.open).remove(&id) {
            Some(lanes) => {
                self.automation.closed.insert(id, lanes);
            }
            None => self.open_track_lanes(index),
        }
        self.lanes_changed(cx);
    }

    fn open_track_lanes(&mut self, index: usize) {
        let track = &self.project.tracks[index];
        let mut lanes = self.automation.closed.remove(&track.id).unwrap_or_default();
        lanes.retain(|param| is_there(track, *param));
        if lanes.is_empty() {
            lanes.push(self.shown_param(track));
        }
        Arc::make_mut(&mut self.automation.open).insert(track.id, lanes);
    }

    /// × on the master's lane.
    pub(crate) fn close_master_lane(&mut self, cx: &mut Context<'_, Self>) {
        self.automation.master = false;
        self.lanes_changed(cx);
    }

    /// × on a lane's header: closes it; its automation plays on.
    pub(crate) fn close_lane(&mut self, index: usize, place: usize, cx: &mut Context<'_, Self>) {
        let Some(id) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        let open = Arc::make_mut(&mut self.automation.open);
        if let Some(lanes) = open.get_mut(&id) {
            if place < lanes.len() {
                lanes.remove(place);
            }
            if lanes.is_empty() {
                open.remove(&id);
            }
        }
        self.lanes_changed(cx);
    }

    /// "Show all": a lane for each automated parameter of the track that has none open.
    pub(crate) fn open_every_lane(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index) else {
            return;
        };
        let id = track.id;
        let open = Arc::make_mut(&mut self.automation.open)
            .entry(id)
            .or_default();
        let more = unopened(track, open);
        open.extend(more);
        if open.is_empty() {
            Arc::make_mut(&mut self.automation.open).remove(&id);
        }
        self.lanes_changed(cx);
    }

    /// A choice in a lane's header: the lane shows `param`. One open elsewhere on the track
    /// changes places with it.
    pub(crate) fn choose_lane(
        &mut self,
        index: usize,
        place: usize,
        param: Param,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        if let Some(lanes) = Arc::make_mut(&mut self.automation.open).get_mut(&id)
            && place < lanes.len()
        {
            match lanes.iter().position(|open| *open == param) {
                Some(other) => lanes.swap(place, other),
                None => lanes[place] = param,
            }
            self.automation.asked.insert(param);
        }
        cx.notify();
    }

    /// Lanes opened or closed: the tracks may now end above where they are scrolled to.
    fn lanes_changed(&mut self, cx: &mut Context<'_, Self>) {
        self.automation.touched = None;
        self.scroll_tracks(0.0);
        cx.notify();
    }

    /// Closes the lanes of tracks and parameters that are gone (a deleted effect's).
    pub(crate) fn drop_stale_lanes(&mut self) {
        // The master always has its other controls: only an effect of it can go.
        if let Some(param) = self.automation.master_shown
            && !effect_is_there(&self.project.master.effects, param)
        {
            self.automation.master_shown = None;
        }
        if self.automation.open.is_empty() {
            return;
        }
        let mut open = (*self.automation.open).clone();
        open.retain(|id, lanes| {
            let Some(track) = self.project.track(*id) else {
                return false;
            };
            lanes.retain(|param| is_there(track, *param));
            !lanes.is_empty()
        });
        if open != *self.automation.open {
            self.automation.open = Arc::new(open);
        }
    }

    /// Where `param`'s lane is, while it shows: its top in the window, and its height.
    fn lane_place(&self, index: usize, param: Param) -> Option<(f32, f32)> {
        let top = f32::from(self.timeline_bounds.0.get()?.origin.y) + self.lanes_top();
        let rows = self.rows();
        if index == self.project.tracks.len() {
            return self
                .automation
                .master
                .then(|| (top + rows.top(index), rows.row_height(index)));
        }
        let open = self
            .automation
            .open
            .get(&self.project.tracks.get(index)?.id)?;
        let place = open.iter().position(|open| *open == param)?;
        Some((top + rows.lane_top(index, place), crate::rows::LANE))
    }

    /// The parameter of the lane at `y` (window pixels) in row `index`; `None` on its clips.
    fn lane_param_at(&self, index: usize, y: f32) -> Option<Param> {
        if index == self.project.tracks.len() {
            return self.automation.master.then(|| self.master_shown_param());
        }
        let y = y - f32::from(self.timeline_bounds.0.get()?.origin.y) - self.lanes_top();
        let place = self.rows().lane_at(index, y)?;
        let open = self
            .automation
            .open
            .get(&self.project.tracks.get(index)?.id)?;
        open.get(place).copied()
    }

    /// Whether the pointer at window `y` is over an automation lane of row `index`.
    pub(crate) fn on_lane(&self, index: usize, y: Pixels) -> bool {
        self.lane_param_at(index, f32::from(y)).is_some()
    }

    /// The parameter a track's lane shows when nothing else was open: its first automated
    /// one, else its volume.
    pub(crate) fn shown_param(&self, track: &Track) -> Param {
        automated(track)
            .next()
            .unwrap_or(Param::TrackVolume(track.id))
    }

    /// The parameter the master's lane shows, while it is open.
    pub(crate) fn master_lane(&self) -> Option<Param> {
        self.automation.master.then(|| self.master_shown_param())
    }

    /// The parameter the master's lane shows: the one chosen, else its first automated one,
    /// else its volume.
    pub(crate) fn master_shown_param(&self) -> Param {
        self.automation
            .master_shown
            .or_else(|| {
                self.project
                    .master_automation
                    .iter()
                    .find(|lane| {
                        !lane.points.is_empty()
                            && effect_is_there(&self.project.master.effects, lane.param)
                    })
                    .map(|lane| lane.param)
            })
            .unwrap_or(Param::MasterVolume)
    }

    /// The row `param`'s lane is in: its track's, or the master's after the last.
    fn row_of(&self, param: Param) -> Option<usize> {
        match param.track() {
            Some(id) => self.project.tracks.iter().position(|track| track.id == id),
            None => Some(self.project.tracks.len()),
        }
    }

    /// Shows `param`'s lane, opening one under its track unless it has one already.
    pub(crate) fn show_automation(&mut self, param: Param, cx: &mut Context<'_, Self>) {
        self.automation.asked.insert(param);
        match param.track() {
            Some(id) => {
                let lanes = Arc::make_mut(&mut self.automation.open)
                    .entry(id)
                    .or_default();
                if !lanes.contains(&param) {
                    lanes.push(param);
                }
            }
            None => {
                self.automation.master_shown = Some(param);
                self.automation.master = true;
            }
        }
        self.lanes_changed(cx);
    }

    /// Removes a parameter's automation: its own value plays again.
    pub(crate) fn clear_automation(&mut self, param: Param, cx: &mut Context<'_, Self>) {
        if param.track().is_none() {
            let before = self.project.master_automation.clone();
            let mut after = before.clone();
            after.retain(|lane| lane.param != param);
            if after.len() != before.len() {
                self.commit(
                    justice_core::Edit::SetMasterAutomation {
                        label: msg("Clear Automation"),
                        before,
                        after,
                    },
                    Coalesce::No,
                    cx,
                );
            }
            return;
        }
        let Some(index) = param
            .track()
            .and_then(|id| self.project.tracks.iter().position(|track| track.id == id))
        else {
            return;
        };
        let mut after = self.project.tracks.clone();
        let track = Arc::make_mut(&mut after[index]);
        let before = track.automation.len();
        track.automation.retain(|lane| lane.param != param);
        if track.automation.len() != before {
            self.set_tracks(after, msg("Clear Automation"), Coalesce::No, cx);
        }
    }

    /// Changes a track's lane for `param`, creating it if needed, as one edit. False when
    /// that changed nothing.
    fn edit_lane(
        &mut self,
        lane_index: usize,
        param: Param,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut AutomationLane),
    ) -> bool {
        fn change_in(
            lanes: &mut Vec<AutomationLane>,
            param: Param,
            change: impl FnOnce(&mut AutomationLane),
        ) {
            let lane = match lanes.iter().position(|lane| lane.param == param) {
                Some(position) => &mut lanes[position],
                None => {
                    lanes.push(AutomationLane::new(param));
                    lanes.last_mut().expect("just pushed")
                }
            };
            change(lane);
            // A lane left without points goes: its parameter's own value plays again.
            lanes.retain(|lane| !lane.points.is_empty());
        }
        if lane_index == self.project.tracks.len() {
            // The master's row.
            let before = self.project.master_automation.clone();
            let mut after = before.clone();
            change_in(&mut after, param, change);
            if after == before {
                return false;
            }
            self.commit(
                justice_core::Edit::SetMasterAutomation {
                    label,
                    before,
                    after,
                },
                coalesce,
                cx,
            );
            return true;
        }
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(lane_index) else {
            return false;
        };
        change_in(&mut Arc::make_mut(track).automation, param, change);
        self.set_tracks(after, label, coalesce, cx)
    }

    /// A press in an automation lane. `x` is from the timeline's left; `y` is the
    /// window's. False when there is no lane there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn press_automation(
        &mut self,
        lane_index: usize,
        x: f32,
        y: Pixels,
        click_count: usize,
        free: bool,
        bend: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let y = f32::from(y);
        let Some(param) = self.lane_param_at(lane_index, y) else {
            return false;
        };
        let (Some(lanes), Some((top, row))) = (
            row_lanes(&self.project, lane_index).map(<[AutomationLane]>::to_vec),
            self.lane_place(lane_index, param),
        ) else {
            return true;
        };
        let hit = find_lane(&lanes, param).and_then(|lane| {
            lane.points.iter().position(|p| {
                let px_x = self.timeline.tick_to_x(p.tick as f64);
                let px_y = value_to_y(param, p.value, top, row);
                (px_x - x).abs() <= POINT_GRAB && (px_y - y).abs() <= POINT_GRAB
            })
        });
        if bend && hit.is_none() {
            self.press_bend(lane_index, &lanes, param, x, y, click_count, cx);
            cx.notify();
            return true;
        }
        match hit {
            Some(index) if click_count >= 2 => {
                self.edit_lane(
                    lane_index,
                    param,
                    msg("Remove Automation Point"),
                    Coalesce::No,
                    cx,
                    |lane| {
                        lane.points.remove(index);
                    },
                );
            }
            Some(index) => {
                let tick = find_lane(&lanes, param).map_or(0, |lane| lane.points[index].tick);
                self.automation.touched = Some((param, tick));
                self.drag = Some(Drag::Automation {
                    lane: lane_index,
                    param,
                    tick,
                    committed: false,
                });
            }
            None if click_count >= 2 => {}
            None => {
                let tick = self.snap_tick(self.timeline.x_to_tick(x), free) as u64;
                let value = y_to_value(param, y, top, row);
                let put = self.edit_lane(lane_index, param, PUT, Coalesce::No, cx, |lane| {
                    lane.put(tick, value);
                });
                self.automation.touched = Some((param, tick));
                self.drag = Some(Drag::Automation {
                    lane: lane_index,
                    param,
                    tick,
                    committed: put,
                });
            }
        }
        cx.notify();
        true
    }

    /// Follows a point drag: it moves between its neighbours.
    pub(crate) fn drag_automation(
        &mut self,
        lane_index: usize,
        param: Param,
        tick: u64,
        committed: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some(bounds), Some((top, row)), Some(lanes)) = (
            self.timeline_bounds.0.get(),
            self.lane_place(lane_index, param),
            row_lanes(&self.project, lane_index).map(<[AutomationLane]>::to_vec),
        ) else {
            return;
        };
        let Some(lane) = find_lane(&lanes, param) else {
            return;
        };
        let Ok(index) = lane.points.binary_search_by_key(&tick, |p| p.tick) else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let wanted = self.snap_tick(self.timeline.x_to_tick(x), event.modifiers.alt);
        let low = index.checked_sub(1).map_or(0, |i| lane.points[i].tick + 1);
        let high = lane
            .points
            .get(index + 1)
            .map_or(u64::MAX, |next| next.tick.saturating_sub(1));
        let to = (wanted.max(0.0) as u64).clamp(low, high.max(low));
        let value = y_to_value(param, f32::from(event.position.y), top, row);
        if to == tick && lane.points[index].value == value {
            return;
        }
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        // A point just put is dragged on in the same undo step, so under the same label.
        let label = match self.history.undo_label() {
            Some(PUT) if committed => PUT,
            _ => msg("Move Automation Point"),
        };
        self.edit_lane(lane_index, param, label, coalesce, cx, |lane| {
            let moved = lane.points.remove(index);
            lane.put_curved(to, value, Some(moved.curve));
        });
        self.automation.touched = Some((param, to));
        self.drag = Some(Drag::Automation {
            lane: lane_index,
            param,
            tick: to,
            committed: true,
        });
    }

    /// Shift and a press between two points: starts bending the segment between them, or
    /// with a double-click makes it straight.
    #[allow(clippy::too_many_arguments)]
    fn press_bend(
        &mut self,
        lane_index: usize,
        lanes: &[AutomationLane],
        param: Param,
        x: f32,
        y: f32,
        click_count: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let tick = self.timeline.x_to_tick(x).max(0.0);
        let Some(lane) = find_lane(lanes, param) else {
            return;
        };
        let Some(start) = segment_at(lane, tick) else {
            return;
        };
        let point = lane.points[start];
        if click_count >= 2 {
            if point.curve != 0.0 {
                self.edit_lane(
                    lane_index,
                    param,
                    msg("Straighten Automation"),
                    Coalesce::No,
                    cx,
                    |lane| lane.points[start].curve = 0.0,
                );
            }
            return;
        }
        self.drag = Some(Drag::AutomationBend {
            lane: lane_index,
            param,
            tick: point.tick,
            start_y: y,
            start_curve: point.curve,
            committed: false,
        });
    }

    /// Follows a bend drag: up bows the segment up, down bows it down.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn drag_bend(
        &mut self,
        lane_index: usize,
        param: Param,
        tick: u64,
        start_y: f32,
        start_curve: f64,
        committed: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(lanes) = row_lanes(&self.project, lane_index).map(<[AutomationLane]>::to_vec)
        else {
            return;
        };
        let Some(lane) = find_lane(&lanes, param) else {
            return;
        };
        let Ok(index) = lane.points.binary_search_by_key(&tick, |p| p.tick) else {
            return;
        };
        let (Some(a), Some(b)) = (lane.points.get(index), lane.points.get(index + 1)) else {
            return;
        };
        let spec = param.spec();
        let rise = spec.to_normalized(b.value) - spec.to_normalized(a.value);
        let up = start_y - f32::from(event.position.y);
        let curve = bent_curve(start_curve, rise, up);
        if (curve - a.curve).abs() < 1e-4 {
            return;
        }
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.edit_lane(
            lane_index,
            param,
            msg("Bend Automation"),
            coalesce,
            cx,
            |lane| {
                lane.points[index].curve = curve;
            },
        );
        self.drag = Some(Drag::AutomationBend {
            lane: lane_index,
            param,
            tick,
            start_y,
            start_curve,
            committed: true,
        });
    }

    /// A knob turned on an automated parameter: writes a point at the playhead instead of
    /// changing the parameter's own value. During playback a turn writes as the song plays,
    /// replacing the points it passes. True when it wrote one (the parameter is automated).
    pub(crate) fn write_automation(
        &mut self,
        param: Param,
        value: f64,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let begins = self.begins_automation(param);
        if !begins && !is_automated(&self.project, param) {
            return false;
        }
        let before = self.param_value(param);
        let Some(lane_index) = self.row_of(param) else {
            return false;
        };
        let tick = self.transport.position().max(0.0).round() as u64;
        let from = match (self.automation.writing, coalesce) {
            (Some((written, last)), Coalesce::WithPrevious) if written == param => Some(last),
            _ => None,
        };
        self.edit_lane(lane_index, param, PUT, coalesce, cx, |lane| {
            if begins {
                begin_lane(lane, tick, before);
            }
            if let Some(from) = from {
                lane.clear_between(from, tick);
            }
            lane.put(tick, value);
        });
        self.automation.writing = Some((param, tick));
        true
    }

    /// Whether a turn of `param` now starts its automation: while playing, with the lane asked
    /// for by name open, and no points in it yet.
    fn begins_automation(&self, param: Param) -> bool {
        self.automation.asked.contains(&param)
            && self
                .row_of(param)
                .is_some_and(|index| self.lane_place(index, param).is_some())
            && self.transport.is_playing()
            && !is_automated(&self.project, param)
    }

    /// Turns several parameters of a track at once, as one edit: each as
    /// [`Self::write_automation`] when it is automated, its own value when not. True when
    /// something changed.
    pub(crate) fn set_params(
        &mut self,
        values: &[(Param, f64)],
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(&(first, _)) = values.first() else {
            return false;
        };
        let tick = self.transport.position().max(0.0).round() as u64;
        // The first stands for them all: they are always turned together.
        let from = match (self.automation.writing, coalesce) {
            (Some((written, last)), Coalesce::WithPrevious) if written == first => Some(last),
            _ => None,
        };
        // The master's: its effects are no track's.
        if first.track().is_none() {
            let automated = |&(param, _): &(Param, f64)| {
                self.begins_automation(param) || is_automated(&self.project, param)
            };
            if values.iter().any(automated) {
                for &(param, value) in values {
                    self.set_param(param, value, coalesce, cx);
                }
                return true;
            }
            let changes: Option<Vec<(Param, f64, f64)>> = values
                .iter()
                .map(|&(param, value)| {
                    let before = param.get(&self.project).ok()?;
                    Some((param, before, param.spec().quantize(value)))
                })
                .collect();
            let Some(changes) = changes.filter(|all| all.iter().any(|one| one.1 != one.2)) else {
                return false;
            };
            self.commit(
                justice_core::Edit::SetParams {
                    label,
                    changes: changes.into(),
                },
                coalesce,
                cx,
            );
            return true;
        }
        let mut project = (*self.project).clone();
        for &(param, _) in values {
            if self.begins_automation(param)
                && let Some(index) = self.row_of(param)
                && let Some(track) = project.tracks.get_mut(index)
            {
                let mut lane = AutomationLane::new(param);
                begin_lane(&mut lane, tick, self.param_value(param));
                let lanes = &mut Arc::make_mut(track).automation;
                lanes.retain(|one| one.param != param);
                lanes.push(lane);
            }
        }
        if !write_values(&mut project, values, tick, from) {
            return false;
        }
        self.automation.writing = Some((first, tick));
        self.set_tracks(project.tracks, label, coalesce, cx)
    }

    /// The value a control shows for `param`: its automation at the playhead if it has any.
    pub(crate) fn param_value(&self, param: Param) -> Option<f64> {
        let tick = self.transport.position().max(0.0);
        project_lane(&self.project, param)
            .and_then(|lane| lane.value_at(tick))
            .or_else(|| param.get(&self.project).ok())
    }

    /// The project the device cards and the mixer show: with automated parameters at their
    /// values at the playhead, so their knobs move as the song plays.
    pub(crate) fn controls_project(&mut self, revision: u64, any: u64) -> ProjectRef {
        let lanes: Vec<(Param, &AutomationLane)> = self
            .project
            .tracks
            .iter()
            .flat_map(|track| track.automation.iter())
            .chain(&self.project.master_automation)
            .filter(|lane| !lane.points.is_empty())
            .map(|lane| (lane.param, lane))
            .collect();
        if lanes.is_empty() {
            self.automation.controls = None;
            return ProjectRef {
                project: self.project.clone(),
                revision,
            };
        }
        let tick = self.transport.position().max(0.0);
        let values: Vec<(Param, f64)> = lanes
            .iter()
            .filter_map(|(param, lane)| Some((*param, lane.value_at(tick)?)))
            .collect();
        let mut key: Vec<u64> = values.iter().map(|(_, value)| value.to_bits()).collect();
        // One copy serves every panel: made again when the project or a value changes, but
        // only a value moves the revision of panels that don't show the change.
        key.push(any);
        let made_for = self.automation.controls.as_ref().map(|(_, key)| key);
        if made_for != Some(&key) {
            let moved = made_for.is_none_or(|was| was[..was.len() - 1] != key[..key.len() - 1]);
            let mut project = (*self.project).clone();
            for (param, value) in values {
                param.set(&mut project, value).ok();
            }
            self.automation.controls = Some((Arc::new(project), key));
            self.automation.controls_revision += u64::from(moved);
        }
        let (project, _) = self.automation.controls.as_ref().expect("made above");
        ProjectRef {
            project: project.clone(),
            // Changes with the project's revision and with the values shown.
            revision: revision ^ (self.automation.controls_revision << 40),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bend_drag_bows_the_line_the_way_the_pointer_goes() {
        // Up on a rising segment: fast then slow, so it bows up.
        let rising = bent_curve(0.0, 0.5, 30.0);
        assert!(rising < 0.0, "{rising}");
        assert!(justice_core::bend(0.5, rising) > 0.5);
        // Up on a falling one: slow then fast, so it stays high longer, bowing up too.
        let falling = bent_curve(0.0, -0.5, 30.0);
        assert!(falling > 0.0, "{falling}");
        // Far drags stop at the steepest; flat segments do not bend.
        assert_eq!(bent_curve(0.0, 0.5, 10_000.0), -1.0);
        assert_eq!(bent_curve(0.3, 0.0, 50.0), 0.3);
        // Between points only.
        let mut lane = AutomationLane::new(Param::TrackPan(TrackId::new(1)));
        lane.put(100, 0.0);
        lane.put(200, 1.0);
        assert_eq!(segment_at(&lane, 150.0), Some(0));
        assert_eq!(segment_at(&lane, 50.0), None);
        assert_eq!(segment_at(&lane, 250.0), None);
    }

    #[test]
    fn show_all_offers_what_is_automated_without_a_lane() {
        let project = justice_core::demo_project(
            "Lanes",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let mut track = (*project.tracks[0]).clone();
        let (volume, pan) = (Param::TrackVolume(track.id), Param::TrackPan(track.id));
        assert!(!has_automation(&track));
        let mut lane = AutomationLane::new(pan);
        lane.put(0, 0.5);
        // A lane without points is no automation.
        track.automation = vec![AutomationLane::new(volume), lane];
        assert!(has_automation(&track));
        assert_eq!(unopened(&track, &[volume]), [pan]);
        assert!(unopened(&track, &[pan]).is_empty());
        assert!(is_there(&track, pan));
        // The automation of an instrument that was removed can still be shown.
        let cutoff = Param::Synth(track.id, justice_core::SynthParam::Cutoff);
        let mut lane = AutomationLane::new(cutoff);
        lane.put(0, 0.5);
        track.automation.push(lane);
        track.instrument = None;
        assert!(is_there(&track, cutoff));
        // That of an effect that was deleted can not.
        let mix = Param::Effect(
            track.id,
            justice_core::EffectId::new(77),
            justice_core::EffectParam::ReverbMix,
        );
        let mut lane = AutomationLane::new(mix);
        lane.put(0, 0.5);
        track.automation = vec![lane];
        assert!(!is_there(&track, mix) && !has_automation(&track));
        assert!(!is_there(&track, Param::TrackPan(TrackId::new(987_654))));
    }

    #[test]
    fn the_first_turn_leaves_the_song_before_it_as_it_was() {
        let mut lane = AutomationLane::new(Param::TrackPan(TrackId::new(1)));
        begin_lane(&mut lane, 960, Some(-0.5));
        lane.put(960, 0.25);
        assert_eq!(lane.value_at(0.0), Some(-0.5));
        assert_eq!(lane.value_at(959.0), Some(-0.5));
        assert_eq!(lane.value_at(5_000.0), Some(0.25));
        // At the song's start there is nothing before: the turn's value replaces it.
        let mut lane = AutomationLane::new(Param::TrackPan(TrackId::new(1)));
        begin_lane(&mut lane, 0, Some(-0.5));
        lane.put(0, 0.25);
        assert_eq!(lane.points.len(), 1);
    }

    #[test]
    fn values_turned_together_are_one_undo_step_automated_or_not() {
        let mut project = justice_core::demo_project(
            "Together",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let track = project.tracks[0].id;
        let (volume, pan) = (Param::TrackVolume(track), Param::TrackPan(track));
        let mut lane = AutomationLane::new(volume);
        for tick in [0, 150, 900] {
            lane.put(tick, -6.0);
        }
        Arc::make_mut(&mut project.tracks[0]).automation = vec![lane];
        let original = project.clone();
        let mut history = justice_core::History::default();
        for (step, from) in [(1_u64, None), (2, Some(100)), (3, Some(200))] {
            let mut after = project.clone();
            let values = [(pan, step as f64 / 10.0), (volume, -(step as f64))];
            assert!(write_values(&mut after, &values, step * 100, from));
            let edit = justice_core::Edit::SetTracks {
                label: "Together",
                before: project.tracks.clone(),
                after: after.tracks,
            };
            let coalesce = if from.is_some() {
                Coalesce::WithPrevious
            } else {
                Coalesce::No
            };
            history.commit(&mut project, edit, coalesce).expect("edit");
        }
        assert!((pan.get(&project).expect("pan") - 0.3).abs() < 1e-6);
        let ticks: Vec<u64> = project_lane(&project, volume)
            .expect("lane")
            .points
            .iter()
            .map(|p| p.tick)
            .collect();
        assert_eq!(
            ticks,
            [0, 100, 200, 300, 900],
            "the point passed at 150 goes"
        );
        history.undo(&mut project).expect("undo");
        assert_eq!(project, original, "one step takes it all back");
    }

    #[test]
    fn the_row_after_the_last_track_holds_the_masters_lanes() {
        let mut project = justice_core::demo_project(
            "Rows",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let mut volume = AutomationLane::new(Param::MasterVolume);
        volume.put(0, -6.0);
        project.master_automation = vec![volume];
        let tracks = project.tracks.len();
        assert_eq!(
            row_lanes(&project, 0).map(<[AutomationLane]>::len),
            Some(project.tracks[0].automation.len())
        );
        assert_eq!(
            row_lanes(&project, tracks).map(<[AutomationLane]>::len),
            Some(1)
        );
        assert!(row_lanes(&project, tracks + 1).is_none());
        assert!(is_automated(&project, Param::MasterVolume));
        assert!(!is_automated(&project, Param::MasterLimiter));
        assert_eq!(
            project_lane(&project, Param::MasterVolume).and_then(|lane| lane.value_at(10.0)),
            Some(-6.0)
        );
    }

    #[test]
    fn values_and_heights_convert_both_ways() {
        let param = Param::TrackPan(TrackId::new(1));
        let (top, row) = (100.0, 64.0);
        for value in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let y = value_to_y(param, value, top, row);
            let back = y_to_value(param, y, top, row);
            assert!((back - value).abs() < 1e-3, "{value} -> {y} -> {back}");
        }
        // Up is more.
        assert!(value_to_y(param, 1.0, top, row) < value_to_y(param, -1.0, top, row));
    }
}
