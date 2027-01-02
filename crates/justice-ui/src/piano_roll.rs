//! The piano roll (M4): one MIDI clip's notes, drawn and edited with the pointer.
//!
//! Layout, left to right: a keyboard column, then the note grid; top to bottom: a bar ruler,
//! the grid, and a velocity lane. Everything is one painted canvas inside a cached region
//! (`docs/gpui.md`): the region redraws when the notes, the view or the selection change,
//! and the playhead is painted over it by [`overlay`], like the arrangement's.
//!
//! Editing:
//! - click empty grid: draw a note (last used length); drag to set its length
//! - click a note: select it alone (a selected one keeps the selection, to drag it all);
//!   Ctrl+Shift-click adds a note to the selection or takes it out
//! - drag a note: move it, and every selected note with it; Shift while dragging notes
//!   duplicates them: the originals stay, the copies move
//! - Shift- or Ctrl-drag on empty grid: select the notes in a box instead of the old ones;
//!   Ctrl+Shift-drag adds them. A click there with notes selected only deselects them
//! - drag a note's right edge: resize (column-resize cursor over the edge)
//! - right-click a note: the note tools' menu (the note is selected first, unless it is in the
//!   selection); middle-click a note: delete it (the whole selection if it is selected);
//!   Delete removes the selection; Ctrl+A selects every note
//! - drag a stem in the velocity lane: set velocity (the selection's, if the note is in it);
//!   after the menu's Velocity ramp, a drag across the lane draws a line of velocities;
//!   the chooser at its left shows a controller lane instead ([`crate::control_strip`])
//! - Paint mode and scale fold: [`crate::paint_fold`]
//! - Alt: no snapping; Scroll: pitches; Shift+Scroll: time; Ctrl+Scroll: zoom
//!
//! Every gesture is one undo step ([`Edit::SetNotes`]) and is heard at once while playing.

use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    help::Help as _,
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    timeline::Timeline,
    widgets::{self, Align, paint_text},
};
use gpui::{
    AnyElement, App, Bounds, Canvas, ContentMask, Context, Font, Hitbox, HitboxBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, ScrollWheelEvent, Window,
    canvas, div, fill, point, prelude::*, px, quad, size,
};
use justice_core::{
    ClipId, Coalesce, Edit, MidiClip, Note, NoteId, TICKS_PER_QUARTER, TrackId,
    notes::{self, DEFAULT_VELOCITY, MAX_PITCH},
};
use justice_i18n::{msg, tr, tr_plural};
use std::{collections::BTreeSet, rc::Rc, sync::Arc};

/// The undo step of a drawn note; its drag is known by it.
const DRAW_NOTE: &str = msg("Draw Note");

/// Width of the keyboard column.
pub(crate) const KEYS_WIDTH: f32 = 56.0;
/// Height of the bar ruler.
pub(crate) const RULER_HEIGHT: f32 = 20.0;
/// Height of the velocity lane.
pub(crate) const VELOCITY_HEIGHT: f32 = 64.0;
/// Height of one pitch row.
pub(crate) const ROW_HEIGHT: f32 = 15.0;
/// Row heights the vertical zoom (Alt+Scroll) moves between.
const ROW_HEIGHT_RANGE: (f32, f32) = (7.0, 32.0);
/// Half the width of the zone around a note's end that grabs it for resizing.
/// How close to a velocity stem the pointer must be to grab it.
const STEM_GRAB: f32 = 6.0;
/// Room above the tallest velocity stem.
pub(crate) const VELOCITY_PAD: f32 = 8.0;
/// Initial zoom: pixels per quarter note.
const DEFAULT_PX_PER_QUARTER: f32 = 64.0;

/// The clip being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub track: TrackId,
    pub clip: ClipId,
}

/// Piano roll state kept by the workspace.
pub(crate) struct PianoRoll {
    pub target: Option<Target>,
    /// Horizontal view, in ticks from the clip's start.
    pub view: Timeline,
    /// Vertical scroll: pixels from the top of pitch 127's row.
    pub scroll_y: f32,
    /// Height of one pitch row: Alt+Scroll zooms it.
    pub row_height: f32,
    pub selection: Arc<BTreeSet<NoteId>>,
    /// Length of the last note drawn or resized: the next note drawn gets it.
    pub last_length: u64,
    /// Where the canvas was last painted, for hit-testing and the playhead.
    pub bounds: BoundsCell,
    /// The notes when the current gesture started; each pointer move recomputes from them.
    pub base: Option<Arc<Vec<Note>>>,
    /// Set when a clip is opened: centre the view on its notes once the size is known.
    pub center_pending: bool,
    /// The note sounding while the pointer holds a key, or a note being drawn or moved.
    pub audition: Option<(usize, u8)>,
    /// The box being dragged to select notes, and the selection it adds to.
    pub marquee: Option<Marquee>,
    pub marquee_base: Arc<BTreeSet<NoteId>>,
    /// While a move duplicates (Shift held at some point of the drag): each moved note's
    /// original and the id of its copy.
    pub copies: Vec<(NoteId, NoteId)>,
    /// A Ctrl+Shift-click on a selected note: deselect it on release, unless it was dragged.
    pub deselect_on_release: Option<NoteId>,
    /// Velocity ramp chosen: the next drag across the velocity lane draws a line.
    pub ramp_armed: bool,
    /// Where the middle button went down: a release there (no drag) deletes the note.
    pub middle_press: Option<Point<Pixels>>,
    /// The ramp being drawn: (tick, velocity) where it started and where the pointer is.
    pub ramp_line: Option<((f64, u8), (f64, u8))>,
    /// What the strip under the notes shows: a controller lane, or the velocities (none).
    pub shown: Option<justice_core::controls::Control>,
    /// Paint mode: a drag over empty grid lays notes one per step ([`crate::paint_fold`]).
    pub paint: bool,
    /// Scale fold: only the scale's rows show (while a scale is chosen).
    pub fold: bool,
    /// The ids the paint drag going on has given its notes, in order.
    pub paint_ids: Vec<NoteId>,
    /// A plain click on a note of a larger selection: if it is not dragged, the selection
    /// becomes that note alone when the button is let go.
    pub select_only_on_release: Option<NoteId>,
    /// Ctrl is held while a note moves or resizes: it snaps to half the grid step.
    pub fine: bool,
    /// What a press on the grid does.
    pub tool: crate::tools::Tool,
    /// The step grid's gesture state, when the clip is a drum clip.
    /// When Alt+Up/Down last changed velocities: steps in quick succession are one undo step.
    pub velocity_nudge: Option<std::time::Instant>,
}

/// Note edits may go past the clip's end: the clip keeps its length and does not play them.
pub(crate) const NO_END: u64 = justice_core::MAX_NOTE_END;

/// A selection box, between two corners in ticks and pitches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Marquee {
    pub from: (f64, u8),
    pub to: (f64, u8),
}

impl Marquee {
    /// Ticks and pitches the box covers: (first tick, last tick, lowest pitch, highest pitch).
    fn span(self) -> (f64, f64, u8, u8) {
        (
            self.from.0.min(self.to.0),
            self.from.0.max(self.to.0),
            self.from.1.min(self.to.1),
            self.from.1.max(self.to.1),
        )
    }

    /// Whether a note is touched by the box.
    fn touches(self, note: &Note) -> bool {
        let (start, end, low, high) = self.span();
        let note_end = (note.start_tick + note.duration_ticks) as f64;
        (low..=high).contains(&note.pitch) && (note.start_tick as f64) <= end && note_end > start
    }
}

impl Default for PianoRoll {
    fn default() -> Self {
        Self {
            target: None,
            view: Timeline::new(DEFAULT_PX_PER_QUARTER, TICKS_PER_QUARTER),
            scroll_y: 0.0,
            row_height: ROW_HEIGHT,
            selection: Arc::default(),
            last_length: TICKS_PER_QUARTER,
            bounds: BoundsCell::default(),
            base: None,
            center_pending: false,
            audition: None,
            marquee: None,
            marquee_base: Arc::default(),
            copies: Vec::new(),
            deselect_on_release: None,
            ramp_armed: false,
            middle_press: None,
            ramp_line: None,
            shown: None,
            paint: false,
            fold: false,
            paint_ids: Vec::new(),
            select_only_on_release: None,
            fine: false,
            tool: crate::tools::Tool::default(),
            velocity_nudge: None,
        }
    }
}

/// What a piano roll drag is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteDrag {
    /// Moving the selection.
    Move,
    /// Changing the selection's length by the grabbed note's end.
    Resize,
    /// Drawing a note: its end follows the pointer.
    Draw,
    /// Setting velocity in the velocity lane.
    Velocity,
    /// Drawing a straight line of velocities across the velocity lane (Velocity ramp).
    Ramp,
    /// Laying notes one per grid step along a row (paint mode).
    Paint,
    /// Playing the roll's keyboard: the held key sounds, sliding plays the next one.
    Audition,
    /// Dragging a box over notes to select them.
    Select,
}

/// The part of the piano roll under a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Area {
    Keys,
    Ruler,
    Grid,
    Velocity,
}

/// Mapping between the piano roll's pixels (relative to its top-left corner) and notes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Geometry {
    pub width: f32,
    pub height: f32,
    pub view: Timeline,
    pub scroll_y: f32,
    /// Height of one pitch row (vertical zoom).
    pub row: f32,
    /// Only the scale's rows, when folded.
    pub fold: Option<crate::paint_fold::Fold>,
}

/// How far, in pixels, the pointer goes from where a note was drawn before the drag sets its
/// length: a click with a shaky hand keeps the last length.
const DRAW_SLACK: f32 = 4.0;

/// The length of a note drawn from `start` to a pointer at `tick`: up to the end of the
/// `step` the pointer is in, one step at least; exactly to the pointer without a step.
fn drawn_length(start: u64, tick: f64, step: Option<u64>) -> u64 {
    let length = (tick - start as f64).max(0.0);
    match step {
        Some(step) => {
            let step = step.max(1);
            (length / step as f64).ceil().max(1.0) as u64 * step
        }
        None => length.round().max(1.0) as u64,
    }
}

impl Geometry {
    pub fn grid_bottom(&self) -> f32 {
        (self.height - VELOCITY_HEIGHT).max(RULER_HEIGHT)
    }

    pub fn grid_height(&self) -> f32 {
        self.grid_bottom() - RULER_HEIGHT
    }

    pub fn area(&self, x: f32, y: f32) -> Area {
        if y >= self.grid_bottom() {
            Area::Velocity
        } else if y < RULER_HEIGHT {
            Area::Ruler
        } else if x < KEYS_WIDTH {
            Area::Keys
        } else {
            Area::Grid
        }
    }

    pub fn x_of(&self, tick: f64) -> f32 {
        KEYS_WIDTH + self.view.tick_to_x(tick)
    }

    pub fn tick_at(&self, x: f32) -> f64 {
        self.view.x_to_tick(x - KEYS_WIDTH)
    }

    /// Top of a pitch's row.
    pub fn y_of(&self, pitch: u8) -> f32 {
        let row = match self.fold {
            Some(fold) => fold.row_of(pitch),
            None => MAX_PITCH - pitch.min(MAX_PITCH),
        };
        RULER_HEIGHT + f32::from(row) * self.row - self.scroll_y
    }

    /// Pitch under a y, clamped to the MIDI range.
    pub fn pitch_at(&self, y: f32) -> u8 {
        let row = ((y - RULER_HEIGHT + self.scroll_y) / self.row).floor();
        if let Some(fold) = self.fold {
            return fold.pitch(row);
        }
        (f32::from(MAX_PITCH) - row).clamp(0.0, f32::from(MAX_PITCH)) as u8
    }

    /// The key of the piano-shaped keyboard under `(x, y)`: a black key where one is drawn
    /// (the left part of its row), else the white key whose wider shape holds the point.
    pub fn key_at(&self, x: f32, y: f32) -> u8 {
        let row_pitch = self.pitch_at(y);
        if self.fold.is_some() {
            return row_pitch;
        }
        if is_black_key(row_pitch) && x < KEYS_WIDTH * BLACK_KEY_SHARE {
            return row_pitch;
        }
        let octave = row_pitch / 12 * 12;
        // Up from the bottom of the octave's C row, in sevenths of the octave.
        let bottom = self.y_of(octave) + self.row;
        let seventh = 12.0 * self.row / 7.0;
        let index = ((bottom - y) / seventh).floor().clamp(0.0, 6.0) as usize;
        (octave + WHITE_KEYS[index]).min(MAX_PITCH)
    }

    /// Where white key `index` (0 is C) of the octave from `octave` is: its top and height.
    fn white_key(&self, octave: u8, index: usize) -> (f32, f32) {
        let seventh = 12.0 * self.row / 7.0;
        let bottom = self.y_of(octave) + self.row;
        (bottom - (index + 1) as f32 * seventh, seventh)
    }

    /// Largest vertical scroll: pitch 0 at the bottom of the grid.
    pub fn max_scroll_y(&self) -> f32 {
        let rows = self
            .fold
            .map_or(f32::from(MAX_PITCH) + 1.0, |fold| f32::from(fold.rows()));
        (rows * self.row - self.grid_height()).max(0.0)
    }

    /// Velocity for a y in the velocity lane.
    pub fn velocity_at(&self, y: f32) -> u8 {
        let span = VELOCITY_HEIGHT - VELOCITY_PAD;
        let fraction = (self.height - y) / span;
        (fraction * 127.0).round().clamp(1.0, 127.0) as u8
    }

    /// Height of a velocity stem.
    pub fn stem_height(velocity: u8) -> f32 {
        f32::from(velocity) / 127.0 * (VELOCITY_HEIGHT - VELOCITY_PAD)
    }
}

/// The white keys of an octave, as steps above its C.
const WHITE_KEYS: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
/// How much of the keyboard's width a black key takes.
const BLACK_KEY_SHARE: f32 = 0.6;

fn is_black_key(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

/// Props of the piano roll region.
#[derive(Clone, PartialEq)]
pub(crate) struct PianoProps {
    pub project: ProjectRef,
    pub target: Option<Target>,
    pub view: Timeline,
    pub scroll_y: f32,
    pub row_height: f32,
    pub grid: crate::grid::GridMode,
    pub selection: Arc<BTreeSet<NoteId>>,
    pub marquee: Option<Marquee>,
    pub ramp_line: Option<((f64, u8), (f64, u8))>,
    pub shown: Option<justice_core::controls::Control>,
    pub fold: Option<crate::paint_fold::Fold>,
    /// Pitches sounding from the computer keyboard or the roll's own keys, one bit each:
    /// their keys light up.
    pub pressed: u128,
    pub bounds: BoundsCell,
    pub edge_cursor: crate::edge_cursor::EdgeCursor,
    pub tool: crate::tools::Tool,
    /// With no clip open: the selected instrument track, which has none.
    pub without_clip: Option<usize>,
}

/// Everything the paint closure needs, captured by value.
struct Scene {
    clip: MidiClip,
    color: Rgba,
    view: Timeline,
    scroll_y: f32,
    row_height: f32,
    grid: crate::grid::GridMode,
    selection: Arc<BTreeSet<NoteId>>,
    marquee: Option<Marquee>,
    ramp_line: Option<((f64, u8), (f64, u8))>,
    shown: Option<justice_core::controls::Control>,
    fold: Option<crate::paint_fold::Fold>,
    pressed: u128,
    /// The bars the clip's ticks are counted in, and the clip's start in them
    /// ([`clip_meter`]).
    meter: (justice_core::TempoMap, u64),
    /// The project's scale: its rows are lit instead of the white keys'.
    scale: Option<justice_core::scale::Scale>,
    theme: Theme,
}

impl Props for PianoProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let found = self.target.and_then(|target| {
            let index = self
                .project
                .tracks
                .iter()
                .position(|track| track.id == target.track)?;
            let clip = self.project.midi_clip(target.track, target.clip)?;
            Some((index, clip.clone()))
        });
        let Some((index, clip)) = found else {
            let without_clip = self.without_clip;
            return div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text_muted)
                .child(match without_clip {
                    Some(_) => tr("This track has no clip yet."),
                    None => tr("Double-click a MIDI clip to edit its notes."),
                })
                .children(without_clip.map(|index| {
                    crate::step_grid::tool(t, "first-clip", tr("New Clip"), false)
                        .help(tr(
                            "New Clip: adds an empty two-bar clip at the start marker's bar",
                        ))
                        .on_click(ws.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.add_first_clip(index, cx);
                        }))
                }))
                .into_any_element();
        };
        let meter = clip_meter(
            &self.project,
            (clip.start_tick, clip.start_tick + clip.length_ticks),
        );
        let scene = Scene {
            clip,
            color: t.track_color(&self.project.tracks[index]),
            view: self.view,
            scroll_y: self.scroll_y,
            row_height: self.row_height,
            grid: self.grid,
            selection: self.selection.clone(),
            marquee: self.marquee,
            ramp_line: self.ramp_line,
            shown: self.shown,
            fold: self.fold,
            pressed: self.pressed,
            meter,
            scale: self.project.scale,
            theme: t.clone(),
        };
        let cell = self.bounds.0.clone();
        let scene = Rc::new(scene);
        let hit_scene = Rc::clone(&scene);
        let edge_cursor = self.edge_cursor.clone();
        let help = if self.selection.is_empty() {
            tr(
                "Notes: the clip's notes [Click] draw one [Drag] set its length [Drag a right end] change a length [Shift+drag] select [Right-click] note tools [Middle-click] delete [Scroll] pitches [Shift+scroll] time [Ctrl+scroll] zoom [Middle-drag] move the view",
            )
        } else {
            tr(
                "Notes: some are selected [Click beside them] let them go [Drag] draw a new note [Shift+drag] select others [Ctrl+scroll] zoom [Middle-drag] move the view",
            )
        };
        // Only the pointer resizes notes.
        let resizes = self.tool == crate::tools::Tool::Pointer;
        div()
            .id("piano-roll")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, ws.listener(Workspace::on_piano_down))
            .on_mouse_down(
                MouseButton::Right,
                ws.listener(Workspace::on_piano_right_down),
            )
            // A middle-click on a note deletes it; a middle-drag still moves the view.
            .on_mouse_down(
                MouseButton::Middle,
                ws.listener(|this, event: &MouseDownEvent, _, _| {
                    this.piano.middle_press = Some(event.position);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                ws.listener(Workspace::on_piano_middle_up),
            )
            .on_scroll_wheel(ws.listener(Workspace::on_piano_scroll))
            .child(
                canvas(
                    move |bounds, window, _| {
                        cell.set(Some(bounds));
                        if resizes {
                            edge_hitboxes(&hit_scene, bounds, window)
                        } else {
                            Vec::new()
                        }
                    },
                    move |bounds, edges, window, cx| {
                        edge_cursor.claim("notes", &edges, window);
                        paint(&scene, bounds, window, cx);
                    },
                )
                .size_full(),
            )
            .help(help)
            .into_any_element()
    }
}

impl Scene {
    fn geometry(&self, bounds: Bounds<Pixels>) -> Geometry {
        Geometry {
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            view: self.view,
            scroll_y: self.scroll_y,
            row: self.row_height,
            fold: self.fold,
        }
    }
}

/// The pitch a clip opens centred on: the middle of its notes, else of the track's other
/// clips, else low for a bass sound and C4 for any other.
fn middle_pitch(track: &justice_core::Track, clip: &MidiClip) -> f32 {
    let of = |notes: &mut dyn Iterator<Item = &Note>| {
        notes
            .map(|note| (note.pitch, note.pitch))
            .reduce(|(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
            .map(|(lo, hi)| (f32::from(lo) + f32::from(hi)) / 2.0)
    };
    let others = || {
        of(&mut track
            .clips
            .iter()
            .filter_map(|other| match other {
                justice_core::Clip::Midi(midi) => Some(midi),
                justice_core::Clip::Audio(_) => None,
            })
            .flat_map(|midi| midi.notes.iter()))
    };
    let bass = || {
        track.name.to_lowercase().contains("bass")
            || matches!(&track.instrument, Some(justice_core::Instrument::Subtractive(settings))
                if justice_core::presets::presets()
                    .iter()
                    .any(|preset| preset.kind == "bass" && preset.settings == *settings))
    };
    of(&mut clip.notes.iter())
        .or_else(others)
        .unwrap_or_else(|| if bass() { 42.0 } else { 60.0 })
}

/// The x range that grabs a note's right end for resizing: a little inside it and a little
/// past it, up to the next note on its row.
fn note_edge_zone(g: &Geometry, notes: &[Note], note: &Note) -> (f32, f32) {
    let end_tick = note.start_tick + note.duration_ticks;
    let next = notes
        .iter()
        .filter(|other| {
            other.pitch == note.pitch && other.start_tick >= end_tick && other.id != note.id
        })
        .map(|other| g.x_of(other.start_tick as f64))
        .reduce(f32::min);
    crate::clips::edge_zone(
        g.x_of(note.start_tick as f64),
        g.x_of(end_tick as f64),
        next,
    )
}

/// A thin hitbox over the right end of each visible note: the pointer shows it can be resized.
fn edge_hitboxes(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window) -> Vec<Hitbox> {
    let g = scene.geometry(bounds);
    let grid = Bounds::new(
        point(
            bounds.origin.x + px(KEYS_WIDTH),
            bounds.origin.y + px(RULER_HEIGHT),
        ),
        size(bounds.size.width - px(KEYS_WIDTH), px(g.grid_height())),
    );
    window.with_content_mask(Some(ContentMask { bounds: grid }), |window| {
        scene
            .clip
            .notes
            .iter()
            .filter_map(|note| {
                let end = g.x_of((note.start_tick + note.duration_ticks) as f64);
                let start = g.x_of(note.start_tick as f64);
                let y = g.y_of(note.pitch);
                let visible = end >= KEYS_WIDTH
                    && start <= g.width
                    && y + g.row >= RULER_HEIGHT
                    && y <= g.grid_bottom();
                let (from, to) = note_edge_zone(&g, &scene.clip.notes, note);
                visible.then(|| {
                    window.insert_hitbox(
                        Bounds::new(
                            point(bounds.origin.x + px(from), bounds.origin.y + px(y)),
                            size(px(to - from), px(g.row)),
                        ),
                        HitboxBehavior::Normal,
                    )
                })
            })
            .collect()
    })
}

/// Velocities along the line from `from` to `to` (tick, velocity): each chosen note (the
/// selection, or every note) starting between the two gets the line's height at its start.
fn ramp(notes: &[Note], selection: &BTreeSet<NoteId>, from: (f64, u8), to: (f64, u8)) -> Vec<Note> {
    let (lo, hi) = if from.0 <= to.0 {
        (from, to)
    } else {
        (to, from)
    };
    let span = hi.0 - lo.0;
    notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            let at = note.start_tick as f64;
            let chosen = selection.is_empty() || selection.contains(&note.id);
            if chosen && (lo.0..=hi.0).contains(&at) {
                let f = if span > 0.0 { (at - lo.0) / span } else { 0.0 };
                let v = f64::from(lo.1) + (f64::from(hi.1) - f64::from(lo.1)) * f;
                note.velocity = v.round().clamp(1.0, 127.0) as u8;
            }
            note
        })
        .collect()
}

fn rect(origin: Point<Pixels>, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(origin.x + px(x), origin.y + px(y)),
        size(px(w.max(0.0)), px(h.max(0.0))),
    )
}

fn paint(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let t = &scene.theme;
    let g = scene.geometry(bounds);
    let o = bounds.origin;
    let clip_end = g.x_of(scene.clip.length_ticks as f64);
    let ui_font = window.text_style().font();
    let mono = Font {
        family: theme::mono_font(),
        ..ui_font.clone()
    };
    let grid_area = rect(
        o,
        KEYS_WIDTH,
        RULER_HEIGHT,
        g.width - KEYS_WIDTH,
        g.grid_height(),
    );
    let lane_area = rect(
        o,
        KEYS_WIDTH,
        g.grid_bottom(),
        g.width - KEYS_WIDTH,
        VELOCITY_HEIGHT,
    );
    let (first_pitch, last_pitch) = (g.pitch_at(g.grid_bottom()), g.pitch_at(RULER_HEIGHT));
    let (first_tick, last_tick) = scene.view.visible_range(g.width - KEYS_WIDTH);
    let (map, offset) = (&scene.meter.0, scene.meter.1 as f64);
    // In the clip's ticks.
    let marks: Vec<(f64, crate::grid::Mark)> = crate::grid::marks(
        scene.grid,
        &scene.view,
        map,
        14.0,
        (first_tick + offset, last_tick + offset),
    )
    .into_iter()
    .map(|(tick, mark)| (tick as f64 - offset, mark))
    .collect();

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_quad(fill(bounds, t.canvas));

        // Rows: black-key rows a shade darker, a line under each B (octave boundary). With a
        // scale, its notes' rows are the light ones and its root's rows carry the accent.
        window.with_content_mask(Some(ContentMask { bounds: grid_area }), |window| {
            // Far enough apart to read which row is a black key at a glance.
            let light = widgets::mix_over(t.canvas, t.text, 0.075);
            let in_scale = widgets::mix_over(t.canvas, t.text, 0.09);
            let root = widgets::mix_over(t.canvas, t.accent, 0.13);
            for pitch in first_pitch..=last_pitch {
                if g.fold.is_some_and(|fold| !fold.shows(pitch)) {
                    continue;
                }
                let y = g.y_of(pitch);
                let row = match scene.scale {
                    Some(scale) if scale.is_root(pitch) => Some(root),
                    Some(scale) if scale.contains(pitch) => Some(in_scale),
                    Some(_) => None,
                    None => (!is_black_key(pitch)).then_some(light),
                };
                if let Some(row) = row {
                    window.paint_quad(fill(rect(o, KEYS_WIDTH, y, g.width, g.row), row));
                }
                if pitch % 12 == 0 {
                    window.paint_quad(fill(
                        rect(o, KEYS_WIDTH, y + g.row - 1.0, g.width, 1.0),
                        t.border,
                    ));
                }
            }
            // Time grid in three strengths: bars, beats, the grid step.
            for &(tick, mark) in &marks {
                let Some(color) = grid_line_color(t, mark) else {
                    continue;
                };
                let x = g.x_of(tick).floor();
                window.paint_quad(fill(rect(o, x, RULER_HEIGHT, 1.0, g.grid_height()), color));
            }

            // Rows of pressed keys, faintly lit across the grid.
            for pitch in first_pitch..=last_pitch {
                if scene.pressed & (1 << pitch) != 0 {
                    let mut tint = scene.color;
                    tint.a = 0.14;
                    window.paint_quad(fill(
                        rect(o, KEYS_WIDTH, g.y_of(pitch), g.width - KEYS_WIDTH, g.row),
                        tint,
                    ));
                }
            }

            // Notes: the track colour, fainter for softer notes; selected notes lit up near the
            // text colour, so a selection reads at a glance.
            let stacked = notes::stacked(&scene.clip.notes);
            for note in scene.clip.notes.iter() {
                if note.pitch < first_pitch || note.pitch > last_pitch {
                    continue;
                }
                let x0 = g.x_of(note.start_tick as f64);
                let x1 = g.x_of((note.start_tick + note.duration_ticks) as f64);
                if x1 < KEYS_WIDTH || x0 > g.width {
                    continue;
                }
                let selected = scene.selection.contains(&note.id);
                let strength = 0.45 + 0.55 * f32::from(note.velocity) / 127.0;
                // A muted note is grey, as a muted clip.
                let color = if note.muted {
                    widgets::mix_over(t.canvas, t.text, 0.3)
                } else {
                    scene.color
                };
                let body = widgets::mix_over(t.canvas, color, strength);
                let fill_color = if selected {
                    widgets::mix_over(color, t.text, 0.65)
                } else {
                    body
                };
                let bounds = rect(
                    o,
                    x0,
                    g.y_of(note.pitch) + 1.0,
                    (x1 - x0 - 1.0).max(2.0),
                    g.row - 2.0,
                );
                paint_note(window, t, bounds, fill_color, selected);
                // Its pitch, where the note is wide enough to hold it, in a colour that reads
                // on it.
                if x1 - x0 >= NOTE_LABEL_ROOM && g.row >= 12.0 {
                    paint_text(
                        window,
                        cx,
                        &crate::computer_keys::pitch_name_in(scene.scale, note.pitch),
                        &ui_font,
                        crate::theme::FONT_SMALL,
                        t.ink_on(fill_color),
                        point(
                            o.x + px(x0.max(KEYS_WIDTH) + 6.0),
                            o.y + px(g.y_of(note.pitch) + 1.5),
                        ),
                        Align::Left,
                    );
                }
            }

            // Notes partly on top of each other (same pitch): every one's outline again, faint,
            // over all of them, so where each starts and ends shows through the others.
            let outline = gpui::Rgba { a: 0.45, ..t.text };
            for (index, note) in scene.clip.notes.iter().enumerate() {
                if stacked[index] < 2 || note.pitch < first_pitch || note.pitch > last_pitch {
                    continue;
                }
                let x0 = g.x_of(note.start_tick as f64);
                let x1 = g.x_of((note.start_tick + note.duration_ticks) as f64);
                if x1 < KEYS_WIDTH || x0 > g.width {
                    continue;
                }
                window.paint_quad(quad(
                    rect(
                        o,
                        x0,
                        g.y_of(note.pitch) + 1.0,
                        (x1 - x0 - 1.0).max(2.0),
                        g.row - 2.0,
                    ),
                    px(2.5),
                    gpui::transparent_black(),
                    px(1.0),
                    outline,
                    gpui::BorderStyle::default(),
                ));
            }

            // What the clip does not play: everything after its end, notes included, dimmed.
            if clip_end < g.width {
                window.paint_quad(fill(
                    rect(
                        o,
                        clip_end.max(KEYS_WIDTH),
                        RULER_HEIGHT,
                        g.width,
                        g.grid_height(),
                    ),
                    Rgba {
                        a: 0.55,
                        ..t.canvas
                    },
                ));
                if clip_end >= KEYS_WIDTH {
                    window.paint_quad(fill(
                        rect(o, clip_end.floor(), RULER_HEIGHT, 1.0, g.grid_height()),
                        scene.color,
                    ));
                }
            }

            if let Some(((t0, v0), (t1, v1))) = scene.ramp_line {
                // The ramp being drawn: a dotted line between its ends, a dot at each.
                let (x0, y0) = (g.x_of(t0), g.height - Geometry::stem_height(v0));
                let (x1, y1) = (g.x_of(t1), g.height - Geometry::stem_height(v1));
                let steps = ((x1 - x0).abs().max((y1 - y0).abs()) / 4.0).ceil().max(1.0) as usize;
                for n in 0..=steps {
                    let f = n as f32 / steps as f32;
                    let (x, y) = (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
                    window.paint_quad(fill(rect(o, x - 1.0, y - 1.0, 2.0, 2.0), t.text));
                }
                for (x, y) in [(x0, y0), (x1, y1)] {
                    window.paint_quad(crate::widgets::disc(
                        point(o.x + px(x), o.y + px(y)),
                        3.5,
                        t.text,
                    ));
                }
            }
            if let Some(marquee) = scene.marquee {
                let (start, end, low, high) = marquee.span();
                let x0 = g.x_of(start);
                let y0 = g.y_of(high);
                let mut tint = t.accent;
                tint.a = 0.12;
                window.paint_quad(quad(
                    rect(
                        o,
                        x0,
                        y0,
                        (g.x_of(end) - x0).max(1.0),
                        g.y_of(low) + g.row - y0,
                    ),
                    px(3.0),
                    tint,
                    px(1.0),
                    t.accent,
                    gpui::BorderStyle::default(),
                ));
            }
        });

        // Keyboard: shaped as a piano's, in the theme's greys, with C named (C4 is middle C,
        // MIDI 60): seven white keys to an octave, the black keys over them on their rows.
        let keys = rect(o, 0.0, RULER_HEIGHT, KEYS_WIDTH, g.grid_height());
        window.with_content_mask(Some(ContentMask { bounds: keys }), |window| {
            paint_keyboard(
                window,
                cx,
                t,
                &mono,
                scene,
                &g,
                o,
                (first_pitch, last_pitch),
            );
        });

        // Ruler: bar numbers, counted from the clip's start.
        let ruler = rect(o, 0.0, 0.0, g.width, RULER_HEIGHT);
        window.paint_quad(fill(ruler, t.panel));
        window.with_content_mask(
            Some(ContentMask {
                bounds: rect(o, KEYS_WIDTH, 0.0, g.width - KEYS_WIDTH, RULER_HEIGHT),
            }),
            |window| {
                // Bars and beats, counted from the clip's start, as many as there is
                // room for (the drum editor's ruler counts the same way).
                let end = (last_tick.max(0.0).ceil() as u64).saturating_add(1);
                let beats = crate::step_grid::beat_marks(map, offset as u64, end.max(1));
                let places: Vec<_> = beats
                    .iter()
                    .filter(|mark| mark.tick as f64 >= first_tick - 960.0)
                    .map(|mark| crate::beat_labels::Place {
                        x: g.x_of(mark.tick as f64).floor(),
                        bar: mark.bar,
                        beat: mark.beat,
                        beats: mark.beats,
                    })
                    .collect();
                let anchor = crate::beat_labels::Anchor::After(3);
                for label in crate::beat_labels::fit(&places, 6.5, anchor) {
                    let x = places[label.index].x;
                    paint_ruler_label(window, cx, t, &mono, (o, x), &label.text, label.bar);
                }
            },
        );
        window.paint_quad(fill(
            rect(o, 0.0, RULER_HEIGHT - 1.0, g.width, 1.0),
            t.border,
        ));

        // Velocity lane: a stem per note, at its start.
        window.paint_quad(fill(
            rect(o, 0.0, g.grid_bottom(), g.width, VELOCITY_HEIGHT),
            t.panel,
        ));
        window.paint_quad(fill(rect(o, 0.0, g.grid_bottom(), g.width, 1.0), t.border));
        // The chooser (strip_chooser.png): a box over the keys' width, the name centred across
        // it and a small arrow under the name; a press opens the list.
        let (box_x, box_y, box_w) = ((KEYS_WIDTH - 52.0) / 2.0, g.grid_bottom() + 4.0, 52.0);
        window.paint_quad(quad(
            rect(o, box_x, box_y, box_w, 32.0),
            px(4.0),
            Rgba { a: 0.07, ..t.text },
            px(0.0),
            gpui::transparent_black(),
            gpui::BorderStyle::default(),
        ));
        let centre = box_x + box_w / 2.0;
        paint_text(
            window,
            cx,
            &crate::control_strip::lane_name(scene.shown),
            &ui_font,
            crate::theme::FONT_SMALL,
            t.text,
            point(o.x + px(centre), o.y + px(box_y + 3.0)),
            Align::Center,
        );
        // The arrow: a small V drawn in steps.
        for step in 0..4 {
            let dy = box_y + 21.0 + step as f32;
            for dx in [-3.5 + step as f32, 2.5 - step as f32] {
                window.paint_quad(fill(rect(o, centre + dx, dy, 1.2, 1.2), t.text_muted));
            }
        }
        window.with_content_mask(Some(ContentMask { bounds: lane_area }), |window| {
            // The time grid carries on under the stems, so a stem lines up with its note.
            for &(tick, mark) in &marks {
                let Some(color) = lane_grid_color(t, mark) else {
                    continue;
                };
                let x = g.x_of(tick).floor();
                window.paint_quad(fill(
                    rect(o, x, g.grid_bottom() + 1.0, 1.0, VELOCITY_HEIGHT),
                    color,
                ));
            }
            if let Some(control) = scene.shown {
                crate::control_strip::paint(
                    window,
                    cx,
                    t,
                    &ui_font,
                    &g,
                    o,
                    &scene.clip,
                    control,
                    scene.color,
                );
            }
            // Guides at velocity 64 and 127, so a bar's height can be read.
            for velocity in [64, 127].into_iter().filter(|_| scene.shown.is_none()) {
                let y = g.height - Geometry::stem_height(velocity);
                window.paint_quad(fill(
                    rect(o, KEYS_WIDTH, y.floor(), g.width - KEYS_WIDTH, 1.0),
                    Rgba { a: 0.14, ..t.text },
                ));
            }
            for note in scene.clip.notes.iter().filter(|_| scene.shown.is_none()) {
                let x = g.x_of(note.start_tick as f64).floor();
                if x < KEYS_WIDTH - STEM_GRAB || x > g.width {
                    continue;
                }
                let selected = scene.selection.contains(&note.id);
                let color = if selected {
                    widgets::mix_over(scene.color, t.text, 0.65)
                } else {
                    scene.color
                };
                // A thin bar from the lane's foot: its top is the velocity.
                let h = Geometry::stem_height(note.velocity).max(2.0);
                window.paint_quad(quad(
                    rect(o, x, g.height - h, VELOCITY_BAR, h),
                    gpui::Corners {
                        top_left: px(1.0),
                        top_right: px(1.0),
                        bottom_left: px(0.0),
                        bottom_right: px(0.0),
                    },
                    color,
                    px(0.0),
                    gpui::transparent_black(),
                    gpui::BorderStyle::default(),
                ));
            }
            if clip_end < g.width {
                window.paint_quad(fill(
                    rect(
                        o,
                        clip_end.max(KEYS_WIDTH),
                        g.grid_bottom() + 1.0,
                        g.width,
                        VELOCITY_HEIGHT,
                    ),
                    Rgba { a: 0.55, ..t.panel },
                ));
            }
        });
        // The part it plays, along the bottom of the ruler, in the clip's colour.
        if clip_end > KEYS_WIDTH {
            let from = g.x_of(0.0).max(KEYS_WIDTH);
            window.paint_quad(fill(
                rect(
                    o,
                    from,
                    RULER_HEIGHT - 3.0,
                    clip_end.min(g.width) - from,
                    3.0,
                ),
                scene.color,
            ));
        }
    });
}

/// The playhead over the cached piano roll, at `tick` in the arrangement.
pub(crate) fn overlay(
    t: &Theme,
    view: Timeline,
    tick: f64,
    clip_start: Option<u64>,
    bounds: &BoundsCell,
) -> Canvas<()> {
    let cell = bounds.0.clone();
    let color = t.record;
    canvas(
        |_, _, _| {},
        move |_, (), window, cx| {
            let (Some(bounds), Some(start)) = (cell.get(), clip_start) else {
                return;
            };
            let x = KEYS_WIDTH + view.tick_to_x(tick - start as f64);
            if x < KEYS_WIDTH || x > f32::from(bounds.size.width) {
                return;
            }
            widgets::paint_playhead(
                window,
                cx,
                bounds.origin.x + px(x.floor()),
                bounds.origin.y + px(3.0),
                bounds.size.height - px(3.0),
                color,
            );
        },
    )
}

/// Edits that apply to the selected notes, or to every note of the clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteEdit {
    /// Note lengths to the grid.
    QuantizeLengths,
    /// Each note lasts until the next starts.
    Legato,
    /// Velocity up or down by this much.
    Velocity(i32),
}

/// A chord the menu builds on each chosen note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChordKind {
    /// A fixed shape: semitones over the note.
    Shape(&'static [u8]),
    /// Thirds of the project's scale, this many voices.
    FromScale(usize),
}

/// The note tools of the right-click menu (`notes::tools`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteTool {
    SnapToScale,
    Chord(ChordKind),
    Arpeggio(notes::tools::Arpeggio),
    Humanize,
    /// The next drag across the velocity lane draws a straight line of velocities.
    VelocityRamp,
}

/// Humanize's reach: starts up to this many ticks either way, velocities this much.
const HUMANIZE_TICKS: u64 = 10;
const HUMANIZE_VELOCITY: u8 = 8;

impl Workspace {
    /// Opens a MIDI clip in the piano roll, centred on its notes.
    pub(crate) fn open_piano_roll(
        &mut self,
        track: TrackId,
        clip: ClipId,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(midi) = self.project.midi_clip(track, clip) else {
            return;
        };
        let target = Target { track, clip };
        // An opening fits the clip to the view, also of the clip shown before while the
        // roll was hidden. A click on the clip already in view leaves it as it is: notes
        // drawn past its end grow it, and a refit then would slide every bar under the
        // pointer (bar 2 from x 258 to 215 when it grew from 4 bars to 5).
        let shown = self.piano.target == Some(target)
            && self.panels.is_visible(crate::panels::PanelId::PianoRoll);
        if !shown {
            self.piano.center_pending = true;
        }
        if self.piano.target != Some(target) {
            self.piano.selection = Arc::default();
            // Fit the clip's length to the view once its width is known; until then, a
            // comfortable default.
            self.piano.view = Timeline::new(DEFAULT_PX_PER_QUARTER, TICKS_PER_QUARTER);
            if let Some(longest) = midi.notes.iter().map(|note| note.duration_ticks).max() {
                self.piano.last_length = longest.min(TICKS_PER_QUARTER);
            }
        }
        self.piano.target = Some(target);
        // Notes need room: the first time, the editor opens at 60% of the window.
        self.open_editor_height(crate::panels::PanelId::PianoRoll);
        self.panels.show(crate::panels::PanelId::PianoRoll);
        cx.notify();
    }

    /// The edited clip and its track's index.
    pub(crate) fn piano_clip(&self) -> Option<(usize, &MidiClip)> {
        let target = self.piano.target?;
        let index = self
            .project
            .tracks
            .iter()
            .position(|track| track.id == target.track)?;
        Some((index, self.project.midi_clip(target.track, target.clip)?))
    }

    pub(crate) fn piano_geometry(&self) -> Option<(Bounds<Pixels>, Geometry)> {
        let bounds = self.piano.bounds.0.get()?;
        Some((
            bounds,
            Geometry {
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
                view: self.piano.view,
                scroll_y: self.piano.scroll_y,
                row: self.piano.row_height,
                fold: self.piano_fold(),
            },
        ))
    }

    /// Centres a newly opened clip: its length fills the width, its notes are mid-height.
    pub(crate) fn center_piano_roll(&mut self) {
        if !self.piano.center_pending {
            return;
        }
        let Some((_, g)) = self.piano_geometry() else {
            return;
        };
        let Some((index, clip)) = self.piano_clip() else {
            return;
        };
        let width = g.width - KEYS_WIDTH;
        if width <= 0.0 || g.grid_height() <= 0.0 {
            return;
        }
        // The clip and a quarter of its length after it (a beat at least), so its end shows
        // and there is room to put notes aside after it.
        let clip_ticks = clip.length_ticks.max(1);
        let beat = self
            .transport
            .map()
            .beat_length_at(clip.start_tick + clip_ticks);
        let length = (clip_ticks + (clip_ticks / 4).max(beat)) as f32;
        let mut view = Timeline::new(DEFAULT_PX_PER_QUARTER, TICKS_PER_QUARTER);
        view.zoom_at(width / length / view.px_per_tick, 0.0, TICKS_PER_QUARTER);
        view.scroll_tick = 0.0;
        let middle = middle_pitch(&self.project.tracks[index], clip);
        let max = g.max_scroll_y();
        self.piano.view = view;
        self.piano.scroll_y =
            ((f32::from(MAX_PITCH) - middle + 0.5) * g.row - g.grid_height() / 2.0).clamp(0.0, max);
        self.piano.center_pending = false;
    }

    /// Scrolls the piano roll so that the selected notes' pitches are in view.
    fn reveal_selected_notes(&mut self) {
        let (Some((_, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip()) else {
            return;
        };
        let pitches = clip
            .notes
            .iter()
            .filter(|note| self.piano.selection.contains(&note.id))
            .map(|note| note.pitch);
        let (Some(low), Some(high)) = (pitches.clone().min(), pitches.max()) else {
            return;
        };
        // Row tops in scroll space: pitch 127 is at 0.
        let top = f32::from(MAX_PITCH - high) * g.row;
        let bottom = f32::from(MAX_PITCH - low + 1) * g.row;
        let margin = 2.0 * g.row;
        let visible = g.grid_height();
        if top - margin < self.piano.scroll_y {
            self.piano.scroll_y = (top - margin).max(0.0);
        } else if bottom + margin > self.piano.scroll_y + visible {
            self.piano.scroll_y = (bottom + margin - visible).min(g.max_scroll_y());
        }
    }

    /// Snaps a clip tick to the piano roll's grid (half of it while Ctrl is held during a
    /// note drag), unless `free`. Under signature changes, in the song's bars.
    pub(crate) fn piano_snap(&self, tick: f64, free: bool) -> f64 {
        if free == self.snap {
            return tick.max(0.0);
        }
        let (map, offset) = self.piano_meter();
        if offset == 0 {
            let step = self.piano_drag_step() as f64;
            return ((tick / step).round() * step).max(0.0);
        }
        let fine = self.piano.fine;
        let offset = offset as f64;
        let snapped = crate::grid::snap_by(tick + offset, &map, |span| {
            let step = crate::grid::snap_step(
                self.piano_grid,
                &self.piano.view,
                span.beat,
                span.bar,
                14.0,
            );
            if fine { (step / 2).max(1) } else { step }
        });
        (snapped - offset).max(0.0)
    }

    /// [`clip_meter`] for the clip the piano roll edits.
    pub(crate) fn piano_meter(&self) -> (justice_core::TempoMap, u64) {
        let span = self.piano_clip().map_or((0, 0), |(_, clip)| {
            (clip.start_tick, clip.start_tick + clip.length_ticks)
        });
        clip_meter(&self.project, span)
    }

    /// The step a dragged note snaps to: the grid's, or half of it with Ctrl held.
    fn piano_drag_step(&self) -> u64 {
        let step = self.piano_step();
        if self.piano.fine {
            (step / 2).max(1)
        } else {
            step
        }
    }

    /// The piano roll's grid step, in the bars where its clip starts.
    pub(crate) fn piano_step(&self) -> u64 {
        let (map, offset) = self.piano_meter();
        crate::grid::snap_step(
            self.piano_grid,
            &self.piano.view,
            map.beat_length_at(offset).max(1),
            map.bar_length_at(offset).max(1),
            14.0,
        )
    }

    /// Replaces the edited clip's notes as one step of the current gesture.
    pub(crate) fn set_piano_notes(
        &mut self,
        after: Vec<Note>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(target) = self.piano.target else {
            return false;
        };
        self.set_clip_notes(target, after, label, coalesce, cx)
    }

    /// Replaces a clip's notes as one edit; false when nothing changed. The clip keeps its
    /// length whatever the notes: those past its end stay, shaded, and are not played until
    /// the clip is made longer in the arrangement.
    pub(crate) fn set_clip_notes(
        &mut self,
        target: Target,
        after: Vec<Note>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(clip) = self.project.midi_clip(target.track, target.clip).cloned() else {
            return false;
        };
        // Notes exactly on top of each other are one: the copy goes (a selected one stays).
        // Not while a drag goes on: passing over a note must not delete it.
        let after = if self.piano.base.is_none() {
            let selection = Arc::clone(&self.piano.selection);
            notes::without_copies(after, |id| selection.contains(&id))
        } else {
            after
        };
        if *clip.notes == after {
            return false;
        }
        let (length, before) = (clip.length_ticks, Arc::clone(&clip.notes));
        self.commit(
            Edit::SetNotes {
                track: target.track,
                clip: target.clip,
                label,
                before,
                after: Arc::new(after),
                length: (length, length),
            },
            coalesce,
            cx,
        );
        true
    }

    pub(crate) fn on_piano_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // Ctrl+D and Delete now act on notes, not on clips picked in the arrangement.
        self.clips.focused = false;
        let (Some((bounds, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip())
        else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let y = f32::from(event.position.y - bounds.origin.y);
        let free = event.modifiers.alt;
        let notes = Arc::clone(&clip.notes);
        let clip_start = clip.start_tick;
        self.piano.fine = false;
        match g.area(x, y) {
            Area::Grid => {
                let tick = g.tick_at(x);
                let pitch = g.pitch_at(y);
                if self.press_notes_with_tool(tick, pitch, free, cx) {
                    return;
                }
                // A note's right end, just inside or just past it, resizes it.
                let edge_note = notes
                    .iter()
                    .filter(|note| note.pitch == pitch)
                    .filter_map(|note| {
                        let (from, to) = note_edge_zone(&g, &notes, note);
                        let end = g.x_of((note.start_tick + note.duration_ticks) as f64);
                        (from..=to).contains(&x).then(|| (note, (x - end).abs()))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(note, _)| note.clone());
                let hit = edge_note
                    .clone()
                    .or_else(|| notes::note_at(&notes, tick as u64, pitch).cloned());
                if let Some(note) = hit {
                    let mut selection = (*self.piano.selection).clone();
                    if event.modifiers.shift {
                        // Shift-click (or Ctrl+Shift-click) adds the note to the selection, or
                        // takes it out; a drag duplicates the selection with it instead, so a
                        // selected note leaves only if it is not dragged.
                        if !selection.insert(note.id) {
                            self.piano.deselect_on_release = Some(note.id);
                        }
                    } else if !selection.contains(&note.id) {
                        selection = BTreeSet::from([note.id]);
                    } else if selection.len() > 1 {
                        // Kept while the press may still drag them all; a click selects it
                        // alone.
                        self.piano.select_only_on_release = Some(note.id);
                    }
                    self.piano.selection = Arc::new(selection);
                    let end = note.start_tick + note.duration_ticks;
                    let on_edge = edge_note.is_some();
                    self.piano.base = Some(notes);
                    if !on_edge {
                        self.audition(Some(note.pitch));
                    }
                    self.drag = Some(Drag::Notes {
                        mode: if on_edge {
                            NoteDrag::Resize
                        } else {
                            NoteDrag::Move
                        },
                        anchor_tick: tick,
                        anchor_pitch: pitch,
                        grab_start: note.start_tick,
                        grab_end: end,
                        label: if on_edge {
                            msg("Resize Notes")
                        } else {
                            msg("Move Notes")
                        },
                        committed: false,
                    });
                } else if event.modifiers.control || event.modifiers.shift {
                    // A box selects the notes it touches instead of the old ones (a click
                    // without a drag just deselects); Ctrl+Shift adds them.
                    self.piano.marquee_base = if event.modifiers.shift && event.modifiers.control {
                        Arc::clone(&self.piano.selection)
                    } else {
                        Arc::default()
                    };
                    self.piano.selection = Arc::clone(&self.piano.marquee_base);
                    self.piano.marquee = Some(Marquee {
                        from: (tick, pitch),
                        to: (tick, pitch),
                    });
                    self.drag = Some(Drag::Notes {
                        mode: NoteDrag::Select,
                        anchor_tick: tick,
                        anchor_pitch: pitch,
                        grab_start: 0,
                        grab_end: 0,
                        label: "",
                        committed: false,
                    });
                } else if self.piano.paint {
                    self.start_paint(tick, pitch, event.position, free, cx);
                } else if !self.piano.selection.is_empty() {
                    // With notes selected, a click on empty grid only deselects them, as in
                    // Ableton: a stray click must not leave a note behind. A drag draws, as
                    // it always does: the note comes once the pointer moves.
                    self.piano.selection = Arc::default();
                    self.drag = Some(Drag::Notes {
                        mode: NoteDrag::Draw,
                        anchor_tick: tick,
                        anchor_pitch: pitch,
                        grab_start: 0,
                        grab_end: 0,
                        label: DRAW_NOTE,
                        committed: false,
                    });
                } else {
                    self.draw_note(tick, pitch, free, cx);
                }
                cx.notify();
            }
            Area::Velocity if x < KEYS_WIDTH => {
                self.open_menu_at(crate::menu::MenuKind::PianoLane, event.position, window, cx);
            }
            Area::Velocity if self.piano.shown.is_some() => {
                if let Some(control) = self.piano.shown {
                    self.press_control(control, (x, y), event.click_count == 2, free, cx);
                }
                cx.notify();
            }
            Area::Velocity if self.piano.ramp_armed => {
                self.piano.ramp_armed = false;
                let at = (g.tick_at(x), g.velocity_at(y));
                self.piano.ramp_line = Some((at, at));
                self.piano.base = Some(notes);
                self.drag = Some(Drag::Notes {
                    mode: NoteDrag::Ramp,
                    anchor_tick: at.0,
                    anchor_pitch: at.1,
                    grab_start: 0,
                    grab_end: 0,
                    label: msg("Velocity Ramp"),
                    committed: false,
                });
                cx.notify();
            }
            Area::Velocity => {
                // The stem nearest the pointer, preferring selected notes when stems overlap.
                let nearest = notes
                    .iter()
                    .map(|note| (note, (g.x_of(note.start_tick as f64) - x).abs()))
                    .filter(|(_, distance)| *distance <= STEM_GRAB)
                    .min_by(|(a, da), (b, db)| {
                        let selected = |note: &Note| !self.piano.selection.contains(&note.id);
                        (selected(a), da)
                            .partial_cmp(&(selected(b), db))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(note, _)| note.clone());
                let Some(note) = nearest else {
                    self.piano.selection = Arc::default();
                    cx.notify();
                    return;
                };
                if !self.piano.selection.contains(&note.id) {
                    self.piano.selection = Arc::new(BTreeSet::from([note.id]));
                }
                self.piano.base = Some(notes);
                self.drag = Some(Drag::Notes {
                    mode: NoteDrag::Velocity,
                    anchor_tick: 0.0,
                    anchor_pitch: 0,
                    grab_start: note.start_tick,
                    grab_end: note.start_tick,
                    label: msg("Set Velocity"),
                    committed: false,
                });
                self.drag_piano_to(event.position, free, false, cx);
            }
            Area::Ruler => {
                // Place the start marker, as on the arrangement's ruler.
                let tick = self.piano_snap(g.tick_at(x), free);
                self.locate(clip_start as f64 + tick, cx);
            }
            Area::Keys => {
                self.audition(Some(g.key_at(x, y)));
                self.drag = Some(Drag::Notes {
                    mode: NoteDrag::Audition,
                    anchor_tick: 0.0,
                    anchor_pitch: g.key_at(x, y),
                    grab_start: 0,
                    grab_end: 0,
                    label: "",
                    committed: false,
                });
            }
        }
    }

    /// Draws a note at the grid step holding `tick`; while the button is down its end follows
    /// the pointer, all as one undo step.
    fn draw_note(&mut self, tick: f64, pitch: u8, free: bool, cx: &mut Context<'_, Self>) {
        let Some(notes) = self.piano_clip().map(|(_, clip)| Arc::clone(&clip.notes)) else {
            return;
        };
        let start = if free == self.snap {
            tick.floor()
        } else {
            let step = self.piano_step() as f64;
            (tick / step).floor() * step
        } as u64;
        let id = NoteId::new(Arc::make_mut(&mut self.project).alloc_id());
        let length = self.piano.last_length.max(1);
        let drawn = Note::new(id, pitch, DEFAULT_VELOCITY, start, length);
        let after = notes::add(&notes, drawn, NO_END);
        self.set_piano_notes(after.clone(), DRAW_NOTE, Coalesce::No, cx);
        self.audition(Some(pitch));
        self.piano.selection = Arc::new(BTreeSet::from([id]));
        self.piano.base = Some(Arc::new(after));
        self.drag = Some(Drag::Notes {
            mode: NoteDrag::Draw,
            anchor_tick: tick,
            anchor_pitch: pitch,
            grab_start: start,
            grab_end: start + length,
            label: DRAW_NOTE,
            committed: true,
        });
    }

    /// Right-click deletes the note under the pointer, or the selection if it is in it.
    pub(crate) fn on_piano_right_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self.piano_note_under(event.position) else {
            return;
        };
        // The note joins nothing: a right-click on an unselected note selects it alone,
        // one in the selection keeps it.
        if !self.piano.selection.contains(&id) {
            self.piano.selection = Arc::new(BTreeSet::from([id]));
        }
        self.open_menu_at(
            crate::menu::MenuKind::NoteContext,
            event.position,
            window,
            cx,
        );
    }

    /// The note under a window position on the grid, if any.
    fn piano_note_under(&self, at: Point<Pixels>) -> Option<NoteId> {
        let (Some((bounds, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip())
        else {
            return None;
        };
        let x = f32::from(at.x - bounds.origin.x);
        let y = f32::from(at.y - bounds.origin.y);
        if g.area(x, y) != Area::Grid {
            return None;
        }
        notes::note_at(&clip.notes, g.tick_at(x) as u64, g.pitch_at(y)).map(|n| n.id)
    }

    /// A middle-click (released where it was pressed) on a note deletes it, or the whole
    /// selection when it is in it.
    pub(crate) fn on_piano_middle_up(
        &mut self,
        event: &gpui::MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(from) = self.piano.middle_press.take() else {
            return;
        };
        let moved = f32::from((event.position.x - from.x).abs())
            + f32::from((event.position.y - from.y).abs());
        if moved > 4.0 {
            return;
        }
        let (Some(id), Some((_, clip))) =
            (self.piano_note_under(event.position), self.piano_clip())
        else {
            return;
        };
        let doomed = if self.piano.selection.contains(&id) {
            (*self.piano.selection).clone()
        } else {
            BTreeSet::from([id])
        };
        let after = notes::remove(&clip.notes, &doomed);
        self.set_piano_notes(after, msg("Delete Notes"), Coalesce::No, cx);
        let remaining: BTreeSet<_> = self.piano.selection.difference(&doomed).copied().collect();
        self.piano.selection = Arc::new(remaining);
        cx.notify();
    }

    /// Deletes the selected notes (Delete, Backspace), when the piano roll is in view: keys
    /// must not change notes the user cannot see.
    pub(crate) fn delete_selected_notes(&mut self, cx: &mut Context<'_, Self>) {
        if !self.has_selected_notes() {
            return;
        }
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let after = notes::remove(&clip.notes, &self.piano.selection);
        self.set_piano_notes(after, msg("Delete Notes"), Coalesce::No, cx);
        self.piano.selection = Arc::default();
        cx.notify();
    }

    /// Selects every note of the edited clip (Ctrl+A).
    pub(crate) fn select_all_notes(&mut self, cx: &mut Context<'_, Self>) {
        if !self.panels.is_visible(crate::panels::PanelId::PianoRoll) {
            return;
        }
        if let Some((_, clip)) = self.piano_clip() {
            self.piano.selection = Arc::new(clip.notes.iter().map(|note| note.id).collect());
            cx.notify();
        }
    }

    /// Moves the selected notes by grid steps and semitones (arrow keys); false, doing
    /// nothing, when no note is selected in a visible piano roll.
    pub(crate) fn move_selected_notes(
        &mut self,
        steps: i64,
        semitones: i32,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if !self.has_selected_notes() {
            return false;
        }
        let Some((_, clip)) = self.piano_clip() else {
            return false;
        };
        let ticks = steps * self.piano_step() as i64;
        let after = notes::shift(&clip.notes, &self.piano.selection, ticks, semitones, NO_END);
        let label = if semitones == 0 {
            msg("Move Notes")
        } else {
            msg("Transpose Notes")
        };
        self.set_piano_notes(after, label, Coalesce::No, cx);
        self.reveal_selected_notes();
        true
    }

    /// Shift+arrows (and Ctrl+Up/Down): moves the selected notes, or every note of the open
    /// clip when none is selected, which stay unselected.
    pub(crate) fn move_notes_or_all(
        &mut self,
        steps: i64,
        semitones: i32,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if self.has_selected_notes() {
            return self.move_selected_notes(steps, semitones, cx);
        }
        if !self.panels.is_visible(crate::panels::PanelId::PianoRoll) {
            return false;
        }
        let Some((_, clip)) = self.piano_clip() else {
            return false;
        };
        if clip.notes.is_empty() {
            return false;
        }
        let all: BTreeSet<NoteId> = clip.notes.iter().map(|note| note.id).collect();
        let ticks = steps * self.piano_step() as i64;
        let after = notes::shift(&clip.notes, &all, ticks, semitones, NO_END);
        let label = if semitones == 0 {
            msg("Move Notes")
        } else {
            msg("Transpose Notes")
        };
        self.set_piano_notes(after, label, Coalesce::No, cx);
        true
    }

    /// Duplicates the selected notes right after themselves (Ctrl+D); false when none is selected.
    /// With no note selected, every note of the clip is duplicated (after the last one).
    pub(crate) fn duplicate_selected_notes(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some((_, clip)) = self.piano_clip() else {
            return false;
        };
        let notes = Arc::clone(&clip.notes);
        let chosen = if self.piano.selection.is_empty() {
            notes.iter().map(|note| note.id).collect()
        } else {
            (*self.piano.selection).clone()
        };
        if chosen.is_empty() {
            return false;
        }
        let step = self.piano_step();
        let mut next = self.project.next_id;
        let (after, copies) = notes::duplicate_after(&notes, &chosen, step, || {
            next += 1;
            next - 1
        });
        Arc::make_mut(&mut self.project).next_id = next;
        if self.set_piano_notes(after, msg("Duplicate Notes"), Coalesce::No, cx) {
            self.piano.selection = Arc::new(copies);
        }
        true
    }

    /// Runs a note tool of the right-click menu on the selection (or every note), as one
    /// undo step.
    pub(crate) fn note_tool(&mut self, tool: NoteTool, cx: &mut Context<'_, Self>) {
        use notes::tools;
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let notes = Arc::clone(&clip.notes);
        let length = clip.length_ticks;
        let selection = (*self.piano.selection).clone();
        let mut next = self.project.next_id;
        let mut alloc = || {
            next += 1;
            next - 1
        };
        let (after, label, added) = match tool {
            NoteTool::SnapToScale => {
                let Some(scale) = self.project.scale else {
                    self.notify_user(tr("Choose a scale first, in the top bar."), cx);
                    return;
                };
                (
                    tools::snap_to_scale(&notes, &selection, scale),
                    msg("Snap to Scale"),
                    None,
                )
            }
            NoteTool::Chord(kind) => {
                let scale = self.project.scale;
                if matches!(kind, ChordKind::FromScale(_)) && scale.is_none() {
                    self.notify_user(tr("Choose a scale first, in the top bar."), cx);
                    return;
                }
                let (after, added) = tools::chord(
                    &notes,
                    &selection,
                    |note| match (kind, scale) {
                        (ChordKind::Shape(shape), _) => shape.to_vec(),
                        (ChordKind::FromScale(voices), Some(scale)) => {
                            tools::scale_chord(scale, note.pitch, voices)
                        }
                        (ChordKind::FromScale(_), None) => vec![0],
                    },
                    &mut alloc,
                );
                (after, msg("Make Chords"), Some(added))
            }
            NoteTool::Arpeggio(order) => {
                let (after, added) = tools::arpeggiate(
                    &notes,
                    &selection,
                    self.piano_step(),
                    order,
                    100,
                    &mut alloc,
                );
                (after, msg("Arpeggiate"), Some(added))
            }
            NoteTool::Humanize => (
                tools::humanize(
                    &notes,
                    &selection,
                    HUMANIZE_TICKS,
                    HUMANIZE_VELOCITY,
                    self.project.next_id,
                    length,
                ),
                msg("Humanize"),
                None,
            ),
            NoteTool::VelocityRamp => {
                self.piano.ramp_armed = true;
                self.notify_user(
                    tr("Drag a line across the velocity lane to set the velocities."),
                    cx,
                );
                cx.notify();
                return;
            }
        };
        // One more id used, so the next humanize rolls differently.
        next = next.max(self.project.next_id + 1);
        Arc::make_mut(&mut self.project).next_id = next;
        if self.set_piano_notes(after, label, Coalesce::No, cx)
            && let Some(added) = added
            && !added.is_empty()
            && !selection.is_empty()
        {
            let mut selected = selection;
            selected.extend(added);
            self.piano.selection = Arc::new(selected);
        }
        cx.notify();
    }

    /// Quantizes note starts to the piano roll's grid (Ctrl+U): the selection, or every note.
    pub(crate) fn quantize_notes(&mut self, cx: &mut Context<'_, Self>) {
        if !self.panels.is_visible(crate::panels::PanelId::PianoRoll) {
            return;
        }
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let before = clip.notes.len();
        let after = notes::quantize(&clip.notes, &self.piano.selection, self.piano_step());
        if !self.set_piano_notes(after, msg("Quantize Notes"), Coalesce::No, cx) {
            self.notify_user(tr("Already on the grid"), cx);
            return;
        }
        let kept = self
            .piano_clip()
            .map_or(before, |(_, clip)| clip.notes.len());
        match before.saturating_sub(kept) {
            0 => {}
            merged => {
                self.notify_user(
                    tr_plural!(
                        "{n} note merged with one at the same place",
                        "{n} notes merged with ones at the same place",
                        merged
                    ),
                    cx,
                );
            }
        }
    }

    /// Applies a note edit to the selection, or to every note when none is selected.
    pub(crate) fn edit_notes(&mut self, edit: NoteEdit, cx: &mut Context<'_, Self>) {
        if !self.panels.is_visible(crate::panels::PanelId::PianoRoll) {
            return;
        }
        let Some((_, clip)) = self.piano_clip() else {
            return;
        };
        let selection = &self.piano.selection;
        let (after, label, unchanged) = match edit {
            NoteEdit::QuantizeLengths => (
                notes::quantize_lengths(&clip.notes, selection, self.piano_step()),
                msg("Quantize Note Lengths"),
                tr("Lengths already on the grid"),
            ),
            NoteEdit::Legato => (
                notes::legato(&clip.notes, selection),
                msg("Legato"),
                tr("Already legato"),
            ),
            NoteEdit::Velocity(delta) => (
                notes::nudge_velocity(&clip.notes, selection, delta),
                msg("Set Velocity"),
                if delta > 0 {
                    tr("Velocity already at its highest")
                } else {
                    tr("Velocity already at its lowest")
                },
            ),
        };
        // Velocity steps in quick succession merge into one undo step.
        let now = std::time::Instant::now();
        let coalesce = match (edit, self.piano.velocity_nudge) {
            (NoteEdit::Velocity(_), Some(last))
                if now - last < std::time::Duration::from_millis(800) =>
            {
                Coalesce::WithPrevious
            }
            _ => Coalesce::No,
        };
        self.piano.velocity_nudge = matches!(edit, NoteEdit::Velocity(_)).then_some(now);
        if !self.set_piano_notes(after, label, coalesce, cx) {
            self.notify_user(unchanged, cx);
        }
    }

    /// Whether the piano roll has notes selected.
    pub(crate) fn has_selected_notes(&self) -> bool {
        self.panels.is_visible(crate::panels::PanelId::PianoRoll)
            && self.piano_clip().is_some()
            && !self.piano.selection.is_empty()
    }

    pub(crate) fn drag_piano(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        // Ctrl during a move or resize: half the grid step (at the press it boxes instead).
        self.piano.fine = event.modifiers.control;
        self.drag_piano_to(
            event.position,
            event.modifiers.alt,
            event.modifiers.shift,
            cx,
        );
    }

    /// Ends a piano roll gesture on mouse up.
    pub(crate) fn finish_piano_drag(&mut self, drag: &Drag, cx: &mut Context<'_, Self>) {
        let deselect = self.piano.deselect_on_release.take();
        if let (
            Some(id),
            Drag::Notes {
                mode: NoteDrag::Move,
                committed: false,
                ..
            },
        ) = (deselect, drag)
        {
            let mut selection = (*self.piano.selection).clone();
            selection.remove(&id);
            self.piano.selection = Arc::new(selection);
        }
        // A click (no drag) on a note of a larger selection selects it alone.
        let alone = self.piano.select_only_on_release.take();
        if let (
            Some(id),
            Drag::Notes {
                mode: NoteDrag::Move,
                committed: false,
                ..
            },
        ) = (alone, drag)
        {
            self.piano.selection = Arc::new(BTreeSet::from([id]));
        }
        if let Drag::Notes {
            label: DRAW_NOTE, ..
        } = drag
        {
            // A drawn note is selected only while it is dragged: the next click on
            // empty grid must draw again, not deselect it.
            self.piano.selection = Arc::default();
        }
        self.piano.base = None;
        self.piano.marquee = None;
        self.piano.ramp_line = None;
        self.piano.paint_ids.clear();
        self.piano.copies.clear();
        self.audition(None);
        // Notes dropped exactly on others: the copies go, in the drag's undo step.
        if let (
            Drag::Notes {
                label,
                committed: true,
                ..
            },
            Some(target),
        ) = (drag, self.piano.target)
            && let Some(clip) = self.project.midi_clip(target.track, target.clip)
        {
            let notes = clip.notes.to_vec();
            self.set_clip_notes(target, notes, label, Coalesce::WithPrevious, cx);
        }
    }

    /// `duplicate`: Shift is down. Once it is, the move leaves the selection in place and
    /// moves copies of it, until the button is released.
    pub(crate) fn drag_piano_to(
        &mut self,
        position: Point<Pixels>,
        free: bool,
        duplicate: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(Drag::Notes {
            mode,
            anchor_tick,
            anchor_pitch,
            grab_start,
            grab_end,
            label,
            committed,
        }) = self.drag
        else {
            return;
        };
        if mode == NoteDrag::Select {
            if let (Some((bounds, g)), Some((_, clip)), Some(marquee)) =
                (self.piano_geometry(), self.piano_clip(), self.piano.marquee)
            {
                let x = f32::from(position.x - bounds.origin.x);
                let y = f32::from(position.y - bounds.origin.y);
                let marquee = Marquee {
                    to: (g.tick_at(x).max(0.0), g.pitch_at(y)),
                    ..marquee
                };
                let mut selection = (*self.piano.marquee_base).clone();
                selection.extend(
                    clip.notes
                        .iter()
                        .filter(|note| marquee.touches(note))
                        .map(|note| note.id),
                );
                self.piano.marquee = Some(marquee);
                self.piano.selection = Arc::new(selection);
                cx.notify();
            }
            return;
        }
        if mode == NoteDrag::Draw && !committed {
            // Pressed on empty grid with notes selected: a drag, so it draws.
            let moved = self.piano_geometry().is_some_and(|(bounds, g)| {
                let x = f32::from(position.x - bounds.origin.x);
                (x - g.x_of(anchor_tick)).abs() >= DRAW_SLACK
            });
            if moved {
                self.draw_note(anchor_tick, anchor_pitch, free, cx);
                self.drag_piano_to(position, free, duplicate, cx);
            }
            return;
        }
        if mode == NoteDrag::Audition {
            if let Some((bounds, g)) = self.piano_geometry() {
                self.audition(Some(g.key_at(
                    f32::from(position.x - bounds.origin.x),
                    f32::from(position.y - bounds.origin.y),
                )));
            }
            return;
        }
        let (Some((bounds, g)), Some(_), Some(base)) = (
            self.piano_geometry(),
            self.piano_clip(),
            self.piano.base.clone(),
        ) else {
            return;
        };
        let x = f32::from(position.x - bounds.origin.x);
        let y = f32::from(position.y - bounds.origin.y);
        let selection = Arc::clone(&self.piano.selection);
        let after = match mode {
            NoteDrag::Move => {
                let target = self.piano_snap(grab_start as f64 + g.tick_at(x) - anchor_tick, free);
                let ticks = target as i64 - grab_start as i64;
                let semitones = i32::from(g.pitch_at(y)) - i32::from(anchor_pitch);
                if duplicate && self.piano.copies.is_empty() {
                    let originals: Vec<NoteId> = base
                        .iter()
                        .filter(|note| selection.contains(&note.id))
                        .map(|note| note.id)
                        .collect();
                    let project = Arc::make_mut(&mut self.project);
                    self.piano.copies = originals
                        .into_iter()
                        .map(|id| (id, NoteId::new(project.alloc_id())))
                        .collect();
                }
                let copy_of = |id: NoteId| {
                    self.piano
                        .copies
                        .iter()
                        .find(|(original, _)| *original == id)
                        .map_or(id, |(_, copy)| *copy)
                };
                let after = if self.piano.copies.is_empty() {
                    notes::shift(&base, &selection, ticks, semitones, NO_END)
                } else {
                    // The originals stay; their copies, selected, are what moves.
                    let mut with_copies = (*base).clone();
                    for &(original, copy) in &self.piano.copies {
                        if let Some(note) = base.iter().find(|note| note.id == original) {
                            with_copies.push(Note {
                                id: copy,
                                ..note.clone()
                            });
                        }
                    }
                    let copies: BTreeSet<NoteId> =
                        self.piano.copies.iter().map(|(_, copy)| *copy).collect();
                    let after = notes::shift(&with_copies, &copies, ticks, semitones, NO_END);
                    self.piano.selection = Arc::new(copies);
                    after
                };
                // Hear the grabbed note at its new pitch (the block may have stopped at the
                // edge of the MIDI range).
                let grabbed = base
                    .iter()
                    .find(|old| old.start_tick == grab_start && old.pitch == anchor_pitch)
                    .map(|old| copy_of(old.id));
                if let Some(pitch) = grabbed
                    .and_then(|id| after.iter().find(|note| note.id == id))
                    .map(|note| note.pitch)
                {
                    self.audition(Some(pitch));
                }
                after
            }
            NoteDrag::Resize => {
                let target = self.piano_snap(grab_end as f64 + g.tick_at(x) - anchor_tick, free);
                let ticks = target as i64 - grab_end as i64;
                let min = if free { 1 } else { self.piano_drag_step() };
                let after = notes::resize(&base, &selection, ticks, min, NO_END);
                if let Some(grabbed) = after
                    .iter()
                    .find(|note| note.start_tick == grab_start && selection.contains(&note.id))
                {
                    self.piano.last_length = grabbed.duration_ticks;
                }
                after
            }
            NoteDrag::Draw => {
                // Back where it was pressed, the note has the length a click gives it.
                let length = if (x - g.x_of(anchor_tick)).abs() < DRAW_SLACK {
                    grab_end - grab_start
                } else {
                    let step = (free != self.snap).then(|| self.piano_drag_step());
                    drawn_length(grab_start, g.tick_at(x), step)
                };
                self.piano.last_length = length;
                let ticks = length as i64 - (grab_end - grab_start) as i64;
                notes::resize(&base, &selection, ticks, 1, NO_END)
            }
            NoteDrag::Velocity => notes::set_velocity(&base, &selection, g.velocity_at(y)),
            NoteDrag::Paint => {
                let step = grab_end - grab_start;
                self.paint_to(&base, (grab_start, step, anchor_pitch), g.tick_at(x))
            }
            NoteDrag::Ramp => {
                let end = (g.tick_at(x), g.velocity_at(y));
                self.piano.ramp_line = Some(((anchor_tick, anchor_pitch), end));
                ramp(&base, &selection, (anchor_tick, anchor_pitch), end)
            }
            NoteDrag::Audition | NoteDrag::Select => return,
        };
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let label = if self.piano.copies.is_empty() {
            label
        } else {
            msg("Duplicate Notes")
        };
        if self.set_piano_notes(after, label, coalesce, cx) {
            self.drag = Some(Drag::Notes {
                mode,
                anchor_tick,
                anchor_pitch,
                grab_start,
                grab_end,
                label,
                committed: true,
            });
        }
    }

    pub(crate) fn on_piano_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((bounds, g)) = self.piano_geometry() else {
            return;
        };
        let delta = event.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.alt {
            // Alt+Scroll: zoom the rows, keeping the pitch under the pointer in place.
            let y = f32::from(event.position.y - bounds.origin.y);
            let pitch_y = (y - RULER_HEIGHT + self.piano.scroll_y) / g.row;
            let (low, high) = ROW_HEIGHT_RANGE;
            let row = (g.row * (-dy * 0.005).exp()).clamp(low, high);
            self.piano.row_height = row;
            let g = Geometry { row, ..g };
            self.piano.scroll_y = (pitch_y * row - (y - RULER_HEIGHT)).clamp(0.0, g.max_scroll_y());
        } else if event.modifiers.control
            || f32::from(event.position.y - bounds.origin.y) < RULER_HEIGHT
        {
            // Scroll over the ruler, or Ctrl+Scroll anywhere: zoom in time at the pointer.
            let anchor = f32::from(event.position.x - bounds.origin.x) - KEYS_WIDTH;
            self.piano
                .view
                .zoom_at((dy * 0.01).exp(), anchor.max(0.0), TICKS_PER_QUARTER);
        } else if event.modifiers.shift {
            self.piano.view.scroll_by(-(dx + dy));
        } else {
            if dx != 0.0 {
                self.piano.view.scroll_by(-dx);
            }
            self.piano.scroll_y = (self.piano.scroll_y - dy).clamp(0.0, g.max_scroll_y());
        }
        cx.notify();
    }

    pub(crate) fn piano_props(&self, project: ProjectRef) -> PianoProps {
        PianoProps {
            edge_cursor: self.edge_cursor.clone(),
            tool: self.piano.tool,
            project,
            target: self.piano.target,
            view: self.piano.view,
            scroll_y: self.piano.scroll_y,
            row_height: self.piano.row_height,
            grid: self.piano_grid,
            selection: self.piano.selection.clone(),
            marquee: self.piano.marquee,
            ramp_line: self.piano.ramp_line,
            shown: self.piano.shown,
            fold: self.piano_fold(),
            pressed: self.pressed_pitches(),
            bounds: self.piano.bounds.clone(),
            without_clip: self.track_without_clip(),
        }
    }

    /// The selected track, when it is an instrument's (not drums) and has no clip yet.
    fn track_without_clip(&self) -> Option<usize> {
        self.selected_track.filter(|&index| {
            self.project.tracks.get(index).is_some_and(|track| {
                track.kind == justice_core::TrackKind::Instrument
                    && track.instrument.as_ref().and_then(|i| i.drums()).is_none()
                    && track.clips.is_empty()
            })
        })
    }

    /// The piano roll was opened by itself (F7, its button), not on a clip: with a track
    /// selected that has none, it offers the first one instead of another track's clip.
    pub(crate) fn piano_opened(&mut self) {
        if self.panels.is_visible(crate::panels::PanelId::PianoRoll)
            && self.track_without_clip().is_some()
        {
            self.piano.target = None;
            self.piano.selection = Arc::default();
        }
    }

    /// An instrument track's first clip: empty, two bars at the start marker's bar, open in
    /// the piano roll, as one undo step.
    pub(crate) fn add_first_clip(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let (start, length) = first_clip_span(
            self.transport.map(),
            self.transport.marker_tick.max(0.0) as u64,
        );
        let id = ClipId::new(Arc::make_mut(&mut self.project).alloc_id());
        let mut after = self.project.tracks.clone();
        let Some(slot) = after.get_mut(index) else {
            return;
        };
        let (track, name) = (slot.id, slot.name.clone());
        Arc::make_mut(slot)
            .clips
            .push(justice_core::Clip::Midi(MidiClip::new(
                id, name, start, length,
            )));
        if self.set_tracks(after, msg("Add Clip"), Coalesce::No, cx) {
            self.piano.target = Some(Target { track, clip: id });
            self.piano.center_pending = true;
        }
        cx.notify();
    }
}

/// Where a track's first clip goes: from the bar the start marker is in, as long as any new
/// clip ([`crate::clips::new_clip_length`]; the track has no other to cut it).
fn first_clip_span(map: &justice_core::TempoMap, marker: u64) -> (u64, u64) {
    let start = map.bar_floor(marker);
    (start, crate::clips::new_clip_length(map, start, None))
}

/// The bars an editor counts a clip's ticks in, and where the clip starts in them. Its bars
/// are its own, from its start, as always, unless a signature of another length starts
/// before its end: then the song's bars, at the clip's place. Bar numbers count from the
/// bar the clip starts in either way.
pub(crate) fn clip_meter(
    project: &justice_core::Project,
    (start, end): (u64, u64),
) -> (justice_core::TempoMap, u64) {
    let map = project.tempo_map();
    let spans = map.meter_spans(0, end.saturating_sub(1).max(start));
    let first = spans[0].2;
    if spans.iter().all(|span| {
        span.2.ticks_per_bar() == first.ticks_per_bar()
            && span.2.denominator() == first.denominator()
    }) {
        (justice_core::TempoMap::from_changes(&[], &[(0, first)]), 0)
    } else {
        (map, start)
    }
}

/// How wide a velocity bar is.
const VELOCITY_BAR: f32 = 3.0;

/// The narrowest a note shows its name.
const NOTE_LABEL_ROOM: f32 = 28.0;

/// A note: rounded, in `color` (brighter for a louder note), with a darker edge on its left
/// where it starts; a selected one has a ring in the text colour.
fn paint_note(window: &mut Window, t: &Theme, bounds: Bounds<Pixels>, color: Rgba, selected: bool) {
    let radius = px(3.0);
    window.paint_quad(quad(
        bounds,
        radius,
        color,
        px(if selected { 1.0 } else { 0.0 }),
        t.text,
        gpui::BorderStyle::default(),
    ));
    // The start: a 3 px edge, darker, rounded with the note's left corners.
    let edge = Bounds::new(
        bounds.origin,
        size(
            px(3.0_f32.min(f32::from(bounds.size.width))),
            bounds.size.height,
        ),
    );
    let black = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    window.paint_quad(quad(
        edge,
        gpui::Corners {
            top_left: radius,
            bottom_left: radius,
            top_right: px(0.0),
            bottom_right: px(0.0),
        },
        widgets::mix_over(color, black, 0.35),
        px(0.0),
        gpui::transparent_black(),
        gpui::BorderStyle::default(),
    ));
}

/// The keyboard's greys: white keys, black keys, the line between two white keys, and C's
/// name. Neutral, so a tinted theme does not tint the keys.
fn key_colors(t: &Theme) -> (Rgba, Rgba, Rgba, Rgba) {
    let light = t.mode == crate::theme::Mode::Light;
    let white = widgets::neutral(widgets::mix_over(
        t.panel,
        t.text,
        if light { 0.10 } else { 0.08 },
    ));
    let black = widgets::neutral(if light {
        widgets::mix_over(t.panel, t.text, 0.45)
    } else {
        widgets::mix_over(
            t.canvas,
            Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            0.35,
        )
    });
    let edge = widgets::mix_over(white, t.canvas, if light { 0.25 } else { 0.55 });
    (white, black, edge, t.text)
}

/// Paints the keyboard for the pitches in view: white keys a seventh of an octave tall,
/// black keys over them, a pressed key in the track colour, scale marks, and C's names.
#[allow(clippy::too_many_arguments)]
fn paint_keyboard(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    scene: &Scene,
    g: &Geometry,
    o: Point<Pixels>,
    (first_pitch, last_pitch): (u8, u8),
) {
    let (white, black, edge, label) = key_colors(t);
    let pressed = |pitch: u8| scene.pressed & (1 << pitch) != 0;
    let lit = widgets::mix_over(scene.color, t.text, 0.25);
    if let Some(fold) = g.fold {
        // Folded: a flat key per row, each named, the root's marked.
        for pitch in (first_pitch..=last_pitch).filter(|pitch| fold.shows(*pitch)) {
            let y = g.y_of(pitch);
            window.paint_quad(fill(
                rect(o, 0.0, y, KEYS_WIDTH, g.row),
                if pressed(pitch) { lit } else { white },
            ));
            window.paint_quad(fill(rect(o, 0.0, y + g.row - 1.0, KEYS_WIDTH, 1.0), edge));
            if g.row >= 11.0 {
                paint_text(
                    window,
                    cx,
                    &crate::computer_keys::pitch_name_in(scene.scale, pitch),
                    &Font {
                        weight: gpui::FontWeight::SEMIBOLD,
                        ..font.clone()
                    },
                    crate::theme::FONT_SMALL,
                    label,
                    point(o.x + px(6.0), o.y + px(y + (g.row - 12.0) / 2.0)),
                    Align::Left,
                );
            }
            if scene.scale.is_some_and(|scale| scale.is_root(pitch)) {
                window.paint_quad(fill(
                    rect(o, KEYS_WIDTH - 8.0, y + 2.0, 7.0, (g.row - 4.0).max(1.0)),
                    t.accent,
                ));
            }
        }
        window.paint_quad(fill(
            rect(o, KEYS_WIDTH - 1.0, RULER_HEIGHT, 1.0, g.grid_height()),
            t.border,
        ));
        return;
    }
    for octave in (first_pitch / 12 * 12..=last_pitch).step_by(12) {
        for (index, step) in WHITE_KEYS.iter().enumerate() {
            let pitch = octave + step;
            if pitch > MAX_PITCH {
                break;
            }
            let (top, height) = g.white_key(octave, index);
            window.paint_quad(fill(
                rect(o, 0.0, top, KEYS_WIDTH, height),
                if pressed(pitch) { lit } else { white },
            ));
            // The line under each white key.
            window.paint_quad(fill(
                rect(o, 0.0, top + height - 1.0, KEYS_WIDTH, 1.0),
                edge,
            ));
            if pitch % 12 == 0 {
                paint_text(
                    window,
                    cx,
                    &format!("C{}", i32::from(pitch / 12) - 1),
                    &Font {
                        weight: gpui::FontWeight::SEMIBOLD,
                        ..font.clone()
                    },
                    crate::theme::FONT_SMALL,
                    label,
                    point(o.x + px(KEYS_WIDTH - 22.0), o.y + px(top + height - 14.0)),
                    Align::Left,
                );
            }
        }
    }
    for pitch in first_pitch..=last_pitch {
        let y = g.y_of(pitch);
        if is_black_key(pitch) {
            window.paint_quad(quad(
                rect(o, 0.0, y + 1.0, KEYS_WIDTH * BLACK_KEY_SHARE, g.row - 2.0),
                gpui::Corners {
                    top_left: px(0.0),
                    bottom_left: px(0.0),
                    top_right: px(3.0),
                    bottom_right: px(3.0),
                },
                if pressed(pitch) { lit } else { black },
                px(0.0),
                gpui::transparent_black(),
                gpui::BorderStyle::default(),
            ));
        }
        if let Some(scale) = scene.scale
            && scale.contains(pitch)
        {
            // The scale's keys get a mark at the keyboard's edge; the root's is longer.
            let width = if scale.is_root(pitch) { 7.0 } else { 3.0 };
            window.paint_quad(fill(
                rect(
                    o,
                    KEYS_WIDTH - width - 1.0,
                    y + 2.0,
                    width,
                    (g.row - 4.0).max(1.0),
                ),
                t.accent,
            ));
        }
    }
    window.paint_quad(fill(
        rect(o, KEYS_WIDTH - 1.0, RULER_HEIGHT, 1.0, g.grid_height()),
        t.border,
    ));
}

/// How strong a grid line is, in three steps: bars, beats, then the grid step. The finer
/// layer the arrangement has is left out here, so the three read apart.
fn line_strength(mark: crate::grid::Mark) -> Option<f32> {
    match mark {
        crate::grid::Mark::Bar => Some(0.34),
        crate::grid::Mark::Beat => Some(0.17),
        crate::grid::Mark::Step => Some(0.07),
        crate::grid::Mark::Fine => None,
    }
}

/// A grid line over the rows: translucent text colour, so it reads the same over light and
/// dark rows.
fn grid_line_color(t: &Theme, mark: crate::grid::Mark) -> Option<Rgba> {
    line_strength(mark).map(|a| Rgba { a, ..t.text })
}

/// A grid line's colour in the velocity lane, the same three strengths over its ground.
fn lane_grid_color(t: &Theme, mark: crate::grid::Mark) -> Option<Rgba> {
    line_strength(mark).map(|amount| widgets::mix_over(t.panel, t.text, amount))
}

/// A bar or beat number on the ruler at `x`, with its tick: a bar's taller and brighter.
fn paint_ruler_label(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    mono: &Font,
    (o, x): (Point<Pixels>, f32),
    text: &str,
    bar: bool,
) {
    let (top, ink) = if bar {
        (8.0, t.text)
    } else {
        (14.0, t.text_muted)
    };
    window.paint_quad(fill(rect(o, x, top, 1.0, RULER_HEIGHT - top), t.text_muted));
    paint_text(
        window,
        cx,
        text,
        mono,
        crate::theme::FONT_SMALL,
        ink,
        point(o.x + px(x + 3.0), o.y + px(3.0)),
        Align::Left,
    );
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_first_clip_is_two_bars_from_the_start_markers_bar() {
        let four_four = justice_core::TempoMap::from_changes(&[], &[]);
        assert_eq!(first_clip_span(&four_four, 0), (0, 7_680));
        assert_eq!(first_clip_span(&four_four, 5_000), (3_840, 7_680));
        // Bars of 3/4 from bar 2: two of them.
        let signature = |n| justice_core::TimeSignature::new(n, 4).expect("signature");
        let changed =
            justice_core::TempoMap::from_changes(&[], &[(0, signature(4)), (2, signature(3))]);
        assert_eq!(first_clip_span(&changed, 8_000), (7_680, 5_760));
    }

    #[test]
    fn a_clip_keeps_its_own_bars_and_numbers_unless_another_bar_length_comes_first() {
        let signature = |n| justice_core::TimeSignature::new(n, 4).expect("signature");
        let mut project = justice_core::Project::new(
            "Bars",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        // 3/4 from bar 16, far after the clip: its bars are its own, from its start.
        project.signature_changes = vec![justice_core::SignatureChange {
            bar: 16,
            signature: signature(3),
        }];
        let (map, offset) = clip_meter(&project, (1_000, 8_680));
        assert_eq!(offset, 0);
        assert_eq!(map.bar_start(1), 3_840);
        // A clip after the change counts in 3/4 from where it is, its bar 1 its first bar.
        let start = 16 * 3_840 + 2_880;
        let (map, offset) = clip_meter(&project, (start, start + 2_880));
        assert_eq!(offset, start);
        assert_eq!(map.bar_beat(offset).bar - map.bar_beat(start).bar + 1, 1);
        assert_eq!(map.bar_length_at(offset), 2_880);
    }

    use super::*;

    #[test]
    fn a_ramp_sets_the_notes_between_its_ends_along_the_line() {
        let notes: Vec<Note> = (0..5)
            .map(|i| Note::new(NoteId::new(i + 1), 60, 100, i * 240, 240))
            .collect();
        let out = ramp(&notes, &BTreeSet::new(), (960.0, 100), (0.0, 20));
        let v: Vec<u8> = out.iter().map(|n| n.velocity).collect();
        assert_eq!(v, vec![20, 40, 60, 80, 100]);
        let some = ramp(
            &notes,
            &BTreeSet::from([NoteId::new(1)]),
            (0.0, 50),
            (960.0, 50),
        );
        assert_eq!(some[0].velocity, 50);
        assert_eq!(some[1].velocity, 100);
    }

    #[test]
    fn a_drawn_note_reaches_the_step_under_the_pointer() {
        // Drawn at 960 on a grid of 240.
        assert_eq!(drawn_length(960, 970.0, Some(240)), 240);
        assert_eq!(drawn_length(960, 1_200.0, Some(240)), 240);
        assert_eq!(drawn_length(960, 1_201.0, Some(240)), 480);
        assert_eq!(drawn_length(960, 2_800.0, Some(240)), 1_920);
        // Left of its start it stays one step long.
        assert_eq!(drawn_length(960, 100.0, Some(240)), 240);
        // Without snapping it ends at the pointer.
        assert_eq!(drawn_length(960, 1_300.4, None), 340);
        assert_eq!(drawn_length(960, 100.0, None), 1);
    }

    #[test]
    fn a_clip_opens_where_its_notes_or_its_tracks_are() {
        use justice_core::{Clip, Track, TrackKind};
        let clip = |id, pitches: &[u8]| {
            let mut clip = MidiClip::new(ClipId::new(id), "Part", 0, 3_840);
            let notes = pitches.iter().enumerate().map(|(at, pitch)| {
                Note::new(
                    NoteId::new(id * 100 + at as u64),
                    *pitch,
                    DEFAULT_VELOCITY,
                    0,
                    240,
                )
            });
            clip.notes = Arc::new(notes.collect());
            clip
        };
        let mut track = Track::new(TrackId::new(1), "Track 1", TrackKind::Instrument);
        let empty = clip(2, &[]);
        assert_eq!(middle_pitch(&track, &empty), 60.0);
        track.name = "Deep Bass 1".into();
        assert_eq!(middle_pitch(&track, &empty), 42.0);
        // What the track already plays says more than its name; the clip's own notes most.
        track.clips.push(Clip::Midi(clip(3, &[30, 40])));
        assert_eq!(middle_pitch(&track, &empty), 35.0);
        assert_eq!(middle_pitch(&track, &clip(4, &[70, 80])), 75.0);
    }

    fn geometry() -> Geometry {
        Geometry {
            width: 800.0,
            height: 400.0,
            view: Timeline::new(96.0, TICKS_PER_QUARTER),
            scroll_y: 600.0,
            row: ROW_HEIGHT,
            fold: None,
        }
    }

    #[test]
    fn pitches_and_rows_round_trip() {
        let g = geometry();
        for pitch in [0, 47, 60, 127] {
            let y = g.y_of(pitch) + g.row / 2.0;
            assert_eq!(g.pitch_at(y), pitch);
        }
        assert_eq!(g.pitch_at(-10_000.0), MAX_PITCH, "clamped at the top");
        assert_eq!(g.pitch_at(10_000.0), 0, "clamped at the bottom");
    }

    #[test]
    fn the_keyboard_plays_the_key_drawn_under_the_pointer() {
        let g = geometry();
        let middle = |pitch: u8| g.y_of(pitch) + g.row / 2.0;
        // On a black key's row, its left part is the black key; further right, a white one.
        assert_eq!(g.key_at(5.0, middle(61)), 61);
        let right = g.key_at(KEYS_WIDTH - 2.0, middle(61));
        assert!(right == 60 || right == 62, "{right}");
        // White keys are a seventh of an octave each, C at the bottom, B at the top.
        let (top, height) = g.white_key(60, 0);
        assert_eq!(g.key_at(KEYS_WIDTH - 2.0, top + height / 2.0), 60);
        let (top, height) = g.white_key(60, 6);
        assert_eq!(g.key_at(KEYS_WIDTH - 2.0, top + height / 2.0), 71);
        // On a white key's own row it is that key, wherever the pointer is.
        assert_eq!(g.key_at(5.0, middle(64)), 64);
    }

    #[test]
    fn leaving_the_finer_layer_out_keeps_snapping_on_the_step() {
        use crate::grid::{GridMode, Mark};
        let (beat, bar) = (TICKS_PER_QUARTER, 4 * TICKS_PER_QUARTER);
        let view = Timeline::new(96.0, TICKS_PER_QUARTER);
        let lines = crate::grid::lines(GridMode::Adaptive, &view, beat, bar, 14.0);
        let fine = lines.fine.expect("a finer layer at this zoom");
        // The finer layer is not drawn...
        assert_eq!(line_strength(Mark::Fine), None);
        assert!(line_strength(Mark::Step).is_some());
        // ...and snapping goes by the step, as before, never by the finer lines.
        let step = crate::grid::snap_step(GridMode::Adaptive, &view, beat, bar, 14.0);
        assert_eq!(step, lines.step);
        assert!(fine < step);
    }

    #[test]
    fn areas_split_the_view() {
        let g = geometry();
        assert_eq!(g.area(10.0, 100.0), Area::Keys);
        assert_eq!(g.area(100.0, 5.0), Area::Ruler);
        assert_eq!(g.area(100.0, 100.0), Area::Grid);
        assert_eq!(g.area(100.0, 390.0), Area::Velocity);
    }

    #[test]
    fn a_box_selects_the_notes_it_touches_whichever_way_it_was_dragged() {
        let note = |start, pitch| Note::new(NoteId::new(1), pitch, 100, start, 480);
        let marquee = Marquee {
            from: (1_000.0, 64),
            to: (200.0, 60),
        };
        assert!(
            marquee.touches(&note(0, 62)),
            "overlaps the box's left edge"
        );
        assert!(
            marquee.touches(&note(1_000, 60)),
            "starts on its right edge"
        );
        assert!(!marquee.touches(&note(0, 59)), "below the box");
        assert!(!marquee.touches(&note(1_001, 62)), "after the box");
        assert!(!marquee.touches(&note(0, 65)), "above the box");
    }

    #[test]
    fn ticks_start_after_the_keyboard() {
        let g = geometry();
        assert!((g.tick_at(KEYS_WIDTH) - 0.0).abs() < 1e-9);
        assert!((g.tick_at(KEYS_WIDTH + 96.0) - TICKS_PER_QUARTER as f64).abs() < 1e-3);
        assert!((g.x_of(TICKS_PER_QUARTER as f64) - (KEYS_WIDTH + 96.0)).abs() < 1e-4);
    }

    #[test]
    fn velocity_follows_the_lane_height() {
        let g = geometry();
        assert_eq!(g.velocity_at(g.height), 1, "the bottom is the softest");
        assert_eq!(
            g.velocity_at(g.height - (VELOCITY_HEIGHT - VELOCITY_PAD)),
            127
        );
        assert_eq!(g.velocity_at(g.grid_bottom()), 127, "clamped above");
        let stem = Geometry::stem_height(127);
        assert!((stem - (VELOCITY_HEIGHT - VELOCITY_PAD)).abs() < 1e-4);
    }

    #[test]
    fn the_scroll_range_ends_at_pitch_zero() {
        let g = geometry();
        let bottom = Geometry {
            scroll_y: g.max_scroll_y(),
            ..g
        };
        assert!((bottom.y_of(0) + bottom.row - bottom.grid_bottom()).abs() < 1e-3);
    }

    #[test]
    fn black_keys_are_the_sharps() {
        let black: Vec<u8> = (60..72).filter(|pitch| is_black_key(*pitch)).collect();
        assert_eq!(black, [61, 63, 66, 68, 70]);
    }
}
