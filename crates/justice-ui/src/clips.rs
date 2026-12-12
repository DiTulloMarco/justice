//! Editing the arrangement: tracks and clips.
//!
//! - click a clip: select it (Shift adds or removes); drag it: move the selection in time and
//!   across tracks, snapped to the grid (Alt for free); hold Shift while dragging to duplicate
//! - drag a clip's right end: resize the selection
//! - double-click an empty lane: a one-bar clip, opened in the piano roll
//! - Ctrl+D duplicates the selection after itself, Delete removes it, Esc clears it
//! - Ctrl+T adds an instrument track after the selected one; the palette deletes a track
//!
//! Every gesture is one undo step: an [`Edit::SetTracks`] built by `justice_core::arrange`
//! from the tracks as they were when the gesture started.

use crate::app::{Drag, Workspace};
use gpui::{Context, MouseMoveEvent, Pixels};
use justice_core::{
    Clip, ClipId, Coalesce, Edit, GainPoint, Instrument, MidiClip, Track, TrackId, TrackKind,
    arrange,
};
use std::{collections::BTreeSet, sync::Arc};

/// Whether a track name was given automatically ("Synth 2", "Drums 1", "Acid 3"), so
/// loading something else may rename the track; a name the user chose is kept.
pub(crate) fn is_automatic_name(name: &str) -> bool {
    name.rsplit_once(' ').is_some_and(|(base, n)| {
        n.parse::<u32>().is_ok()
            && (base == "Synth"
                || base == "Drums"
                || justice_core::presets::presets()
                    .iter()
                    .any(|preset| preset.name == base))
    })
}

/// Pixels inside an item's right end that grab it for resizing (less on short items, so
/// they can still be moved).
const EDGE_INSIDE: f32 = 6.0;
/// Pixels past an item's right end that still grab it: missing the end by a little must
/// not draw a new item.
const EDGE_OUTSIDE: f32 = 8.0;

/// The x range that grabs the right end of an item drawn from `x0` to `x1` for resizing;
/// `next` is where the next item in its row starts, which the range stops at.
pub(crate) fn edge_zone(x0: f32, x1: f32, next: Option<f32>) -> (f32, f32) {
    let inside = EDGE_INSIDE.min((x1 - x0) / 3.0);
    let outside = next.map_or(EDGE_OUTSIDE, |next| (next - x1).clamp(0.0, EDGE_OUTSIDE));
    (x1 - inside, x1 + outside)
}

/// The clip on `lane` whose right end `x` grabs, if any, as the timeline draws it.
pub(crate) fn clip_edge_at(
    tracks: &[Arc<justice_core::Track>],
    lane: usize,
    x: f32,
    timeline: &crate::timeline::Timeline,
) -> Option<ClipId> {
    let clips = &tracks.get(lane)?.clips;
    clips
        .iter()
        .filter_map(|clip| {
            let x0 = timeline.tick_to_x(clip.start_tick() as f64);
            let x1 = timeline.tick_to_x(clip.end_tick() as f64);
            let next = clips
                .iter()
                .filter(|other| other.start_tick() >= clip.end_tick() && other.id() != clip.id())
                .map(|other| timeline.tick_to_x(other.start_tick() as f64))
                .reduce(f32::min);
            let (from, to) = edge_zone(x0, x1, next);
            (from..=to)
                .contains(&x)
                .then(|| (clip.id(), (x - x1).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

/// What a clip drag is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipDrag {
    Move,
    Resize,
}

/// Arrangement editing state kept by the workspace.
#[derive(Default)]
pub(crate) struct ClipEdit {
    pub selection: Arc<BTreeSet<ClipId>>,
    /// The tracks when the current gesture started; each pointer move recomputes from them.
    pub base: Option<Vec<Arc<Track>>>,
    /// Set once a drag duplicates (Shift): the selection then holds the copies.
    pub copying: bool,
    /// A Shift-click on a selected clip: deselect it on release, unless it was dragged.
    pub deselect_on_release: Option<ClipId>,
    /// The clips selected when a Shift+drag box began: the box adds to them.
    pub box_base: Arc<BTreeSet<ClipId>>,
    /// The last press was in the arrangement, not the piano roll: Ctrl+D and Delete act on
    /// the clips.
    pub focused: bool,
}

/// Pointer distance, in pixels, that grabs a volume point or the volume line.
const POINT_GRAB: f32 = 6.0;
const LINE_GRAB: f32 = 5.0;

/// An audio clip's waveform area inside its lane, from the lane's top: under the 15 px
/// title (clip 4 px down), 2 px in from the clip's bottom (5 px up from the lane's).
pub(crate) fn clip_body(row: f32) -> (f32, f32) {
    (4.0 + 15.0 + 2.0, row - 5.0 - 2.0)
}

/// Where a level sits on the volume line, inside a body from `top` to `bottom`: +6 dB at
/// the top (3 px in), silence at the bottom.
pub(crate) fn level_y(db: f32, top: f32, bottom: f32) -> f32 {
    let (floor, ceiling) = (
        justice_core::GAIN_POINT_FLOOR_DB,
        justice_core::GAIN_POINT_CEILING_DB,
    );
    let fraction = (db.clamp(floor, ceiling) - floor) / (ceiling - floor);
    let (top, bottom) = (top + 3.0, bottom - 1.0);
    bottom - fraction * (bottom - top).max(1.0)
}

/// The level at height `y` on the volume line: [`level_y`] backwards.
fn y_level(y: f32, top: f32, bottom: f32) -> f32 {
    let (floor, ceiling) = (
        justice_core::GAIN_POINT_FLOOR_DB,
        justice_core::GAIN_POINT_CEILING_DB,
    );
    let (top, bottom) = (top + 3.0, bottom - 1.0);
    let fraction = ((bottom - y) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
    floor + fraction * (ceiling - floor)
}

impl Workspace {
    /// Commits a new track list; false if nothing changed.
    pub(crate) fn set_tracks(
        &mut self,
        after: Vec<Arc<Track>>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let before = &self.project.tracks;
        if before.len() == after.len()
            && before
                .iter()
                .zip(&after)
                .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
        {
            return false;
        }
        let before = before.clone();
        self.commit(
            Edit::SetTracks {
                label,
                before,
                after,
            },
            coalesce,
            cx,
        );
        true
    }

    pub(crate) fn alloc_id(&mut self) -> u64 {
        Arc::make_mut(&mut self.project).alloc_id()
    }

    /// The lane under a y in timeline pixels (below the ruler), clamped to the tracks.
    pub(crate) fn lane_at(&self, y: Pixels) -> usize {
        let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
        let lane = ((f32::from(y - crate::theme::STRIP_HEIGHT) + self.track_scroll) / row)
            .floor()
            .max(0.0) as usize;
        lane.min(self.project.tracks.len().saturating_sub(1))
    }

    /// The track whose lane is under a window y, or `None` on the ruler or below the tracks.
    pub(crate) fn lane_under(&self, y: Pixels) -> Option<usize> {
        let bounds = self.timeline_bounds.0.get()?;
        let y = f32::from(y - bounds.origin.y - crate::theme::STRIP_HEIGHT);
        if y < 0.0 {
            return None;
        }
        let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
        let lane = ((y + self.track_scroll) / row).floor() as usize;
        (lane < self.project.tracks.len()).then_some(lane)
    }

    /// Snaps a tick to the visible grid unless `free`.
    pub(crate) fn snap_tick(&self, tick: f64, free: bool) -> f64 {
        if free == self.snap {
            return tick.max(0.0);
        }
        let step = self.grid_step() as f64;
        ((tick / step).round() * step).max(0.0)
    }

    pub(crate) fn grid_step(&self) -> u64 {
        crate::grid::snap_step(
            self.arrangement_grid,
            &self.timeline,
            self.ticks_per_beat(),
            self.ticks_per_bar(),
            12.0,
        )
    }

    /// A press on an audio clip's volume line (`y_in_lane` from the lane's top): on a point,
    /// drag it (a double-click removes it); elsewhere on the line, add a point there and drag
    /// it. False anywhere else.
    pub(crate) fn press_volume_line(
        &mut self,
        lane: usize,
        x: f32,
        y_in_lane: f32,
        click_count: usize,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (top, bottom) = clip_body(f32::from(crate::theme::TRACK_ROW_HEIGHT));
        if !(top - LINE_GRAB..bottom + LINE_GRAB).contains(&y_in_lane) {
            return false;
        }
        let tick = self.timeline.x_to_tick(x).max(0.0);
        let Some(Clip::Audio(audio)) = arrange::clip_at(&self.project.tracks, lane, tick as u64)
        else {
            return false;
        };
        let audio = audio.clone();
        let into = (tick - audio.start_tick as f64).clamp(0.0, audio.length_ticks as f64);
        // A point under the pointer.
        let near = audio.gain_points.iter().position(|point| {
            let px = self
                .timeline
                .tick_to_x((audio.start_tick + point.tick) as f64);
            let py = level_y(point.db + audio.gain_db, top, bottom);
            (px - x).abs() <= POINT_GRAB && (py - y_in_lane).abs() <= POINT_GRAB
        });
        let index = match near {
            Some(index) if click_count >= 2 => {
                let mut points = audio.gain_points.clone();
                points.remove(index);
                self.set_volume_line(audio.id, audio.gain_db, points, "Remove Volume Point", cx);
                return true;
            }
            Some(index) => index,
            None => {
                let line = level_y(audio.level_db_at(into), top, bottom);
                if (line - y_in_lane).abs() > LINE_GRAB {
                    return false;
                }
                // A new point on the line. The clip's own level folds into the points, so
                // the line is all points from here on.
                let mut points: Vec<GainPoint> = audio
                    .gain_points
                    .iter()
                    .map(|point| GainPoint {
                        db: (point.db + audio.gain_db).clamp(
                            justice_core::GAIN_POINT_FLOOR_DB,
                            justice_core::GAIN_POINT_CEILING_DB,
                        ),
                        ..*point
                    })
                    .collect();
                let at = into.round() as u64;
                let index = points.partition_point(|point| point.tick < at);
                if points.get(index).is_some_and(|point| point.tick == at) {
                    index
                } else {
                    points.insert(
                        index,
                        GainPoint {
                            tick: at,
                            db: audio.level_db_at(into).clamp(
                                justice_core::GAIN_POINT_FLOOR_DB,
                                justice_core::GAIN_POINT_CEILING_DB,
                            ),
                        },
                    );
                    self.set_volume_line(audio.id, 0.0, points, "Add Volume Point", cx);
                    index
                }
            }
        };
        self.clips.selection = Arc::new(BTreeSet::from([audio.id]));
        self.clips.focused = true;
        self.select_track(lane, cx);
        self.drag = Some(Drag::VolumePoint {
            clip: audio.id,
            lane,
            index,
            moved: false,
        });
        cx.notify();
        true
    }

    /// Drags a volume point: in time between its neighbours, in level with the pointer.
    pub(crate) fn drag_volume_point(&mut self, x: f32, y: Pixels, cx: &mut Context<'_, Self>) {
        let Some(Drag::VolumePoint {
            clip,
            lane,
            index,
            moved,
        }) = self.drag
        else {
            return;
        };
        let Some(Clip::Audio(audio)) = self
            .project
            .tracks
            .get(lane)
            .and_then(|track| track.clips.iter().find(|c| c.id() == clip))
        else {
            return;
        };
        let audio = audio.clone();
        if index >= audio.gain_points.len() {
            return;
        }
        let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
        let (top, bottom) = clip_body(row);
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let lane_top = f32::from(bounds.origin.y + crate::theme::STRIP_HEIGHT) - self.track_scroll
            + lane as f32 * row;
        let y_in_lane = f32::from(y) - lane_top;
        let points = &audio.gain_points;
        let low = if index == 0 {
            0
        } else {
            points[index - 1].tick + 1
        };
        let high = points
            .get(index + 1)
            .map_or(audio.length_ticks, |next| next.tick.saturating_sub(1))
            .max(low);
        let tick = (self.timeline.x_to_tick(x) - audio.start_tick as f64)
            .round()
            .clamp(low as f64, high as f64) as u64;
        let db = (y_level(y_in_lane, top, bottom) - audio.gain_db).clamp(
            justice_core::GAIN_POINT_FLOOR_DB,
            justice_core::GAIN_POINT_CEILING_DB,
        );
        let db = (db * 10.0).round() / 10.0;
        let mut after = points.clone();
        after[index] = GainPoint { tick, db };
        if after == *points {
            return;
        }
        // The whole drag is one undo step with the point it may have added.
        let coalesce = Coalesce::WithPrevious;
        let _ = moved;
        self.set_volume_line_with(
            audio.id,
            audio.gain_db,
            after,
            "Move Volume Point",
            coalesce,
            cx,
        );
        self.drag = Some(Drag::VolumePoint {
            clip,
            lane,
            index,
            moved: true,
        });
    }

    fn set_volume_line(
        &mut self,
        id: ClipId,
        gain_db: f32,
        points: Vec<GainPoint>,
        label: &'static str,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        self.set_volume_line_with(id, gain_db, points, label, Coalesce::No, cx)
    }

    /// Sets an audio clip's level and volume points; false if unchanged.
    fn set_volume_line_with(
        &mut self,
        id: ClipId,
        gain_db: f32,
        points: Vec<GainPoint>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let mut after = self.project.tracks.clone();
        for track in &mut after {
            let Some(index) = track.clips.iter().position(|clip| clip.id() == id) else {
                continue;
            };
            if let Clip::Audio(audio) = &track.clips[index]
                && (audio.gain_points != points || audio.gain_db != gain_db)
                && let Clip::Audio(audio) = &mut Arc::make_mut(track).clips[index]
            {
                audio.gain_points = points;
                audio.gain_db = gain_db;
                return self.set_tracks(after, label, coalesce, cx);
            }
            return false;
        }
        false
    }

    /// Flattens an audio clip's volume line back to 0 dB (its menu).
    pub(crate) fn reset_volume_line(&mut self, id: ClipId, cx: &mut Context<'_, Self>) {
        self.set_volume_line(id, 0.0, Vec::new(), "Reset Volume", cx);
    }

    /// A press on a lane: on a clip, select it and start moving or resizing it. Returns false
    /// when there is no clip under the pointer.
    pub(crate) fn press_clip(
        &mut self,
        lane: usize,
        x: f32,
        shift: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let tick = self.timeline.x_to_tick(x).max(0.0);
        // A clip's right end, just inside or just past it, resizes it.
        let edge = clip_edge_at(&self.project.tracks, lane, x, &self.timeline);
        let clip = match edge {
            Some(id) => self.project.tracks[lane]
                .clips
                .iter()
                .find(|clip| clip.id() == id),
            None => arrange::clip_at(&self.project.tracks, lane, tick as u64),
        };
        let Some(clip) = clip else {
            return false;
        };
        let (id, start, end) = (clip.id(), clip.start_tick(), clip.end_tick());
        let mut selection = (*self.clips.selection).clone();
        if shift {
            if !selection.insert(id) {
                self.clips.deselect_on_release = Some(id);
            }
        } else if !selection.contains(&id) {
            selection = BTreeSet::from([id]);
        }
        self.clips.selection = Arc::new(selection);
        self.clips.focused = true;
        let resize = edge.is_some();
        self.clips.base = Some(self.project.tracks.clone());
        self.clips.copying = false;
        self.drag = Some(Drag::Clips {
            mode: if resize {
                ClipDrag::Resize
            } else {
                ClipDrag::Move
            },
            anchor_tick: tick,
            anchor_lane: lane,
            grab_start: start,
            grab_end: end,
            committed: false,
        });
        self.select_track(lane, cx);
        cx.notify();
        true
    }

    /// Drags clips: moves (Shift duplicates) or resizes the selection.
    pub(crate) fn drag_clips(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::Clips {
            mode,
            anchor_tick,
            anchor_lane,
            grab_start,
            grab_end,
            committed,
        }) = self.drag
        else {
            return;
        };
        let (Some(bounds), Some(mut base)) =
            (self.timeline_bounds.0.get(), self.clips.base.clone())
        else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let free = event.modifiers.alt;
        let delta = self.timeline.x_to_tick(x).max(0.0) - anchor_tick;
        let (after, label) = match mode {
            ClipDrag::Move => {
                let target = self.snap_tick(grab_start as f64 + delta, free);
                let ticks = target as i64 - grab_start as i64;
                let lanes =
                    self.lane_at(event.position.y - bounds.origin.y) as i32 - anchor_lane as i32;
                if event.modifiers.shift && !self.clips.copying && (ticks != 0 || lanes != 0) {
                    // Duplicate: copies over the originals become what moves.
                    let selection = Arc::clone(&self.clips.selection);
                    let mut next = self.project.next_id;
                    let (copied, pairs) = arrange::copy_in_place(&base, &selection, || {
                        next += 1;
                        next - 1
                    });
                    Arc::make_mut(&mut self.project).next_id = next;
                    base = copied;
                    self.clips.base = Some(base.clone());
                    self.clips.selection = Arc::new(pairs.iter().map(|(_, copy)| *copy).collect());
                    self.clips.copying = true;
                }
                let label = if self.clips.copying {
                    "Duplicate Clips"
                } else {
                    "Move Clips"
                };
                (
                    arrange::move_clips(&base, &self.clips.selection, ticks, lanes),
                    label,
                )
            }
            ClipDrag::Resize => {
                let target = self.snap_tick(grab_end as f64 + delta, free);
                let ticks = target as i64 - grab_end as i64;
                let min = if free { 1 } else { self.grid_step() };
                (
                    arrange::resize_clips(&base, &self.clips.selection, ticks, min),
                    "Resize Clips",
                )
            }
        };
        // What the clips now cover is cleared, live: moving on gives it back, since every
        // move starts again from the tracks as they were when the drag began.
        let selection = Arc::clone(&self.clips.selection);
        let after = self.clear_under(&after, &selection);
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        if self.set_tracks(after, label, coalesce, cx) {
            self.drag = Some(Drag::Clips {
                mode,
                anchor_tick,
                anchor_lane,
                grab_start,
                grab_end,
                committed: true,
            });
        }
    }

    /// Draws a new clip from the press to the pointer, on the grid: made once the pointer has
    /// moved a few pixels, then resized as it moves, all one undo step. It stops short of the
    /// next clip on the lane.
    pub(crate) fn drag_draw_clip(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::DrawClip {
            lane,
            start,
            press_x,
            clip,
        }) = self.drag
        else {
            return;
        };
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        if clip.is_none() && (x - press_x).abs() < 4.0 {
            return;
        }
        let Some(track) = self.project.tracks.get(lane).cloned() else {
            return;
        };
        let free = event.modifiers.alt;
        let step = if free { 1 } else { self.grid_step().max(1) };
        let tick = self.timeline.x_to_tick(x).max(0.0) as u64;
        // Up to the grid line past the pointer, at least one step.
        let end = (tick.div_ceil(step) * step).max(start + step);
        let limit = track
            .clips
            .iter()
            .filter(|other| Some(other.id()) != clip)
            .map(Clip::start_tick)
            .filter(|&other| other > start)
            .min();
        let end = limit.map_or(end, |limit| end.min(limit));
        if end <= start {
            return;
        }
        let mut after = self.project.tracks.clone();
        let id = match clip {
            Some(id) => {
                let Some(track) = after.get_mut(lane) else {
                    return;
                };
                for existing in &mut Arc::make_mut(track).clips {
                    if existing.id() == id
                        && let Clip::Midi(midi) = existing
                    {
                        midi.length_ticks = end - start;
                    }
                }
                id
            }
            None => {
                let id = ClipId::new(self.alloc_id());
                let new = Clip::Midi(MidiClip {
                    id,
                    name: track.name.clone(),
                    start_tick: start,
                    length_ticks: end - start,
                    notes: Arc::default(),
                });
                after = arrange::add_clip(&self.project.tracks, lane, new);
                id
            }
        };
        let coalesce = if clip.is_some() {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        if self.set_tracks(after, "Create Clip", coalesce, cx) {
            self.clips.selection = Arc::new(BTreeSet::from([id]));
            self.drag = Some(Drag::DrawClip {
                lane,
                start,
                press_x,
                clip: Some(id),
            });
        }
    }

    /// Grows the Shift+drag box to the pointer and selects what it touches, on top of the
    /// clips selected before it began.
    pub(crate) fn drag_clip_box(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::ClipBox { from, .. }) = self.drag else {
            return;
        };
        let base = Arc::clone(&self.clips.box_base);
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let y = f32::from(event.position.y - bounds.origin.y - crate::theme::STRIP_HEIGHT);
        let to = (self.timeline.x_to_tick(x).max(0.0), y + self.track_scroll);
        let (t0, t1) = (from.0.min(to.0), from.0.max(to.0));
        let (y0, y1) = (from.1.min(to.1), from.1.max(to.1));
        let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
        let mut selection = (*base).clone();
        for (lane, track) in self.project.tracks.iter().enumerate() {
            let (top, bottom) = (lane as f32 * row, (lane + 1) as f32 * row);
            if bottom <= y0 || top >= y1 {
                continue;
            }
            for clip in &track.clips {
                let (start, end) = (clip.start_tick() as f64, clip.end_tick() as f64);
                if end > t0 && start < t1 {
                    selection.insert(clip.id());
                }
            }
        }
        self.clips.selection = Arc::new(selection);
        self.drag = Some(Drag::ClipBox { from, to });
        cx.notify();
    }

    /// Ends a clip drag on mouse up.
    pub(crate) fn finish_clip_drag(&mut self, drag: &Drag) {
        let deselect = self.clips.deselect_on_release.take();
        if let (
            Some(id),
            Drag::Clips {
                committed: false, ..
            },
        ) = (deselect, drag)
        {
            let mut selection = (*self.clips.selection).clone();
            selection.remove(&id);
            self.clips.selection = Arc::new(selection);
        }
        self.clips.base = None;
        self.clips.copying = false;
    }

    /// A one-bar MIDI clip on a lane at the bar under `tick`, opened in the piano roll.
    pub(crate) fn create_clip(&mut self, lane: usize, tick: f64, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(lane).cloned() else {
            return;
        };
        if track.instrument.is_none() {
            return;
        }
        let bar = self.ticks_per_bar().max(1);
        let mut start = (tick.max(0.0) as u64 / bar) * bar;
        // Not over the clip before it, nor past the one after.
        for clip in &track.clips {
            if (clip.start_tick()..clip.end_tick()).contains(&start) {
                start = clip.end_tick();
            }
        }
        let next = track
            .clips
            .iter()
            .map(Clip::start_tick)
            .filter(|&clip_start| clip_start > start)
            .min();
        let length = next.map_or(bar, |next| (next - start).min(bar));
        if length == 0 {
            return;
        }
        let id = ClipId::new(self.alloc_id());
        let clip = Clip::Midi(MidiClip {
            id,
            name: track.name.clone(),
            start_tick: start,
            length_ticks: length,
            notes: Arc::default(),
        });
        let after = arrange::add_clip(&self.project.tracks, lane, clip);
        if self.set_tracks(after, "Create Clip", Coalesce::No, cx) {
            self.clips.selection = Arc::new(BTreeSet::from([id]));
            self.select_track(lane, cx);
            self.open_clip(track.id, id, cx);
        }
    }

    /// Deletes the selected clips.
    pub(crate) fn delete_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        if self.clips.selection.is_empty() {
            return;
        }
        let after = arrange::remove_clips(&self.project.tracks, &self.clips.selection);
        let count = self.clips.selection.len();
        if self.set_tracks(
            after,
            if count == 1 {
                "Delete Clip"
            } else {
                "Delete Clips"
            },
            Coalesce::No,
            cx,
        ) {
            self.clips.selection = Arc::default();
        }
    }

    /// `arrange::clear_under` with ids from the project.
    pub(crate) fn clear_under(
        &mut self,
        tracks: &[Arc<Track>],
        winners: &BTreeSet<ClipId>,
    ) -> Vec<Arc<Track>> {
        let mut next = self.project.next_id;
        let frames_per_tick = justice_core::ticks_to_frames(
            justice_core::TICKS_PER_QUARTER * 1_000,
            self.project.sample_rate,
            self.project.tempo,
        ) as f64
            / (justice_core::TICKS_PER_QUARTER * 1_000) as f64;
        let after = arrange::clear_under(
            tracks,
            winners,
            || {
                next += 1;
                next - 1
            },
            frames_per_tick,
        );
        Arc::make_mut(&mut self.project).next_id = next;
        after
    }

    /// Duplicates the selected clips after themselves (Ctrl+D); the copies are selected.
    pub(crate) fn duplicate_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        if self.clips.selection.is_empty() {
            return;
        }
        let mut next = self.project.next_id;
        let (after, copies) =
            arrange::duplicate_after(&self.project.tracks, &self.clips.selection, || {
                next += 1;
                next - 1
            });
        Arc::make_mut(&mut self.project).next_id = next;
        let after = self.clear_under(&after, &copies);
        if self.set_tracks(after, "Duplicate Clips", Coalesce::No, cx) {
            self.clips.selection = Arc::new(copies);
        }
    }

    /// Adds an instrument track at the end (Ctrl+T), selected and ready to play.
    pub(crate) fn add_track(&mut self, cx: &mut Context<'_, Self>) {
        self.add_track_with("Synth", Instrument::default(), cx);
    }

    /// The first free numbered name for `base`: "Synth 2" if "Synth 1" exists.
    /// `name` itself when no track has it, else `name 2`, `name 3`…: for tracks named after
    /// what they play.
    pub(crate) fn free_track_name(&self, base: &str) -> String {
        let taken = |name: &str| self.project.tracks.iter().any(|track| track.name == name);
        (1..)
            .map(|n| format!("{base} {n}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| base.to_owned())
    }

    /// Adds a track at the end with one empty clip of `length` at the start, as one undo
    /// step, and selects it.
    pub(crate) fn insert_track_with_clip(
        &mut self,
        name: String,
        instrument: Instrument,
        length: u64,
        cx: &mut Context<'_, Self>,
    ) -> Option<(TrackId, ClipId)> {
        let index = self.project.tracks.len();
        let id = TrackId::new(self.alloc_id());
        let clip = ClipId::new(self.alloc_id());
        let mut track = Track::instrument(id, name, instrument);
        track
            .clips
            .push(Clip::Midi(MidiClip::new(clip, "Pattern", 0, length)));
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if !self.set_tracks(after, "Add Track", Coalesce::No, cx) {
            return None;
        }
        self.select_track(index, cx);
        Some((id, clip))
    }

    /// Adds a track at the end, named after `base` ("Synth 2" if "Synth" exists).
    pub(crate) fn add_track_with(
        &mut self,
        base: &str,
        instrument: Instrument,
        cx: &mut Context<'_, Self>,
    ) {
        let index = self.project.tracks.len();
        let name = self.free_track_name(base);
        let id = TrackId::new(self.alloc_id());
        let track = Track::instrument(id, name, instrument);
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, "Add Track", Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// Loads factory preset `index` onto the selected track, or adds a track playing it when
    /// `new_track` or none is selected. A track still named automatically ("Synth 2", "Acid 1")
    /// takes the preset's name.
    pub(crate) fn load_preset(
        &mut self,
        index: usize,
        new_track: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let all = justice_core::presets::presets();
        let Some(preset) = all.get(index).cloned() else {
            return;
        };
        let instrument = Instrument::Subtractive(preset.settings);
        // The plain plug-in (Init) names tracks "Synth"; a preset names them after itself.
        let base = if index == 0 { "Synth" } else { preset.name };
        let Some(selected) = self.selected_track.filter(|_| !new_track) else {
            self.add_track_with(base, instrument, cx);
            return;
        };
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(selected) else {
            return;
        };
        if track.kind != TrackKind::Instrument {
            return;
        }
        let current = track.name.clone();
        Arc::make_mut(track).instrument = Some(instrument);
        if is_automatic_name(&current) {
            let taken = |name: &str| self.project.tracks.iter().any(|t| t.name == name);
            if let Some(name) = (1..)
                .map(|n| format!("{base} {n}"))
                .find(|name| *name == current || !taken(name))
            {
                Arc::make_mut(track).name = name;
            }
        }
        self.set_tracks(after, "Load Preset", Coalesce::No, cx);
    }

    /// The factory preset the selected track's instrument matches exactly, if any.
    pub(crate) fn selected_preset(&self) -> Option<usize> {
        let track = self.project.tracks.get(self.selected_track?)?;
        let Some(Instrument::Subtractive(settings)) = &track.instrument else {
            return None;
        };
        justice_core::presets::presets()
            .iter()
            .position(|preset| preset.settings == *settings)
    }

    /// Deletes the selected track.
    pub(crate) fn delete_selected_track(&mut self, cx: &mut Context<'_, Self>) {
        let Some(index) = self.selected_track else {
            return;
        };
        if self.also_selected.is_empty() {
            self.delete_track(index, cx);
            return;
        }
        // Several tracks: all go in one undo step.
        let mut doomed: Vec<TrackId> = self.also_selected.iter().copied().collect();
        if let Some(track) = self.project.tracks.get(index) {
            doomed.push(track.id);
        }
        let mut after = self.project.tracks.clone();
        for id in &doomed {
            after = arrange::remove_track(&after, *id);
        }
        let left = after.len();
        if self.set_tracks(after, "Delete Tracks", Coalesce::No, cx) {
            self.also_selected = Arc::default();
            if left > 0 {
                self.select_track(index.min(left - 1), cx);
            } else {
                self.selected_track = None;
            }
        }
    }

    /// Shift+click on a header: adds the track to the selection (it becomes the one Devices
    /// shows), or takes it out when it was in.
    pub(crate) fn toggle_track_selection(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(id) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        let mut also = (*self.also_selected).clone();
        match self.selected_track {
            None => {
                self.select_track(index, cx);
                return;
            }
            Some(current) if current == index => {
                // Deselecting the main one: another selected track takes its place.
                let Some(next) = also.pop_first() else {
                    return;
                };
                if let Some(next) = self.project.tracks.iter().position(|t| t.id == next) {
                    self.selected_track = Some(next);
                }
            }
            Some(_) if also.remove(&id) => {}
            Some(current) => {
                if let Some(track) = self.project.tracks.get(current) {
                    also.insert(track.id);
                }
                self.selected_track = Some(index);
            }
        }
        self.also_selected = Arc::new(also);
        self.hosted.invalidate();
        cx.notify();
    }

    /// Deletes a track (one undo step); the track now in its place is selected.
    pub(crate) fn delete_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        let after = arrange::remove_track(&self.project.tracks, track);
        let left = after.len();
        if self.set_tracks(after, "Delete Track", Coalesce::No, cx) && left > 0 {
            self.select_track(index.min(left - 1), cx);
        }
    }

    /// Esc: clears the note selection if the piano roll has one, else the clip selection.
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<'_, Self>) {
        if self.menu.take().is_some() {
            // Escape closes an open menu first.
        } else if self.midi.learning.take().is_some() {
            self.notify_user("MIDI Learn cancelled.", cx);
        } else if self.has_selected_notes() {
            self.piano.selection = Arc::default();
        } else {
            self.clips.selection = Arc::default();
        }
        cx.notify();
    }
}

/// `name`, or "name 2", "name 3"… if a track in `tracks` already has it.
pub(crate) fn unique_track_name_in(tracks: &[Arc<Track>], name: &str) -> String {
    let taken = |candidate: &str| tracks.iter().any(|t| t.name == candidate);
    std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{name} {n}")))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_owned())
}
