//! Editing the arrangement: tracks and clips.
//!
//! - click a clip: select it (Shift adds or removes); drag it: move the selection in time and
//!   across tracks, snapped to the grid (Alt for free); hold Shift while dragging to duplicate
//! - drag a clip's right end: resize the selection
//! - double-click an empty lane: a two-bar clip ([`new_clip_length`]), opened in the piano roll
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
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::{collections::BTreeSet, sync::Arc};

/// Whether a track name was given automatically ("Synth 2", "Drums 1", "Acid 3"), so
/// loading something else may rename the track; a name the user chose is kept.
pub(crate) fn is_automatic_name(name: &str, own: &crate::user_presets::UserPresets) -> bool {
    name.rsplit_once(' ').is_some_and(|(base, n)| {
        n.parse::<u32>().is_ok()
            && (base == "Synth"
                || base == "Track"
                || base == "Drums"
                || base == "Piano"
                || base == "Sampler"
                || justice_core::presets::presets()
                    .iter()
                    .any(|preset| preset.name == base)
                || own.all().iter().any(|preset| preset.name == base))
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

/// Where a clip's start can be grabbed: from its left edge a little inside it (never more
/// than a third of the clip, so its end stays reachable).
pub(crate) fn start_zone(x0: f32, x1: f32) -> (f32, f32) {
    (x0 - 1.0, x0 + EDGE_INSIDE.min((x1 - x0) / 3.0))
}

/// The clip on `lane` whose start `x` grabs, if any.
pub(crate) fn clip_start_at(
    tracks: &[Arc<justice_core::Track>],
    lane: usize,
    x: f32,
    timeline: &crate::timeline::Timeline,
) -> Option<ClipId> {
    tracks.get(lane)?.clips.iter().find_map(|clip| {
        let x0 = timeline.tick_to_x(clip.start_tick() as f64);
        let x1 = timeline.tick_to_x(clip.end_tick() as f64);
        let (from, to) = start_zone(x0, x1);
        (from..=to).contains(&x).then(|| clip.id())
    })
}

/// Where an audio clip's fade handles are, as x on the timeline: the fade-in's after its
/// start, the fade-out's before its end, each at least a few pixels in. `None` on a clip too
/// narrow for them: none show there, so none can be grabbed.
pub(crate) fn fade_handles(
    clip: &justice_core::AudioClip,
    timeline: &crate::timeline::Timeline,
    map: &justice_core::TempoMap,
) -> Option<(f32, f32)> {
    let x0 = timeline.tick_to_x(clip.start_tick as f64);
    let x1 = timeline.tick_to_x((clip.start_tick + clip.length_ticks) as f64);
    if x1 - x0 < HANDLES_FROM {
        return None;
    }
    let (fade_in, fade_out) = fade_ends(clip, map);
    let (fade_in, fade_out) = (timeline.tick_to_x(fade_in), timeline.tick_to_x(fade_out));
    Some((
        fade_in.clamp(x0 + FADE_INSET, x1),
        fade_out.clamp(x0, x1 - FADE_INSET),
    ))
}

/// Where an audio clip's fades end, in ticks: its fades are in milliseconds, so through the
/// tempo at its edges.
pub(crate) fn fade_ends(
    clip: &justice_core::AudioClip,
    map: &justice_core::TempoMap,
) -> (f64, f64) {
    let (start, end) = (
        clip.start_tick as f64,
        (clip.start_tick + clip.length_ticks) as f64,
    );
    (
        map.advance(start, f64::from(clip.fade_in_ms) / 1_000.0),
        map.advance(end, -f64::from(clip.fade_out_ms) / 1_000.0),
    )
}

/// The narrowest clip, in pixels, that has fade handles.
const HANDLES_FROM: f32 = 12.0;
/// How far in from the clip's edges a fade handle sits when its fade is off.
pub(crate) const FADE_INSET: f32 = 5.0;
/// How tall a clip's title strip is; drawing and hit-testing both measure from it.
pub(crate) const CLIP_TITLE: f32 = 15.0;
/// Below the clip's top, where the fade handles sit (just under its title strip).
pub(crate) const FADE_HANDLE_Y: f32 = CLIP_TITLE + 5.0;

/// The fade handles of the audio clip under the pointer, as the overlay draws them: x of
/// each from the timeline's left (`None` where it is not shown), their y from its top, the
/// colour, and the handle the pointer is on (true: the fade-in).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FadeRings {
    pub fade_in: Option<f32>,
    pub fade_out: Option<f32>,
    pub y: f32,
    pub color: gpui::Rgba,
    pub on: Option<bool>,
}

/// Handles closer than this would touch: only the nearer one to the pointer shows.
const RINGS_APART: f32 = 12.0;

/// Which of a clip's two handles show, given where they are and the one the pointer is on.
fn shown_rings(fade_in: f32, fade_out: f32, on: Option<bool>) -> (Option<f32>, Option<f32>) {
    if fade_out - fade_in >= RINGS_APART {
        return (Some(fade_in), Some(fade_out));
    }
    match on {
        Some(true) => (Some(fade_in), None),
        Some(false) => (None, Some(fade_out)),
        None => (None, None),
    }
}

/// A small ring at each shown handle, faint; solid on the one the pointer is on (or that is
/// being dragged).
pub(crate) fn paint_fade_rings(
    window: &mut gpui::Window,
    origin: gpui::Point<gpui::Pixels>,
    rings: &FadeRings,
) {
    use gpui::{Bounds, point, px, size};
    for (x, fade_in) in [(rings.fade_in, true), (rings.fade_out, false)] {
        let Some(x) = x else { continue };
        let centre = point(origin.x + px(x), origin.y + px(rings.y));
        if rings.on == Some(fade_in) {
            window.paint_quad(
                gpui::fill(
                    Bounds::new(centre - point(px(4.5), px(4.5)), size(px(9.0), px(9.0))),
                    rings.color,
                )
                .corner_radii(px(4.5)),
            );
        } else {
            window.paint_quad(gpui::quad(
                Bounds::new(centre - point(px(4.0), px(4.0)), size(px(8.0), px(8.0))),
                px(4.0),
                gpui::transparent_black(),
                px(1.5),
                gpui::Rgba {
                    a: 0.45,
                    ..rings.color
                },
                gpui::BorderStyle::default(),
            ));
        }
    }
}

/// The audio clip on `lane` whose fade handle `(x, y)` takes, and which (true: the fade-in);
/// `y` is from the lane's top.
pub(crate) fn fade_handle_at(
    tracks: &[Arc<justice_core::Track>],
    lane: usize,
    x: f32,
    y: f32,
    timeline: &crate::timeline::Timeline,
    map: &justice_core::TempoMap,
) -> Option<(ClipId, bool)> {
    if (y - FADE_HANDLE_Y).abs() > 7.0 {
        return None;
    }
    tracks.get(lane)?.clips.iter().find_map(|clip| {
        let justice_core::Clip::Audio(audio) = clip else {
            return None;
        };
        let (fade_in, fade_out) = fade_handles(audio, timeline, map)?;
        if (x - fade_in).abs() <= 5.0 {
            Some((audio.id, true))
        } else if (x - fade_out).abs() <= 5.0 {
            Some((audio.id, false))
        } else {
            None
        }
    })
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
    /// Ctrl on a clip's end: the content stretches with it.
    Stretch,
    /// A clip's start: moves it, the end staying; the content keeps its place in the song.
    TrimStart,
}

/// Arrangement editing state kept by the workspace.
#[derive(Default)]
pub(crate) struct ClipEdit {
    pub selection: Arc<BTreeSet<ClipId>>,
    /// Audio clips are being glued in the background ([`crate::audio_glue`]).
    pub gluing: bool,
    /// The tracks when the current gesture started; each pointer move recomputes from them.
    pub base: Option<Vec<Arc<Track>>>,
    /// Set once a drag duplicates (Shift): the selection then holds the copies.
    pub copying: bool,
    /// Where the clip menu was opened, on the grid: "Split here" cuts there.
    pub menu_tick: u64,
    /// The take whose strip was right-clicked, for the clip menu.
    pub menu_take: Option<usize>,
    /// A Shift-click on a selected clip: deselect it on release, unless it was dragged.
    pub deselect_on_release: Option<ClipId>,
    /// A press on one of several selected clips: select it alone on release, unless it was
    /// dragged.
    pub select_only_on_release: Option<ClipId>,
    /// The clips selected when a Shift+drag box began: the box adds to them.
    pub box_base: Arc<BTreeSet<ClipId>>,
    /// The last press was in the arrangement, not the piano roll: Ctrl+D and Delete act on
    /// the clips.
    pub focused: bool,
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
pub(crate) fn y_level(y: f32, top: f32, bottom: f32) -> f32 {
    let (floor, ceiling) = (
        justice_core::GAIN_POINT_FLOOR_DB,
        justice_core::GAIN_POINT_CEILING_DB,
    );
    let (top, bottom) = (top + 3.0, bottom - 1.0);
    let fraction = ((bottom - y) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
    floor + fraction * (ceiling - floor)
}

/// Where a clip drawn from the grid line `start` to `tick` lies, either way from the press:
/// whole steps, at least one, and not over the clips beside it. `drawn` is the clip itself.
fn drawn_span(
    track: &Track,
    drawn: Option<ClipId>,
    start: u64,
    tick: u64,
    step: u64,
) -> Option<(u64, u64)> {
    let others = || track.clips.iter().filter(|other| Some(other.id()) != drawn);
    let next = others()
        .map(Clip::start_tick)
        .filter(|&other| other > start)
        .min()
        .unwrap_or(u64::MAX);
    let previous = others()
        .filter(|other| other.start_tick() <= start)
        .map(Clip::end_tick)
        .max()
        .unwrap_or(0);
    let from = start.min(tick / step * step).max(previous);
    let end = (tick.div_ceil(step) * step).max(start + step).min(next);
    (from < end).then_some((from, end))
}

/// The tracks after M or S (`solo`) set to `on` on `track`: on every selected track (the
/// main one and `also`) when `track` is one of several selected; `None` otherwise, for the
/// caller to set it on `track` alone.
fn flag_on_selection(
    tracks: &[Arc<Track>],
    main: Option<TrackId>,
    also: &std::collections::BTreeSet<TrackId>,
    track: TrackId,
    solo: bool,
    on: bool,
) -> Option<Vec<Arc<Track>>> {
    let chosen = |id: TrackId| Some(id) == main || also.contains(&id);
    if also.is_empty() || !chosen(track) {
        return None;
    }
    let mut after = tracks.to_vec();
    for entry in &mut after {
        if chosen(entry.id) {
            let entry = Arc::make_mut(entry);
            if solo {
                entry.solo = on;
            } else {
                entry.mute = on;
            }
        }
    }
    Some(after)
}

/// Where the track at `selected` in `before` is in `after`; when it is gone, the nearest one
/// above it that is still there, else the first.
fn still_selected(before: &[Arc<Track>], after: &[Arc<Track>], selected: usize) -> Option<usize> {
    before
        .iter()
        .take(selected + 1)
        .rev()
        .find_map(|old| after.iter().position(|track| track.id == old.id))
        .or((!after.is_empty()).then_some(0))
}

/// How long a new clip is, wherever it is made (a double-click in a lane, New Clip, New
/// Pattern): two bars from `start`, cut where the next clip on its track begins.
pub(crate) fn new_clip_length(map: &justice_core::TempoMap, start: u64, next: Option<u64>) -> u64 {
    let two = map.bars_from(start, 2);
    next.map_or(two, |next| next.saturating_sub(start).min(two))
}

/// `tracks` with a new instrument track, without clips, after the last track that is not a
/// return, and its place.
fn with_new_track(
    tracks: &[Arc<Track>],
    id: TrackId,
    name: String,
    instrument: Instrument,
) -> (Vec<Arc<Track>>, usize) {
    let index = arrange::first_return(tracks);
    let track = Track::instrument(id, name, instrument);
    (arrange::insert_track(tracks, index, track), index)
}

impl Workspace {
    /// After an undo or redo changed the tracks from `before`: tracks it brought back are
    /// selected, else the same ones as before, not whichever moved into their places.
    pub(crate) fn keep_selected_track(&mut self, before: &[Arc<Track>]) {
        let after = &self.project.tracks;
        // Tracks that came back (an undone Delete Track, a redone Duplicate) are selected.
        let back: Vec<usize> = (0..after.len())
            .filter(|index| !before.iter().any(|track| track.id == after[*index].id))
            .collect();
        if let Some((first, rest)) = back.split_first() {
            self.selected_track = Some(*first);
            self.also_selected = Arc::new(rest.iter().map(|index| after[*index].id).collect());
            self.leave_range();
            self.selected_to_play = false;
            return;
        }
        self.selected_track = self
            .selected_track
            .and_then(|index| still_selected(before, after, index));
        if !self.also_selected.is_empty() {
            let main = self.selected_track.map(|index| after[index].id);
            let also = after
                .iter()
                .map(|track| track.id)
                .filter(|id| self.also_selected.contains(id) && Some(*id) != main)
                .collect();
            self.also_selected = Arc::new(also);
        }
    }

    /// Selects the track whose volume, pan or send is pressed, as a press elsewhere on its
    /// strip does; a selection it is part of stays.
    pub(crate) fn select_track_of(
        &mut self,
        param: justice_core::Param,
        cx: &mut Context<'_, Self>,
    ) {
        use justice_core::Param;
        let (Param::TrackVolume(id) | Param::TrackPan(id) | Param::Send(id, ..)) = param else {
            return;
        };
        let Some(index) = self.project.tracks.iter().position(|track| track.id == id) else {
            return;
        };
        if self.selected_track != Some(index) && !self.also_selected.contains(&id) {
            self.select_track(index, cx);
        }
    }

    /// Commits a new track list; false if nothing changed.
    pub(crate) fn set_tracks(
        &mut self,
        mut after: Vec<Arc<Track>>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        // Members stay under their group and returns after the others, whatever was moved.
        justice_core::groups::gather(&mut after);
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
        let edit = Edit::SetTracks {
            label,
            before,
            after,
        };
        let allowed = crate::freezing::blocked(&self.project, &edit).is_none();
        // It says why when it is not.
        self.commit(edit, coalesce, cx);
        allowed
    }

    pub(crate) fn alloc_id(&mut self) -> u64 {
        Arc::make_mut(&mut self.project).alloc_id()
    }

    /// The lane under a y in timeline pixels (below the ruler), clamped to the tracks.
    pub(crate) fn lane_at(&self, y: Pixels) -> usize {
        let rows = self.rows();
        let y = (f32::from(y) - rows.top).max(0.0);
        // Between the last track and the returns, or under them all: the nearest above.
        let lane = rows.at(y).unwrap_or(if y >= rows.foot_top() {
            rows.count()
        } else {
            rows.tracks.saturating_sub(1)
        });
        lane.min(self.project.tracks.len().saturating_sub(1))
    }

    /// The track whose lane is under a window y, or `None` on the ruler or below the tracks.
    pub(crate) fn lane_under(&self, y: Pixels) -> Option<usize> {
        let bounds = self.timeline_bounds.0.get()?;
        let y = f32::from(y - bounds.origin.y) - self.lanes_top();
        self.rows()
            .at(y)
            .filter(|lane| *lane < self.project.tracks.len())
    }

    /// Snaps a tick to the visible grid unless `free`.
    pub(crate) fn snap_tick(&self, tick: f64, free: bool) -> f64 {
        if free == self.snap {
            return tick.max(0.0);
        }
        crate::grid::snap(
            tick,
            self.arrangement_grid,
            &self.timeline,
            self.transport.map(),
            12.0,
        )
        .max(0.0)
    }

    /// The arrangement's grid step, in the bars where the view begins: a length, such as the
    /// shortest a clip is drawn or trimmed to.
    pub(crate) fn grid_step(&self) -> u64 {
        let map = self.transport.map();
        let at = self.timeline.scroll_tick.max(0.0) as u64;
        crate::grid::snap_step(
            self.arrangement_grid,
            &self.timeline,
            map.beat_length_at(at).max(1),
            map.bar_length_at(at).max(1),
            12.0,
        )
    }

    /// Frames of a file per tick at the project's rate and tempo.
    pub(crate) fn clip_time(&self, audio: &justice_core::AudioClip) -> justice_core::ClipTime {
        audio.clip_time(&justice_core::Timing::of(&self.project))
    }

    /// Splits the selected clips at the playhead; with none selected, the selected track's
    /// clips there.
    pub(crate) fn split_clips_at_playhead(&mut self, cx: &mut Context<'_, Self>) {
        let at = self.transport.position().max(0.0).round() as u64;
        let mut selection = (*self.clips.selection).clone();
        if selection.is_empty()
            && let Some(track) = self.selected_track.and_then(|i| self.project.tracks.get(i))
        {
            selection = track.clips.iter().map(Clip::id).collect();
        }
        if !self.split_clips(&selection, at, cx) {
            self.notify_user(tr("No clip to split at the playhead."), cx);
        }
    }

    /// Whether the selection holds audio clips, and whether all of them play backwards.
    pub(crate) fn selected_audio_reversed(&self) -> (bool, bool) {
        let mut audio = self
            .project
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .filter(|clip| self.clips.selection.contains(&clip.id()))
            .filter_map(|clip| match clip {
                Clip::Audio(audio) => Some(audio.reversed),
                Clip::Midi(_) => None,
            })
            .peekable();
        let any = audio.peek().is_some();
        (any, audio.all(|reversed| reversed))
    }

    /// Turns the selected audio clips around where they are: all backwards when any plays
    /// forwards, else all forwards again. One undo step.
    pub(crate) fn reverse_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        let (any, all) = self.selected_audio_reversed();
        if !any {
            return;
        }
        let time = justice_core::Timing::of(&self.project);
        let selection = Arc::clone(&self.clips.selection);
        let mut after = self.project.tracks.clone();
        for track in &mut after {
            if track.frozen.is_some()
                || !track
                    .clips
                    .iter()
                    .any(|clip| selection.contains(&clip.id()))
            {
                continue;
            }
            for clip in &mut Arc::make_mut(track).clips {
                if let Clip::Audio(audio) = clip
                    && selection.contains(&audio.id)
                {
                    audio.set_reversed(!all, &time);
                }
            }
        }
        self.set_tracks(after, msg("Reverse Clips"), Coalesce::No, cx);
    }

    /// Glues the selected clips of one track into one clip, as one undo step: MIDI clips at
    /// once, audio clips recorded in the background ([`crate::audio_glue`]); undo splits them
    /// again. Says why when they can't be glued.
    pub(crate) fn glue_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        use justice_core::arrange::glue::{GlueError, glue_midi};
        // Audio clips of one track, two or more: recorded into one.
        let selection = Arc::clone(&self.clips.selection);
        let holders: Vec<usize> = (0..self.project.tracks.len())
            .filter(|&index| {
                self.project.tracks[index]
                    .clips
                    .iter()
                    .any(|clip| selection.contains(&clip.id()))
            })
            .collect();
        if let [index] = holders[..] {
            let chosen: Vec<&Clip> = self.project.tracks[index]
                .clips
                .iter()
                .filter(|clip| selection.contains(&clip.id()))
                .collect();
            if chosen.len() >= 2 && chosen.iter().all(|clip| matches!(clip, Clip::Audio(_))) {
                let ids = chosen.iter().map(|clip| clip.id()).collect();
                self.glue_audio_clips(index, ids, cx);
                return;
            }
        }
        match glue_midi(&self.project.tracks, &self.clips.selection) {
            Ok((after, id)) => {
                self.clips.selection = Arc::new(BTreeSet::from([id]));
                self.set_tracks(after, msg("Glue Clips"), Coalesce::No, cx);
            }
            Err(error) => {
                let why = match error {
                    GlueError::TooFew => tr("Select two or more clips on one track to glue."),
                    GlueError::Mixed => {
                        tr("Glue works on clips of one track, all MIDI or all audio.")
                    }
                    GlueError::SwingDiffers => {
                        tr("These clips swing differently, so one clip can't play them both.")
                    }
                };
                self.notify_user(why, cx);
            }
        }
    }

    /// Splits `selection`'s clips that `at` falls inside, as one undo step; the second
    /// parts join the selection. False if none did.
    pub(crate) fn split_clips(
        &mut self,
        selection: &BTreeSet<ClipId>,
        at: u64,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let mut next = self.project.next_id;
        let (after, made) = arrange::split_clips(
            &self.project.tracks,
            selection,
            at,
            || {
                let id = next;
                next += 1;
                id
            },
            &justice_core::Timing::of(&self.project),
        );
        if made.is_empty() {
            return false;
        }
        Arc::make_mut(&mut self.project).next_id = next;
        let mut selected = (*self.clips.selection).clone();
        selected.extend(made);
        self.clips.selection = Arc::new(selected);
        self.set_tracks(after, msg("Split Clips"), Coalesce::No, cx);
        true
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
        self.set_volume_line(id, 0.0, Vec::new(), msg("Reset Volume"), cx);
    }

    /// Follows the pointer for [`FadeRings`]: the audio clip it is over in the lanes and the
    /// handle it is on. A fade being dragged keeps its handle solid wherever the pointer goes.
    pub(crate) fn track_fade_hover(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        let hover = if let Some(Drag::ClipFade { clip, fade_in, .. }) = self.drag {
            Some((clip, Some(fade_in)))
        } else if self.drag.is_some() {
            None
        } else {
            self.audio_clip_under(position)
        };
        if hover != self.fade_hover {
            self.fade_hover = hover;
            cx.notify();
        }
    }

    fn audio_clip_under(
        &self,
        position: gpui::Point<gpui::Pixels>,
    ) -> Option<(ClipId, Option<bool>)> {
        let bounds = self.timeline_bounds.0.get()?;
        if !bounds.contains(&position) {
            return None;
        }
        let lane = self.lane_under(position.y)?;
        let x = f32::from(position.x - bounds.origin.x);
        let y = f32::from(position.y - bounds.origin.y) - self.lanes_top() - self.rows().top(lane);
        let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
        if !(4.0..row - 5.0).contains(&y) {
            return None;
        }
        let map = self.tempo_map();
        let clip = self
            .project
            .tracks
            .get(lane)?
            .clips
            .iter()
            .find_map(|clip| {
                let justice_core::Clip::Audio(audio) = clip else {
                    return None;
                };
                let x0 = self.timeline.tick_to_x(audio.start_tick as f64);
                let x1 = self
                    .timeline
                    .tick_to_x((audio.start_tick + audio.length_ticks) as f64);
                (x0..=x1).contains(&x).then_some(audio.id)
            })?;
        let on = fade_handle_at(&self.project.tracks, lane, x, y, &self.timeline, &map)
            .filter(|(id, _)| *id == clip)
            .map(|(_, fade_in)| fade_in);
        Some((clip, on))
    }

    /// The handles to draw for the clip under the pointer, if any.
    pub(crate) fn fade_rings(&self, t: &crate::theme::Theme) -> Option<FadeRings> {
        let (id, on) = self.fade_hover?;
        let map = self.tempo_map();
        let (lane, track, audio) =
            self.project
                .tracks
                .iter()
                .enumerate()
                .find_map(|(lane, track)| {
                    track.clips.iter().find_map(|clip| match clip {
                        justice_core::Clip::Audio(audio) if audio.id == id => {
                            Some((lane, track, audio))
                        }
                        _ => None,
                    })
                })?;
        let (fade_in, fade_out) = fade_handles(audio, &self.timeline, &map)?;
        let (fade_in, fade_out) = shown_rings(fade_in, fade_out, on);
        Some(FadeRings {
            fade_in,
            fade_out,
            y: self.lanes_top() + self.rows().top(lane) + FADE_HANDLE_Y,
            color: crate::widgets::mix_over(t.on_track(track), t.panel, 0.1),
            on,
        })
    }

    /// A press on a lane: on a clip, select it and start moving or resizing it. Returns false
    /// when there is no clip under the pointer.
    pub(crate) fn press_clip(
        &mut self,
        lane: usize,
        x: f32,
        y_in_lane: f32,
        shift: bool,
        stretch: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let tick = self.timeline.x_to_tick(x).max(0.0);
        // A crossfade's edge: drag it to change the crossfade.
        let timing = justice_core::Timing::of(&self.project);
        if let Some((clip, edge)) = self.project.tracks.get(lane).and_then(|track| {
            crate::crossfades::edge_at(track, x, y_in_lane, &self.timeline, &timing)
        }) {
            let span = crate::crossfades::spans(&self.project.tracks[lane], &timing)
                .into_iter()
                .find(|span| span.after.id == clip)
                .map(|span| (span.start, span.end));
            if let Some((start, end)) = span {
                let fixed = match edge {
                    crate::crossfades::CrossEdge::Start => end,
                    crate::crossfades::CrossEdge::End => start,
                };
                self.clips.selection = Arc::new(BTreeSet::from([clip]));
                self.drag = Some(Drag::Crossfade {
                    clip,
                    edge,
                    fixed,
                    committed: false,
                });
                self.select_track(lane, cx);
                cx.notify();
                return true;
            }
        }
        // An audio clip's fade handle: drag it to set the fade.
        if let Some((clip, fade_in)) = fade_handle_at(
            &self.project.tracks,
            lane,
            x,
            y_in_lane,
            &self.timeline,
            &self.tempo_map(),
        ) {
            self.clips.selection = Arc::new(BTreeSet::from([clip]));
            self.drag = Some(Drag::ClipFade {
                clip,
                fade_in,
                committed: false,
            });
            self.select_track(lane, cx);
            cx.notify();
            return true;
        }
        // A clip's right end, just inside or just past it, resizes it; its start trims it.
        let edge = clip_edge_at(&self.project.tracks, lane, x, &self.timeline);
        let start_edge = edge
            .is_none()
            .then(|| clip_start_at(&self.project.tracks, lane, x, &self.timeline))
            .flatten();
        let clip = match edge.or(start_edge) {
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
        } else if selection.len() > 1 {
            // Kept while the press may still drag them all; a click selects it alone.
            self.clips.select_only_on_release = Some(id);
        }
        self.clips.selection = Arc::new(selection);
        self.clips.focused = true;
        let resize = edge.is_some();
        self.clips.base = Some(self.project.tracks.clone());
        self.clips.copying = false;
        self.drag = Some(Drag::Clips {
            mode: if start_edge.is_some() {
                ClipDrag::TrimStart
            } else if resize && stretch {
                ClipDrag::Stretch
            } else if resize {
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
                    msg("Duplicate Clips")
                } else {
                    msg("Move Clips")
                };
                if !arrange::lanes_take_clips(&base, &self.clips.selection, lanes) {
                    self.notify_user(tr("Return tracks don't play clips."), cx);
                }
                (
                    arrange::move_clips(
                        &base,
                        &self.clips.selection,
                        ticks,
                        lanes,
                        &justice_core::Timing::of(&self.project),
                    ),
                    label,
                )
            }
            ClipDrag::Resize => {
                let target = self.snap_tick(grab_end as f64 + delta, free);
                let ticks = target as i64 - grab_end as i64;
                let min = if free { 1 } else { self.grid_step() };
                (
                    arrange::resize_clips(
                        &base,
                        &self.clips.selection,
                        ticks,
                        min,
                        &justice_core::Timing::of(&self.project),
                    ),
                    msg("Resize Clips"),
                )
            }
            ClipDrag::TrimStart => {
                let target = self.snap_tick(grab_start as f64 + delta, free);
                let ticks = target as i64 - grab_start as i64;
                let min = if free { 1 } else { self.grid_step() };
                (
                    arrange::trim_starts(
                        &base,
                        &self.clips.selection,
                        ticks,
                        min,
                        &justice_core::Timing::of(&self.project),
                    ),
                    msg("Trim Clips"),
                )
            }
            ClipDrag::Stretch => {
                let target = self.snap_tick(grab_end as f64 + delta, free);
                let ticks = target as i64 - grab_end as i64;
                let min = if free { 1 } else { self.grid_step() };
                (
                    arrange::stretch_clips(&base, &self.clips.selection, ticks, min),
                    msg("Stretch Clips"),
                )
            }
        };
        // What the clips now cover is cleared, live: moving on gives it back, since every
        // move starts again from the tracks as they were when the drag began.
        let selection = Arc::clone(&self.clips.selection);
        let mut after = self.clear_under(&after, &selection);
        if mode == ClipDrag::Move {
            let pairs: Vec<_> = selection.iter().map(|&id| (id, id)).collect();
            after = self.carry_automation(&base, after, &pairs, self.clips.copying);
        }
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
        let Some((from, end)) = drawn_span(&track, clip, start, tick, step) else {
            return;
        };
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
                        midi.start_tick = from;
                        midi.length_ticks = end - from;
                    }
                }
                id
            }
            None => {
                let id = ClipId::new(self.alloc_id());
                let new = Clip::Midi(MidiClip {
                    id,
                    name: track.name.clone(),
                    start_tick: from,
                    length_ticks: end - from,
                    notes: Arc::default(),
                    muted: false,
                    swing: justice_core::Swing::default(),
                    controls: Vec::new(),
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
        if self.set_tracks(after, msg("Create Clip"), coalesce, cx) {
            self.clips.selection = Arc::new(BTreeSet::from([id]));
            self.drag = Some(Drag::DrawClip {
                lane,
                start,
                press_x,
                clip: Some(id),
            });
        }
    }

    /// Selects every clip.
    pub(crate) fn select_all_clips(&mut self, cx: &mut Context<'_, Self>) {
        let clips = self.project.tracks.iter().flat_map(|track| &track.clips);
        self.clips.selection = Arc::new(clips.map(Clip::id).collect());
        self.pane = crate::app::Pane::Arrangement;
        cx.notify();
    }

    /// From the start of the first selected clip to the end of the last, in ticks.
    pub(crate) fn selected_clips_range(&self) -> Option<(f64, f64)> {
        let clips = || {
            self.project
                .tracks
                .iter()
                .flat_map(|track| &track.clips)
                .filter(|clip| self.clips.selection.contains(&clip.id()))
        };
        let start = clips().map(Clip::start_tick).min()?;
        let end = clips().map(Clip::end_tick).max()?;
        Some((start as f64, end as f64))
    }

    /// Grows the selection box to the pointer and selects what it touches, on top of the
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
        // Not under the returns, where tracks are out of sight.
        let y = (f32::from(event.position.y - bounds.origin.y) - self.lanes_top())
            .min(self.rows().tracks_view());
        let to = (self.timeline.x_to_tick(x).max(0.0), y + self.track_scroll);
        let (t0, t1) = (from.0.min(to.0), from.0.max(to.0));
        let (y0, y1) = (from.1.min(to.1), from.1.max(to.1));
        let rows = self.rows();
        let mut selection = (*base).clone();
        for (lane, track) in self.project.tracks.iter().enumerate() {
            if lane >= rows.tracks {
                break;
            }
            // Out of sight in a folded group: Delete would take what nobody saw selected.
            if rows.room(lane).is_hidden() {
                continue;
            }
            // Its clips and takes; its automation lanes hold none.
            let top = rows.top(lane) + rows.scroll;
            let bottom = top + rows.room(lane).lanes_from();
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
        // A click (no drag) on a clip of a larger selection selects it alone.
        let alone = self.clips.select_only_on_release.take();
        if let (
            Some(id),
            Drag::Clips {
                mode: ClipDrag::Move,
                committed: false,
                ..
            },
        ) = (alone, drag)
        {
            self.clips.selection = Arc::new(BTreeSet::from([id]));
        }
        self.clips.base = None;
        self.clips.copying = false;
    }

    /// A new MIDI clip on a lane at the bar under `tick` ([`new_clip_length`]), opened in the
    /// piano roll.
    pub(crate) fn create_clip(&mut self, lane: usize, tick: f64, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(lane).cloned() else {
            return;
        };
        // Instrument tracks take patterns, with or without an instrument yet.
        if track.kind != TrackKind::Instrument {
            return;
        }
        let mut start = self.transport.map().bar_floor(tick.max(0.0) as u64);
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
        let length = new_clip_length(self.transport.map(), start, next);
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
            muted: false,
            swing: justice_core::Swing::default(),
            controls: Vec::new(),
        });
        let after = arrange::add_clip(&self.project.tracks, lane, clip);
        if self.set_tracks(after, msg("Create Clip"), Coalesce::No, cx) {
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
                msg("Delete Clip")
            } else {
                msg("Delete Clips")
            },
            Coalesce::No,
            cx,
        ) {
            self.clips.selection = Arc::default();
        }
    }

    /// `after` with the automation under clips gone along with them, unless the user turned
    /// that off (`justice_core::carry`).
    pub(crate) fn carry_automation(
        &self,
        base: &[Arc<Track>],
        after: Vec<Arc<Track>>,
        pairs: &[(ClipId, ClipId)],
        copied: bool,
    ) -> Vec<Arc<Track>> {
        if self.app_settings.automation_follows {
            justice_core::carry::carry(base, &after, pairs, copied)
        } else {
            after
        }
    }

    /// `arrange::clear_under` with ids from the project.
    pub(crate) fn clear_under(
        &mut self,
        tracks: &[Arc<Track>],
        winners: &BTreeSet<ClipId>,
    ) -> Vec<Arc<Track>> {
        let mut next = self.project.next_id;
        let after = arrange::clear_under(
            tracks,
            winners,
            || {
                next += 1;
                next - 1
            },
            &justice_core::Timing::of(&self.project),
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
        let (after, pairs) = arrange::duplicate_after(
            &self.project.tracks,
            &self.clips.selection,
            || {
                next += 1;
                next - 1
            },
            &justice_core::Timing::of(&self.project),
        );
        Arc::make_mut(&mut self.project).next_id = next;
        let copies: BTreeSet<ClipId> = pairs.iter().map(|(_, copy)| *copy).collect();
        let after = self.clear_under(&after, &copies);
        let after = self.carry_automation(&self.project.tracks, after, &pairs, true);
        if self.set_tracks(after, msg("Duplicate Clips"), Coalesce::No, cx) {
            // Scrolled just enough to show the copies.
            let span = self
                .project
                .tracks
                .iter()
                .flat_map(|track| &track.clips)
                .filter(|clip| copies.contains(&clip.id()))
                .fold(None, |span: Option<(u64, u64)>, clip| {
                    let (from, to) = (clip.start_tick(), clip.end_tick());
                    Some(span.map_or((from, to), |(a, b)| (a.min(from), b.max(to))))
                });
            if let (Some((from, to)), Some(bounds)) = (span, self.timeline_bounds.0.get()) {
                self.timeline
                    .reveal(from as f64, to as f64, f32::from(bounds.size.width));
            }
            self.clips.selection = Arc::new(copies);
        }
    }

    /// Adds an instrument track at the end (Ctrl+T), selected and ready to play.
    /// Adds an empty instrument track at the end ("Track 2"): no devices until an
    /// instrument is loaded from the browser, but it takes patterns already.
    pub(crate) fn add_track(&mut self, cx: &mut Context<'_, Self>) {
        let index = arrange::first_return(&self.project.tracks);
        let name = self.free_track_name("Track");
        let track = Track::new(TrackId::new(self.alloc_id()), name, TrackKind::Instrument);
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, msg("Add Track"), Coalesce::No, cx) {
            self.select_track(index, cx);
        }
    }

    /// Adds an empty audio track after the others, to record on.
    pub(crate) fn add_audio_track(&mut self, cx: &mut Context<'_, Self>) {
        let index = arrange::first_return(&self.project.tracks);
        let name = self.free_track_name("Audio");
        let track = Track::new(TrackId::new(self.alloc_id()), name, TrackKind::Audio);
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, msg("Add Audio Track"), Coalesce::No, cx) {
            self.select_track(index, cx);
        }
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

    /// Adds a track at the end, named after `base` ("Synth 2" if "Synth" exists), with no
    /// clips. False if nothing changed.
    pub(crate) fn add_track_with(
        &mut self,
        base: &str,
        instrument: Instrument,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let name = self.free_track_name(base);
        let id = TrackId::new(self.alloc_id());
        let (after, index) = with_new_track(&self.project.tracks, id, name, instrument);
        let added = self.set_tracks(after, msg("Add Track"), Coalesce::No, cx);
        if added {
            self.select_track(index, cx);
            // The sequencer would go on showing another track's steps.
            if self.panels.is_visible(crate::panels::PanelId::Sequencer) {
                self.panels.show(crate::panels::PanelId::Devices);
            }
        }
        added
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
        // The plain plug-in (Init) names tracks "Synth"; a preset names them after itself.
        let base = if index == 0 { "Synth" } else { preset.name };
        self.load_sound(base, preset.settings, new_track, cx);
    }

    /// Loads one of the user's presets onto the selected track.
    pub(crate) fn load_own_preset(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some(preset) = self.user_presets.all().get(index).cloned() {
            self.load_sound(&preset.name, preset.settings, false, cx);
        }
    }

    fn load_sound(
        &mut self,
        base: &str,
        settings: justice_core::SubtractiveSettings,
        new_track: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let instrument = Instrument::Subtractive(settings);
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
        if is_automatic_name(&current, &self.user_presets) {
            let taken = |name: &str| self.project.tracks.iter().any(|t| t.name == name);
            if let Some(name) = (1..)
                .map(|n| format!("{base} {n}"))
                .find(|name| *name == current || !taken(name))
            {
                Arc::make_mut(track).name = name;
            }
        }
        self.set_tracks(after, msg("Load Preset"), Coalesce::No, cx);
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
        if self.set_tracks(after, msg("Delete Tracks"), Coalesce::No, cx) {
            self.also_selected = Arc::default();
            let count = doomed.len();
            self.notify_user(
                tr_plural!(
                    "Deleted {n} track. Ctrl+Z brings it back.",
                    "Deleted {n} tracks. Ctrl+Z brings them back.",
                    count
                ),
                cx,
            );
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
        self.leave_range();
        self.selected_to_play = false;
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
        let Some(track) = self.project.tracks.get(index).cloned() else {
            return;
        };
        let after = arrange::remove_track(&self.project.tracks, track.id);
        let left = after.len();
        if self.set_tracks(after, msg("Delete Track"), Coalesce::No, cx) {
            if left > 0 {
                self.select_track(index.min(left - 1), cx);
            }
            let name = &track.name;
            self.notify_user(
                tr_format!(
                    "Deleted the track “{name}”. Ctrl+Z brings it back.",
                    name = name
                ),
                cx,
            );
        }
    }

    /// Moves the selected track, and those Shift-selected with it, one row up or down
    /// (Shift+Up/Down in the arrangement, Shift+scroll over the track names). One undo step
    /// per press; quick presses join it.
    pub(crate) fn move_selected_tracks(&mut self, up: bool, cx: &mut Context<'_, Self>) {
        let Some(index) = self.selected_track else {
            return;
        };
        let Some(main) = self.project.tracks.get(index).map(|track| track.id) else {
            return;
        };
        let mut ids: BTreeSet<TrackId> = self.also_selected.iter().copied().collect();
        ids.insert(main);
        let Some(after) = justice_core::groups::move_tracks(&self.project.tracks, &ids, up) else {
            return;
        };
        let quick = self
            .last_track_move
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(700));
        let coalesce = if quick {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let label = if ids.len() == 1 {
            msg("Move Track")
        } else {
            msg("Move Tracks")
        };
        if self.set_tracks(after, label, coalesce, cx) {
            self.last_track_move = Some(std::time::Instant::now());
            if let Some(index) = self.project.tracks.iter().position(|t| t.id == main) {
                self.selected_track = Some(index);
                self.reveal_track(index);
            }
            cx.notify();
        }
    }

    /// Drops a dragged track, and those selected with it, where track `at` is, or after the
    /// last one. Return tracks stay after the others.
    pub(crate) fn drop_track(
        &mut self,
        dragged: TrackId,
        at: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let chosen = |id: TrackId| {
            self.also_selected.contains(&id)
                || self
                    .selected_track
                    .and_then(|index| self.project.tracks.get(index))
                    .is_some_and(|track| track.id == id)
        };
        let mut ids: BTreeSet<TrackId> = BTreeSet::from([dragged]);
        if chosen(dragged) {
            ids.extend(
                self.project
                    .tracks
                    .iter()
                    .map(|t| t.id)
                    .filter(|&id| chosen(id)),
            );
        }
        let selected = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
            .map(|track| track.id);
        let after = arrange::place_tracks(&self.project.tracks, &ids, at);
        let label = if ids.len() == 1 {
            msg("Move Track")
        } else {
            msg("Move Tracks")
        };
        if self.set_tracks(after, label, Coalesce::No, cx) {
            self.selected_track =
                selected.and_then(|id| self.project.tracks.iter().position(|t| t.id == id));
            cx.notify();
        }
    }

    /// Gives a track, and those selected with it, a palette colour.
    pub(crate) fn set_track_color(&mut self, index: usize, color: u8, cx: &mut Context<'_, Self>) {
        let mut after = self.project.tracks.clone();
        for (at, slot) in after.iter_mut().enumerate() {
            if at == index || self.also_selected.contains(&slot.id) {
                Arc::make_mut(slot).color = Some(color);
            }
        }
        self.set_tracks(after, msg("Track Colour"), Coalesce::No, cx);
    }

    /// Puts the selected tracks into a new group, which is selected (Ctrl+G).
    pub(crate) fn group_selected_tracks(&mut self, cx: &mut Context<'_, Self>) {
        let ids = self.multi_selection().or_else(|| {
            let track = self.project.tracks.get(self.selected_track?)?;
            Some(BTreeSet::from([track.id]))
        });
        let groupable = |ids: &BTreeSet<TrackId>| {
            self.project
                .tracks
                .iter()
                .any(|track| ids.contains(&track.id) && track.kind != TrackKind::Bus)
        };
        let Some(ids) = ids.filter(groupable) else {
            self.notify_user(
                tr("Select the tracks to group first: Shift+click adds one."),
                cx,
            );
            return;
        };
        let name = self.free_track_name("Group");
        let id = TrackId::new(self.alloc_id());
        let mut group = Track::new(id, name, TrackKind::Group);
        // It carries its first member's colour, as they belong together.
        group.color = self
            .project
            .tracks
            .iter()
            .find(|track| ids.contains(&track.id))
            .and_then(|track| track.color);
        let after = justice_core::groups::group_tracks(&self.project.tracks, &ids, group);
        if self.set_tracks(after, msg("Group Tracks"), Coalesce::No, cx)
            && let Some(index) = self.project.tracks.iter().position(|t| t.id == id)
        {
            self.select_track(index, cx);
        }
    }

    /// Makes a track, and those selected with it, play into a group or the master.
    pub(crate) fn set_track_output(
        &mut self,
        track: TrackId,
        to: Option<TrackId>,
        cx: &mut Context<'_, Self>,
    ) {
        let ids = self
            .multi_selection()
            .filter(|ids| ids.contains(&track))
            .unwrap_or_else(|| BTreeSet::from([track]));
        let selected = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
            .map(|track| track.id);
        let after = justice_core::groups::set_output(&self.project.tracks, &ids, to);
        if self.set_tracks(after, msg("Set Output"), Coalesce::No, cx) {
            self.selected_track =
                selected.and_then(|id| self.project.tracks.iter().position(|t| t.id == id));
            cx.notify();
        }
    }

    /// The selected tracks when several are (the main one and the Shift-selected ones);
    /// `None` for one or none.
    pub(crate) fn multi_selection(&self) -> Option<BTreeSet<TrackId>> {
        if self.also_selected.is_empty() {
            return None;
        }
        let mut ids = (*self.also_selected).clone();
        if let Some(track) = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
        {
            ids.insert(track.id);
        }
        Some(ids)
    }

    /// Shift+Left/Right in the mixer: grows the selection by the next strip that way, or
    /// shrinks it when that strip is already selected (as a text selection does).
    pub(crate) fn extend_track_selection(&mut self, right: bool, cx: &mut Context<'_, Self>) {
        let Some(current) = self.selected_track else {
            if !self.project.tracks.is_empty() {
                self.select_track(0, cx);
            }
            return;
        };
        // By the strips as the mixer shows them: a group after its members.
        let strips = justice_core::groups::mixer_order(&self.project.tracks);
        let Some(place) = strips.iter().position(|&at| at == current) else {
            return;
        };
        let next = if right {
            strips.get(place + 1)
        } else {
            place.checked_sub(1).and_then(|place| strips.get(place))
        };
        let Some(&next) = next else {
            return;
        };
        let (Some(here), Some(there)) = (
            self.project.tracks.get(current).map(|track| track.id),
            self.project.tracks.get(next).map(|track| track.id),
        ) else {
            return;
        };
        let mut also = (*self.also_selected).clone();
        if also.remove(&there) {
            // Shrinking back: the strip being left drops out.
        } else {
            also.insert(here);
        }
        self.also_selected = Arc::new(also);
        self.selected_track = Some(next);
        self.reveal_track(next);
        self.hosted.invalidate();
        cx.notify();
    }

    /// A fader moved on one of several selected tracks: every selected track's volume moves
    /// by the same `delta_db` (each within its range). The tracks to commit, or `None` when
    /// `track` is not part of a selection of several.
    pub(crate) fn group_volume(&self, track: TrackId, delta_db: f64) -> Option<Vec<Arc<Track>>> {
        let chosen = self.multi_selection()?;
        if !chosen.contains(&track) {
            return None;
        }
        let spec = justice_core::Param::TrackVolume(track).spec();
        let mut after = self.project.tracks.clone();
        for entry in &mut after {
            if chosen.contains(&entry.id) {
                let entry = Arc::make_mut(entry);
                let value = (f64::from(entry.volume_db) + delta_db).clamp(spec.min, spec.max);
                entry.volume_db = spec.quantize(value) as f32;
            }
        }
        Some(after)
    }

    /// M or S on one of several selected tracks: sets mute (or solo, `solo`) to `on` on all
    /// of them, as one undo step. False (nothing done) when `track` is not part of a
    /// selection of several.
    pub(crate) fn set_flag_on_selection(
        &mut self,
        track: TrackId,
        solo: bool,
        on: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let main = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
            .map(|track| track.id);
        let Some(after) = flag_on_selection(
            &self.project.tracks,
            main,
            &self.also_selected,
            track,
            solo,
            on,
        ) else {
            return false;
        };
        let label = match (solo, on) {
            (false, true) => msg("Mute Tracks"),
            (false, false) => msg("Unmute Tracks"),
            (true, true) => msg("Solo Tracks"),
            (true, false) => msg("Unsolo Tracks"),
        };
        self.set_tracks(after, label, Coalesce::No, cx);
        true
    }

    /// Duplicates the selected track, and those Shift-selected with it, as one undo step.
    pub(crate) fn duplicate_selected_tracks(&mut self, cx: &mut Context<'_, Self>) {
        let Some(index) = self.selected_track else {
            return;
        };
        let mut indices: Vec<usize> = self
            .project
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, track)| *i == index || self.also_selected.contains(&track.id))
            .map(|(i, _)| i)
            .collect();
        indices.dedup();
        self.duplicate_tracks(&indices, cx);
    }

    /// Copies the tracks at `indices`, each just after itself, with their clips, devices
    /// (plugins with their current sound), automation and mixer settings; names them "Bass 2"
    /// and so on. One undo step; selects the copies.
    pub(crate) fn duplicate_tracks(&mut self, indices: &[usize], cx: &mut Context<'_, Self>) {
        // A group is copied with its members.
        let indices: Vec<usize> = (0..self.project.tracks.len())
            .filter(|at| {
                let track = &self.project.tracks[*at];
                indices.contains(at)
                    || indices
                        .iter()
                        .filter_map(|&i| self.project.tracks.get(i))
                        .any(|group| {
                            justice_core::groups::is_inside(&self.project, track, group.id)
                        })
            })
            .collect();
        let mut sources: Vec<Track> = indices
            .iter()
            .filter_map(|&i| {
                self.project
                    .tracks
                    .get(i)
                    .map(|track| track.as_ref().clone())
            })
            .collect();
        if sources.is_empty() {
            return;
        }
        // Running plugins: the copy starts from how they sound now, not from the last save.
        for track in &mut sources {
            if let Some(Instrument::Plugin(device)) = &mut track.instrument
                && let Some(state) = self.hosted.host.state((track.id, None))
            {
                device.state = Some(state);
            }
            for effect in &mut track.effects {
                if let justice_core::EffectKind::Plugin(device) = &mut effect.kind
                    && let Some(state) = self.hosted.host.state((track.id, Some(effect.id)))
                {
                    device.state = Some(state);
                }
            }
        }
        let mut after = self.project.tracks.clone();
        let mut names: Vec<String> = after.iter().map(|track| track.name.clone()).collect();
        let mut copies = Vec::new();
        let mut copied = std::collections::HashMap::new();
        for source in sources {
            let name = copy_name(&source.name, &names);
            names.push(name.clone());
            let mut copy = arrange::duplicate_track(&source, name, || {
                Arc::make_mut(&mut self.project).alloc_id()
            });
            copied.insert(source.id, copy.id);
            // A copied group's copied members are in the copy.
            if let Some(group) = copy.output.and_then(|group| copied.get(&group)) {
                copy.output = Some(*group);
            }
            let at = after
                .iter()
                .position(|track| track.id == source.id)
                .map_or(after.len(), |i| i + 1);
            copies.push(copy.id);
            after = arrange::insert_track(&after, at, copy);
        }
        let label = if copies.len() == 1 {
            msg("Duplicate Track")
        } else {
            msg("Duplicate Tracks")
        };
        if !self.set_tracks(after, label, Coalesce::No, cx) {
            return;
        }
        let position = |id: TrackId| self.project.tracks.iter().position(|t| t.id == id);
        if let Some(first) = copies.first().copied().and_then(position) {
            self.select_track(first, cx);
            self.also_selected = Arc::new(copies[1..].iter().copied().collect());
        }
        cx.notify();
    }

    /// Esc: drops the time range, unless the piano roll has the keys and notes are selected;
    /// then the note selection, then the clip selection. A range that loops stays as the loop.
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<'_, Self>) {
        if self.close_submenu(cx) {
            // Escape closes an open submenu first, then its menu.
        } else if self.menu.take().is_some() {
            // Escape closes an open menu first.
        } else if self.midi.learning.take().is_some() {
            self.notify_user(tr("MIDI Learn cancelled."), cx);
        } else if self.range_active
            && self.selection.is_some()
            && !(self.notes_have_keys() && self.has_selected_notes())
        {
            self.leave_range();
        } else if self.has_selected_notes() {
            self.piano.selection = Arc::default();
        } else if !self.clips.selection.is_empty() {
            self.clips.selection = Arc::default();
        } else if !self.looping {
            // Then the time range, unless it is the loop.
            self.set_selection(None);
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

impl Workspace {
    /// Follows a fade handle: the fade reaches from the clip's edge to the pointer, never
    /// into the other fade.
    pub(crate) fn drag_clip_fade(
        &mut self,
        clip: ClipId,
        fade_in: bool,
        committed: bool,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let tick = self.timeline.x_to_tick(x).max(0.0);
        let map = self.tempo_map();
        let ms =
            |from: f64, to: f64| (map.tick_to_seconds(to) - map.tick_to_seconds(from)) * 1_000.0;
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let label = if fade_in {
            msg("Fade In")
        } else {
            msg("Fade Out")
        };
        let changed = self.edit_audio_clip(clip, label, coalesce, cx, |audio| {
            let (start, end) = (
                audio.start_tick as f64,
                (audio.start_tick + audio.length_ticks) as f64,
            );
            let length_ms = ms(start, end);
            if fade_in {
                let ms = ms(start, tick);
                audio.fade_in_ms =
                    ms.clamp(0.0, (length_ms - f64::from(audio.fade_out_ms)).max(0.0)) as f32;
            } else {
                let ms = ms(tick, end);
                audio.fade_out_ms =
                    ms.clamp(0.0, (length_ms - f64::from(audio.fade_in_ms)).max(0.0)) as f32;
            }
        });
        self.drag = Some(Drag::ClipFade {
            clip,
            fade_in,
            committed: committed || changed,
        });
    }

    /// Sets an audio clip's gain so the loudest moment of the part it plays peaks at
    /// -0.3 dBFS (its volume line's highest point included). Reads the file in the
    /// background.
    pub(crate) fn normalize_clip(&mut self, clip: ClipId, cx: &mut Context<'_, Self>) {
        let Some(audio) = self
            .project
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .find_map(|c| match c {
                justice_core::Clip::Audio(audio) if audio.id == clip => Some(audio.clone()),
                _ => None,
            })
        else {
            return;
        };
        let path = self.resolve_sample(&audio.source);
        let rate = self.project.sample_rate.get();
        let frames = (self.clip_time(&audio).frame_at(audio.length_ticks as f64)
            / audio.source_stretch()) as usize;
        let task = cx.background_executor().spawn(async move {
            let buffer = justice_engine::load_sample(&path, rate).ok()?;
            // The part it plays: backwards, the frames up to its start frame.
            let from = if audio.reversed {
                (audio.offset_frames as usize + 1).saturating_sub(frames)
            } else {
                audio.offset_frames as usize
            };
            let to = if audio.reversed {
                (audio.offset_frames as usize + 1).min(buffer.len())
            } else {
                (from + frames).min(buffer.len())
            };
            let peak = (from..to)
                .map(|frame| {
                    let (l, r) = buffer.stereo_at(frame);
                    l.abs().max(r.abs())
                })
                .fold(0.0_f32, f32::max);
            Some(peak)
        });
        cx.spawn(async move |this, cx| {
            let peak = task.await;
            this.update(cx, |this, cx| {
                let Some(peak) = peak.filter(|peak| *peak > 1e-6) else {
                    this.notify_user(tr("Nothing to normalize: the clip is silent"), cx);
                    return;
                };
                let highest = audio
                    .gain_points
                    .iter()
                    .map(|point| point.db)
                    .fold(f32::NEG_INFINITY, f32::max);
                let line = if highest.is_finite() { highest } else { 0.0 };
                let wanted = -0.3 - 20.0 * peak.log10() - line;
                let (low, high) = crate::audio_editor::GAIN_RANGE;
                let gain = wanted.clamp(low, high);
                this.edit_audio_clip(clip, msg("Normalize Clip"), Coalesce::No, cx, |audio| {
                    audio.gain_db = gain;
                });
                let message = if gain < wanted {
                    tr_format!(
                        "Normalized to the most clip gain, {gain} dB: it peaks at {peak} dB",
                        gain = format!("{gain:+.1}"),
                        peak = format!("{:.1}", wanted.mul_add(-1.0, gain) - 0.3)
                    )
                } else {
                    tr_format!(
                        "Normalized: clip gain {gain} dB, peaking at -0.3 dB",
                        gain = format!("{gain:+.1}")
                    )
                };
                this.notify_user(message, cx);
            })
            .ok();
        })
        .detach();
    }
}

/// The name for a copy of a track named `name`: "Bass" and "Bass 1" give "Bass 2" (or the
/// next number not in `taken`).
fn copy_name(name: &str, taken: &[String]) -> String {
    let base = match name.rsplit_once(' ') {
        Some((base, number)) if !base.is_empty() && number.parse::<u32>().is_ok() => base,
        _ => name,
    };
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !taken.iter().any(|name| name == candidate))
        .unwrap_or_else(|| format!("{name} copy"))
}

#[cfg(test)]
mod fade_ring_tests {
    use super::*;

    #[test]
    fn handles_too_close_show_only_the_one_pointed_at() {
        assert_eq!(shown_rings(10.0, 40.0, None), (Some(10.0), Some(40.0)));
        assert_eq!(shown_rings(10.0, 15.0, None), (None, None));
        assert_eq!(shown_rings(10.0, 15.0, Some(false)), (None, Some(15.0)));
        assert_eq!(shown_rings(10.0, 15.0, Some(true)), (Some(10.0), None));
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_new_clip_is_two_bars_cut_at_the_next_one() {
        let four_four = justice_core::TempoMap::from_changes(&[], &[]);
        assert_eq!(super::new_clip_length(&four_four, 3_840, None), 7_680);
        assert_eq!(
            super::new_clip_length(&four_four, 3_840, Some(7_680)),
            3_840
        );
        assert_eq!(super::new_clip_length(&four_four, 3_840, Some(3_840)), 0);
    }

    #[test]
    fn a_new_drum_track_comes_without_a_clip() {
        // Before the returns, and empty: the drum editor offers "New Pattern" for it.
        let ret = justice_core::Track::new(
            justice_core::TrackId::new(1),
            "Return",
            justice_core::TrackKind::Bus,
        );
        let tracks = vec![Arc::new(ret)];
        let (after, index) = super::with_new_track(
            &tracks,
            justice_core::TrackId::new(2),
            "Drums".into(),
            crate::drag::PluginKind::Drums.instrument(),
        );
        assert_eq!(index, 0);
        assert!(after[0].clips.is_empty());
        assert!(
            after[0]
                .instrument
                .as_ref()
                .and_then(|i| i.drums())
                .is_some()
        );
    }

    use super::*;

    #[test]
    fn undoing_a_duplicate_selects_the_track_it_was_made_from() {
        let track = |id| {
            Arc::new(Track::new(
                TrackId::new(id),
                "T",
                justice_core::TrackKind::Instrument,
            ))
        };
        let (lead, bass, pad, copy) = (track(1), track(2), track(3), track(4));
        let song = [lead.clone(), bass.clone(), pad.clone()];
        let with_copy = [lead.clone(), bass.clone(), copy, pad.clone()];
        // The copy was selected and goes: the bass, not the pad now in its place.
        assert_eq!(still_selected(&with_copy, &song, 2), Some(1));
        // A track that only moved is followed.
        assert_eq!(still_selected(&with_copy, &song, 3), Some(2));
        // An undone Delete Track above the selection.
        assert_eq!(
            still_selected(std::slice::from_ref(&pad), &song, 0),
            Some(2)
        );
        // Nothing above is left: the first; no tracks: none.
        assert_eq!(still_selected(&song, &[pad], 0), Some(0));
        assert_eq!(still_selected(&song, &[], 1), None);
    }

    #[test]
    fn m_on_one_of_several_selected_tracks_mutes_them_all() {
        let tracks: Vec<Arc<Track>> = (1..=3)
            .map(|id| {
                Arc::new(Track::new(
                    TrackId::new(id),
                    format!("T{id}"),
                    justice_core::TrackKind::Instrument,
                ))
            })
            .collect();
        let (one, two, three) = (TrackId::new(1), TrackId::new(2), TrackId::new(3));
        // Track 1 selected, track 3 Shift-selected with it.
        let also: std::collections::BTreeSet<TrackId> = [three].into();
        let after = flag_on_selection(&tracks, Some(one), &also, three, false, true)
            .expect("a selected track");
        let muted: Vec<bool> = after.iter().map(|track| track.mute).collect();
        assert_eq!(muted, [true, false, true]);
        // Solo the same way, from the main one.
        let after = flag_on_selection(&tracks, Some(one), &also, one, true, true).expect("main");
        assert!(after[0].solo && !after[1].solo && after[2].solo);
        // A track outside the selection, or one selected alone: only that track (None).
        assert!(flag_on_selection(&tracks, Some(one), &also, two, false, true).is_none());
        let alone = std::collections::BTreeSet::new();
        assert!(flag_on_selection(&tracks, Some(one), &alone, one, false, true).is_none());
    }

    #[test]
    fn a_clip_too_narrow_for_fade_handles_has_none() {
        let map = justice_core::TempoMap::from_changes(&[], &[]);
        let audio = |id, start, length| {
            justice_core::AudioClip::new(ClipId::new(id), "Hit", start, length, "a.wav")
        };
        // Zoomed far out: the first clip is under a pixel wide, the second a hundred.
        let timeline = crate::timeline::Timeline {
            px_per_tick: 0.01,
            scroll_tick: 0.0,
        };
        let (short, long) = (audio(1, 0, 60), audio(2, 9_600, 10_000));
        assert_eq!(fade_handles(&short, &timeline, &map), None);
        assert!(fade_handles(&long, &timeline, &map).is_some());
        let mut track = justice_core::Track::new(
            justice_core::TrackId::new(1),
            "Hits",
            justice_core::TrackKind::Audio,
        );
        track.clips = vec![
            justice_core::Clip::Audio(short),
            justice_core::Clip::Audio(long),
        ];
        let tracks = [Arc::new(track)];
        let at = |tick: f64, inset: f32| {
            let x = timeline.tick_to_x(tick) + inset;
            fade_handle_at(&tracks, 0, x, FADE_HANDLE_Y, &timeline, &map)
        };
        // Over the short one nothing is grabbed; the long one's is, also past the short one.
        assert_eq!(at(0.0, 0.0), None);
        assert_eq!(at(9_600.0, FADE_INSET), Some((ClipId::new(2), true)));
    }

    #[test]
    fn clips_are_drawn_both_ways_between_their_neighbours() {
        let mut track = Track::new(TrackId::new(1), "Keys", TrackKind::Instrument);
        for (id, start, length) in [(1, 0, 960), (2, 3_840, 960)] {
            track.clips.push(Clip::Midi(MidiClip::new(
                ClipId::new(id),
                "Clip",
                start,
                length,
            )));
        }
        let span = |start, tick| drawn_span(&track, None, start, tick, 240);
        assert_eq!(span(1_920, 2_500), Some((1_920, 2_640)));
        assert_eq!(span(1_920, 1_500), Some((1_440, 2_160)), "leftwards");
        assert_eq!(
            span(1_920, 100),
            Some((960, 2_160)),
            "up to the clip before"
        );
        assert_eq!(span(1_920, 9_000), Some((1_920, 3_840)), "up to the next");
        assert_eq!(
            drawn_span(&track, Some(ClipId::new(1)), 0, 700, 240),
            Some((0, 720))
        );
    }
}
