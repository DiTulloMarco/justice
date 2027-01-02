//! The drum editor: a drum track's kit and pattern in one panel (F8), with its own open
//! clip, so a beat and a melody can be edited side by side.
//!
//! A row per pad: a button that plays it, its name and sound, mute, solo and level, then its
//! steps. Click a step to turn it on or off; keep the button down and sweep to paint the same
//! way; scroll over a step to change its velocity (brighter is louder). The pad whose name was
//! clicked is the chosen one: its velocities stand under the grid as bars to draw, and its
//! sound's fields under them. Tabs beside the bars switch them to the steps' chance, repeats
//! (even hits within the step) or nudge (early or late); a step shows each it has. A step is a note on the pad's pitch, so a pattern is an ordinary
//! MIDI clip: it moves, loops and undoes like any other.
//!
//! What the menus and buttons do is in `drum_pads.rs`. A row's steps are painted by one canvas
//! and found from the pointer's place, not an element each: 16 pads of 128 steps stay cheap.

use crate::{
    app::Workspace,
    arrangement::BoundsCell,
    controls,
    drag::Dragged,
    drum_pads::{Kit, StepSize},
    format,
    help::Help as _,
    icons::Icon,
    menu::MenuKind,
    panels::PanelId,
    piano_roll::Target,
    region::{ProjectRef, Props, WorkspaceHandle},
    text_input::Typed,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, Canvas, ClickEvent, Context, Div, ExternalPaths, FontWeight,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, ScrollWheelEvent,
    SharedString, Stateful, Window, canvas, div, fill, point, prelude::*, px, relative, size,
};
use justice_core::{
    ClipId, Coalesce, DrumPad, DrumParam, DrumSettings, MAX_DRUM_PADS, MidiClip, Note, NoteId,
    Param, Project, TrackId, patterns::PATTERN_BARS, swing::SwingStep,
};
use justice_i18n::{msg, tr, tr_format};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// Width of the pads' column, left of the steps.
pub(crate) const HEADER_WIDTH: f32 = 320.0;
/// Height of a pad's row, and the gap under it.
const ROW_HEIGHT: f32 = 24.0;
/// The most a pad's row grows to in a tall dock, its dots with it.
const ROW_MOST: f32 = 64.0;
const ROW_GAP: f32 = 2.0;
/// Height of the bar with the kit, step, length and swing.
const TOOLS_HEIGHT: f32 = 30.0;
/// Height of the step ruler.
const RULER_HEIGHT: f32 = 18.0;
/// The velocity lane's height, least and most: the pads take three parts of a tall dock's
/// room for each one of the lane's. Its bars keep some space from its ends, so that the
/// softest and the loudest are easy to reach.
const VELOCITY_HEIGHT: f32 = 60.0;
const VELOCITY_MOST: f32 = 240.0;
const PADS_SHARE: f32 = 3.0;
const VELOCITY_INSET: f32 = 5.0;
/// Height of the chosen pad's fields.
const FIELDS_HEIGHT: f32 = 32.0;
/// Space right of the steps.
const RIGHT: f32 = 8.0;
/// Velocity of a new step.
pub(crate) const STEP_VELOCITY: u8 = 100;
/// Velocity change per scroll notch.
const VELOCITY_STEP: i16 = 8;
/// Scrolls over the same step this close together are one undo step.
const WHEEL_COALESCE: Duration = Duration::from_millis(600);
/// A scroll that began on the list of pads goes on scrolling it over a set step.
const LIST_SCROLL: Duration = Duration::from_millis(300);
/// The narrowest a step is drawn, to click surely: when the steps do not all fit, they
/// scroll sideways with their ruler, velocity lane and playhead.
const MIN_STEP: f32 = 14.0;
/// A sideways scroll this recent keeps playback from paging the steps.
const FOLLOW_PAUSE: Duration = Duration::from_millis(1_500);
/// How much a pad that is not heard keeps of its colours.
const SILENT: f32 = 0.35;

/// The drum editor's state: the clip it shows, and its gestures.
#[derive(Default)]
pub(crate) struct Sequencer {
    pub target: Option<Target>,
    /// The chosen pad, by its place in the kit; past its end counts as the last.
    pub pad: usize,
    pub step: StepSize,
    /// The kits found when the kit menu was last opened.
    pub kits: Vec<Kit>,
    pub steps: StepState,
    /// Where the steps are: the ruler over them, for their left and width.
    pub bounds: BoundsCell,
    /// The visible part of the list of pads.
    pub list: BoundsCell,
    pub velocities: BoundsCell,
    /// How far the steps are scrolled sideways, pixels; 0 while they all fit.
    pub scroll_x: f32,
    /// When the steps were last scrolled sideways by hand.
    pub scrolled_x: Option<Instant>,
}

/// Props of the drum editor's region.
#[derive(Clone, PartialEq)]
pub(crate) struct SequencerProps {
    pub project: ProjectRef,
    pub target: Option<Target>,
    pub pad: usize,
    pub step: StepSize,
    /// Pitches sounding, one bit each: their pads light up.
    pub pressed: u128,
    /// The pad being named, and its text so far.
    pub renaming: Option<(usize, Typed)>,
    pub field_bounds: BoundsCell,
    pub open_menu: Option<MenuKind>,
    /// With no pattern open: the selected drum track, which has none.
    pub without_pattern: Option<usize>,
    pub bounds: BoundsCell,
    pub list: BoundsCell,
    pub velocities: BoundsCell,
    /// How far the steps are scrolled sideways.
    pub scroll_x: f32,
    /// What the bars under the grid show.
    pub lane: StepLane,
}

impl Props for SequencerProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let found = self.target.and_then(|target| {
            let index = self
                .project
                .tracks
                .iter()
                .position(|track| track.id == target.track)?;
            let clip = self.project.midi_clip(target.track, target.clip)?;
            let drums = self.project.tracks[index].instrument.as_ref()?.drums()?;
            Some((index, clip, drums))
        });
        match found {
            Some((index, clip, drums)) => Editor {
                t,
                ws,
                props: self,
                index,
                track: self.project.tracks[index].id,
                clip,
                drums,
                pad: self.pad.min(drums.pads.len().saturating_sub(1)),
                color: t.track_color(&self.project.tracks[index]),
            }
            .view(),
            None => nothing_open(t, ws, self.without_pattern),
        }
    }
}

/// With no pattern to show: how to open one, or a button that makes a track's first.
fn nothing_open(t: &Theme, ws: &WorkspaceHandle, without_pattern: Option<usize>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .child(match without_pattern {
            Some(_) => tr("This drum track has no pattern yet."),
            None => tr("Double-click a drum track's clip to edit its beat."),
        })
        .children(without_pattern.map(|index| {
            tool(t, "first-pattern", tr("New Pattern"), false)
                .help(tr(
                    "New Pattern: adds an empty two-bar pattern at the start",
                ))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.add_first_pattern(index, cx);
                }))
        }))
        .into_any_element()
}

/// The grid's gesture state.
#[derive(Clone, Debug, Default)]
pub(crate) struct StepState {
    /// While the button is down after pressing a step: whether sweeping turns steps on.
    pub paint: Option<bool>,
    /// The step the sweep was last on: a quick one skips some, which are filled in.
    pub last: Option<(usize, usize)>,
    /// While velocities are drawn: the step and velocity the pointer was last on, and
    /// whether something changed yet.
    pub drawing: Option<(usize, u8, bool)>,
    /// The last step scrolled, and when: quick scrolls over it are one undo step.
    pub wheel: Option<(usize, usize, Instant)>,
    /// When the list of pads was last scrolled.
    pub scrolled: Option<Instant>,
    /// What the bars under the grid show and draw.
    pub lane: StepLane,
}

/// What the bars under the drum grid show and draw, picked by the tabs beside them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum StepLane {
    #[default]
    Velocity,
    /// How likely a step plays on a pass.
    Chance,
    /// How many even hits it plays in the step (a ratchet).
    Repeats,
    /// How early or late it plays, off the grid.
    Nudge,
}

impl StepLane {
    fn name(self) -> &'static str {
        match self {
            Self::Velocity => tr("Velocity"),
            Self::Chance => tr("Chance"),
            Self::Repeats => tr("Repeats"),
            Self::Nudge => tr("Nudge"),
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Velocity => {
                tr("Velocity: how hard each step of the chosen pad is hit [Drag] draw")
            }
            Self::Chance => tr("Chance: how likely each step plays on a pass [Drag] draw"),
            Self::Repeats => {
                tr("Repeats: how many even hits each step plays in its length [Drag] draw")
            }
            Self::Nudge => tr("Nudge: how early (down) or late (up) each step plays [Drag] draw"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Velocity => msg("Set Velocity"),
            Self::Chance => msg("Set Chance"),
            Self::Repeats => msg("Set Repeats"),
            Self::Nudge => msg("Nudge Steps"),
        }
    }

    /// The bar's share of the lane for a step, 0 to 1 (Nudge: 0.5 is on the grid).
    fn share(self, mark: StepMark) -> f32 {
        match self {
            Self::Velocity => f32::from(mark.velocity) / 127.0,
            Self::Chance => f32::from(mark.chance) / 100.0,
            Self::Repeats => {
                f32::from(mark.ratchet - 1) / f32::from(justice_core::model::MAX_RATCHET - 1)
            }
            Self::Nudge => {
                (mark.offset as f32 / justice_core::model::MAX_NOTE_OFFSET as f32 + 1.0) / 2.0
            }
        }
    }

    /// Sets a note's value for this lane from a level, 0 to [`LEVELS`] up the lane.
    fn set(self, note: &mut Note, level: u8) {
        let share = f32::from(level) / f32::from(LEVELS);
        match self {
            Self::Velocity => note.velocity = (1.0 + 126.0 * share).round() as u8,
            Self::Chance => note.chance = (100.0 * share).round() as u8,
            Self::Repeats => {
                note.ratchet =
                    1 + (share * f32::from(justice_core::model::MAX_RATCHET - 1)).round() as u8;
            }
            Self::Nudge => {
                let most = justice_core::model::MAX_NOTE_OFFSET as f32;
                let offset = ((share * 2.0 - 1.0) * most).round() as i32;
                // Near the middle is on the grid: it is easy to find again.
                note.offset = if offset.abs() < NUDGE_SNAP { 0 } else { offset };
            }
        }
    }
}

/// Levels a drawn lane is measured in, bottom to top.
const LEVELS: u8 = 254;
/// A nudge closer to the grid than this, ticks, is drawn back onto it.
const NUDGE_SNAP: i32 = 10;

/// What a set step holds besides being on: its loudest hit's velocity, chance, repeats and
/// nudge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StepMark {
    velocity: u8,
    chance: u8,
    ratchet: u8,
    offset: i32,
}

/// The help bar's text over the steps, as `press_step`, `sweep_step` and `scroll_step` do.
const STEPS_HELP: &str = msg(
    "Steps [Click] set or clear [Drag] several [Scroll] velocity [Right-click] fill or shift \
     the row",
);

/// The radius of the mark of an empty step, and of one that begins a beat.
const MARK: f32 = 1.5;
const BEAT_MARK: f32 = 2.25;

/// The ticks in a beat as a musician counts it, for the grid's shading and labels only: in
/// compound time (6/8, 9/8, 12/8) a beat is a dotted quarter, three of the denominator's
/// `per_beat`; elsewhere (3/8, 5/8, 7/8, 3/4, 4/4) it is `per_beat`.
fn counted_beat(numerator: u8, denominator: u8, per_beat: u64) -> u64 {
    if denominator == 8 && numerator > 3 && numerator.is_multiple_of(3) {
        per_beat * 3
    } else {
        per_beat
    }
}

/// Where a counted beat begins in a pattern: ticks from its start, the bar counted from the
/// one it starts in, and the beat of that bar, both from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BeatMark {
    pub tick: u64,
    pub bar: u64,
    pub beat: u64,
    /// How many counted beats its bar has.
    pub beats: u64,
}

/// The counted beats in `length` ticks from tick `offset` of `map`, each bar in its own
/// signature.
pub(crate) fn beat_marks(map: &justice_core::TempoMap, offset: u64, length: u64) -> Vec<BeatMark> {
    let first = map.bar_beat(offset).bar;
    let end = offset + length;
    let mut marks = Vec::new();
    let mut bar = first;
    loop {
        let start = map.bar_start(bar);
        if start >= end {
            return marks;
        }
        let signature = map.signature_at(start);
        let per_beat = counted_beat(
            signature.numerator(),
            signature.denominator(),
            map.beat_length_at(start),
        )
        .max(1);
        let ticks = signature.ticks_per_bar().max(1);
        let beats = ticks.div_ceil(per_beat);
        for beat in 0..beats {
            let at = start + beat * per_beat;
            if (offset..end).contains(&at) {
                marks.push(BeatMark {
                    tick: at - offset,
                    bar: bar - first + 1,
                    beat: beat + 1,
                    beats,
                });
            }
        }
        bar += 1;
    }
}

/// The width of a character of the ruler's labels, with room to spare.
const LABEL_CHAR: f32 = 6.5;

/// Number of steps of `step` ticks a clip shows, at least one.
fn step_count(length: u64, step: u64) -> usize {
    length.div_ceil(step).max(1) as usize
}

/// How wide each of `steps` steps is in a view `view` wide: shared out, but never less
/// than [`MIN_STEP`].
fn step_width(view: f32, steps: usize) -> f32 {
    (view.max(1.0) / steps.max(1) as f32).max(MIN_STEP)
}

/// How far the steps can scroll in a view `view` wide: 0 while they all fit.
fn scroll_room(view: f32, steps: usize) -> f32 {
    (step_width(view, steps) * steps.max(1) as f32 - view).max(0.0)
}

/// The step under `x` in a view `width` wide scrolled by `scroll`, the nearest one off its
/// ends.
fn step_under(x: f32, width: f32, steps: usize, scroll: f32) -> usize {
    let at = ((x + scroll) / step_width(width, steps)).floor().max(0.0) as usize;
    at.min(steps.saturating_sub(1))
}

/// Where the view goes while playing with the playhead `at` pixels into the steps: a page
/// on when it leaves the view, unless the user has just scrolled.
fn follow(scroll: f32, at: f32, view: f32, steps: usize, just_scrolled: bool) -> f32 {
    let room = scroll_room(view, steps);
    if just_scrolled || room <= 0.0 || (scroll..scroll + view).contains(&at) {
        return scroll.clamp(0.0, room);
    }
    ((at / view.max(1.0)).floor() * view).clamp(0.0, room)
}

/// The level (0 to [`LEVELS`]) at `y` in a lane `height` high.
fn level_at(y: f32, height: f32) -> u8 {
    let part = 1.0 - (y - VELOCITY_INSET) / (height - 2.0 * VELOCITY_INSET).max(1.0);
    (f32::from(LEVELS) * part.clamp(0.0, 1.0)).round() as u8
}

/// Notes in a step's cell, by index.
fn in_cell(notes: &[Note], pitch: u8, at: usize, step: u64) -> impl Iterator<Item = usize> + '_ {
    let start = at as u64 * step;
    notes.iter().enumerate().filter_map(move |(index, note)| {
        (note.pitch == pitch && (start..start + step).contains(&note.start_tick)).then_some(index)
    })
}

/// What each step of each pad shows: its loudest note's velocity, chance, repeats and nudge.
fn step_marks(clip: &MidiClip, drums: &DrumSettings, step: u64) -> Vec<Vec<Option<StepMark>>> {
    let steps = step_count(clip.length_ticks, step);
    let mut grid = vec![vec![None; steps]; drums.pads.len()];
    for note in clip.notes.iter() {
        let Some(pad) = drums.pad_for(note.pitch) else {
            continue;
        };
        if let Some(cell) = grid[pad].get_mut((note.start_tick / step) as usize) {
            if cell.is_some_and(|mark: StepMark| mark.velocity >= note.velocity) {
                continue;
            }
            *cell = Some(StepMark {
                velocity: note.velocity,
                chance: note.chance,
                ratchet: note.ratchet.max(1),
                offset: note.offset,
            });
        }
    }
    grid
}

/// What a pad plays: its file's name, or the built-in sound.
fn sound_name(pad: &DrumPad) -> SharedString {
    match &pad.sample {
        Some(path) => std::path::Path::new(path)
            .file_name()
            .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned())
            .into(),
        None => tr_format!("Built-in {sound}", sound = tr(pad.sound.name())).into(),
    }
}

/// A small text button of the editor.
pub(crate) fn tool(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    lit: bool,
) -> Stateful<Div> {
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(20.0))
        .px(px(7.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(if lit { t.accent } else { t.control })
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if lit { t.on_accent } else { t.text })
        .whitespace_nowrap()
        .cursor_pointer()
        .when(!lit, |button| button.hover(move |style| style.bg(hover)))
        .child(label.into())
}

/// A button that opens a menu.
fn menu_tool(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: &'static str,
    label: impl Into<SharedString>,
    kind: MenuKind,
    open: Option<MenuKind>,
) -> Stateful<Div> {
    tool(t, id, label, false)
        .when(open == Some(kind), |button| {
            button.bg(widgets::menu_open(t))
        })
        .child(crate::icons::icon(Icon::ChevronDown, 10.0, t.text_muted))
        .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
            this.toggle_menu(kind, event, window, cx);
        }))
}

/// Text on one line, ending in "…" where its box does.
fn one_line(text: SharedString) -> Div {
    div()
        .flex()
        .min_w(px(0.0))
        .h(px(18.0))
        .child(widgets::line(text))
}

fn caption(t: &Theme, text: &'static str) -> Div {
    div()
        .flex_none()
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .whitespace_nowrap()
        .child(text)
}

/// How a step looks before anything is set in it.
#[derive(Clone, Copy)]
struct Cell {
    empty: Rgba,
    beat: bool,
    bar: bool,
}

/// One drum pattern, as drawn.
struct Editor<'a> {
    t: &'a Theme,
    ws: &'a WorkspaceHandle,
    props: &'a SequencerProps,
    index: usize,
    track: TrackId,
    clip: &'a MidiClip,
    drums: &'a DrumSettings,
    pad: usize,
    color: Rgba,
}

impl Editor<'_> {
    fn project(&self) -> &Project {
        &self.props.project
    }

    fn view(&self) -> AnyElement {
        let (t, ws) = (self.t, self.ws);
        let step = self.props.step.ticks();
        let grid = step_marks(self.clip, self.drums, step);
        let marks = self.beats();
        // Whether a beat, or a bar, begins within a step.
        let begins = |tick: u64, bars_only: bool| {
            let from = marks.partition_point(|mark| mark.tick < tick);
            marks[from..]
                .iter()
                .take_while(|mark| mark.tick < tick + step)
                .any(|mark| !bars_only || mark.beat == 1)
        };
        let cells: Rc<Vec<Cell>> = Rc::new(
            (0..step_count(self.clip.length_ticks, step))
                .map(|at| {
                    let tick = at as u64 * step;
                    let beat = begins(tick, false);
                    Cell {
                        // Beats are found by their stronger marks.
                        empty: if beat {
                            t.text_muted
                        } else {
                            t.knob_track(t.panel)
                        },
                        beat,
                        bar: begins(tick, true),
                    }
                })
                .collect(),
        );
        let chosen = grid[self.pad].clone();
        let list = self.props.list.0.clone();
        // The pads, and "+ Pad" while there is room for one: as tall as they are, taller
        // with the dock, and less, scrolling, in a low one.
        let pads = self.drums.pads.len();
        let add = if pads < MAX_DRUM_PADS {
            ROW_HEIGHT + ROW_GAP
        } else {
            0.0
        };
        let tall = |row: f32| px(pads as f32 * (row + ROW_GAP) + add + ROW_GAP);
        let mut room = div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink()
            .flex_basis(tall(ROW_HEIGHT))
            .min_h(px(0.0))
            .max_h(tall(ROW_MOST));
        room.style().flex_grow = Some(PADS_SHARE);
        div()
            .id("drum-editor")
            .flex()
            .flex_col()
            .size_full()
            .on_mouse_up(
                MouseButton::Left,
                ws.listener(|this, _, _, cx| this.end_step_paint(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                ws.listener(|this, _, _, cx| this.end_step_paint(cx)),
            )
            .child(self.tools())
            .child(self.ruler(&marks))
            .child(
                room.child(
                    canvas(move |b, _, _| list.set(Some(b)), |_, (), _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .child(
                    div()
                        .id("drum-pads")
                        .flex()
                        .flex_col()
                        .size_full()
                        .overflow_y_scroll()
                        .on_scroll_wheel(ws.listener(|this, _: &ScrollWheelEvent, _, _| {
                            this.sequencer.steps.scrolled = Some(Instant::now());
                        }))
                        .children(
                            grid.into_iter()
                                .enumerate()
                                .map(|(pad, row)| self.row(pad, row, Rc::clone(&cells))),
                        )
                        .when(self.drums.pads.len() < MAX_DRUM_PADS, |list| {
                            list.child(self.add_row())
                        }),
                ),
            )
            .child(self.lane(chosen))
            .child(self.fields())
            .into_any_element()
    }

    /// Where the pattern's counted beats begin, in the bars the piano roll counts it in: its
    /// own, or the song's where a signature of another length is on its way.
    fn beats(&self) -> Vec<BeatMark> {
        let (start, length) = (self.clip.start_tick, self.clip.length_ticks.max(1));
        let (map, offset) = crate::piano_roll::clip_meter(self.project(), (start, start + length));
        beat_marks(&map, offset, length)
    }

    /// The bar over the grid: kit, step size, length and swing.
    fn tools(&self) -> Div {
        let (t, ws, open) = (self.t, self.ws, self.props.open_menu);
        let map = self.project().tempo_map();
        let start = self.clip.start_tick;
        let bars = PATTERN_BARS.into_iter().map(|bars| {
            let lit = self.clip.length_ticks == map.bars_from(start, bars);
            tool(t, ("pattern-bars", bars as usize), bars.to_string(), lit)
                .help(tr(
                    "Length: how many bars the pattern has. Steps past a shorter end are kept, \
                     and come back when it is longer",
                ))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_pattern_bars(bars, cx);
                }))
        });
        let swing = self.clip.swing;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(TOOLS_HEIGHT))
            .px(px(8.0))
            .overflow_hidden()
            .child(
                menu_tool(t, ws, "drum-kit", tr("Kit"), MenuKind::DrumKit, open).help(tr(
                    "Kit: loads a folder of drum samples onto the pads, each on the pad of its \
                     sound; the pattern stays",
                )),
            )
            .child(div().w(px(6.0)).flex_none())
            .child(caption(t, tr("Step")))
            .child(
                menu_tool(
                    t,
                    ws,
                    "drum-step",
                    self.props.step.label(),
                    MenuKind::DrumStep,
                    open,
                )
                .help(tr(
                    "Step: how long one step of the grid is. What is set stays where it is",
                )),
            )
            .child(div().w(px(6.0)).flex_none())
            .child(caption(t, tr("Bars")))
            .children(bars)
            .child(
                tool(t, "double-pattern", tr("Double"), false)
                    .help(tr(
                        "Double: makes the pattern twice as long, the second half a copy of the \
                         first",
                    ))
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.double_pattern(cx))),
            )
            .child(
                tool(t, "fill-steps", tr("Fill"), false)
                    .help(tr(
                        "Fill: sets the chosen pad's row every so many steps, or shifts it round \
                         [Click] open the Fill Steps panel",
                    ))
                    .on_click(
                        ws.listener(|this, _: &ClickEvent, _, cx| this.toggle_fill_panel(cx)),
                    ),
            )
            .child(div().w(px(6.0)).flex_none())
            .child(caption(t, tr("Swing")))
            .child(
                tool(
                    t,
                    "drum-swing",
                    format!("{:.0}%", swing.amount * 100.0),
                    false,
                )
                .min_w(px(42.0))
                .justify_center()
                .help(tr(
                    "Swing: plays every other step late, for a looser beat [Drag] adjust \
                     [Double-click] straight",
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    ws.listener(|this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.press_swing(event.position, event.click_count, cx);
                    }),
                ),
            )
            .child(
                tool(
                    t,
                    "drum-swing-step",
                    tr_format!(
                        "on {step}",
                        step = match swing.step {
                            SwingStep::Sixteenth => "1/16",
                            SwingStep::Eighth => "1/8",
                        }
                    ),
                    false,
                )
                .text_color(t.text_muted)
                .help(tr(
                    "Swing step: whether the swing moves every other 1/16 or every other 1/8 \
                     [Click] change",
                ))
                .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.toggle_swing_step(cx))),
            )
    }

    /// Bar and beat numbers over the steps.
    fn ruler(&self, marks: &[BeatMark]) -> Div {
        let t = self.t;
        let length = self.clip.length_ticks.max(1);
        // The grid ends with its last whole step, which may be past the clip's end.
        let step = self.props.step.ticks();
        let shown = step_count(length, step) as u64 * step;
        let cell = self.props.bounds.0.clone();
        // Where a tick is over the steps, as they are scrolled; shared out before the
        // steps have been laid out.
        let steps = step_count(length, step);
        let view = self.props.bounds.0.get().map(|b| f32::from(b.size.width));
        let scroll = self.props.scroll_x;
        let place = move |tick: u64| match view {
            Some(view) => gpui::DefiniteLength::from(px(tick as f32 / step as f32
                * step_width(view, steps)
                - scroll)),
            None => relative(tick as f32 / shown as f32),
        };
        let label_width = match view {
            Some(view) => gpui::DefiniteLength::from(px(step_width(view, steps))),
            None => relative(1.0 / steps as f32),
        };
        // As many labels as there is room for; none before the steps are laid out.
        let width = view.map_or(0.0, |view| step_width(view, steps));
        let places: Vec<_> = marks
            .iter()
            .map(|mark| crate::beat_labels::Place {
                x: (mark.tick as f32 / step as f32 + 0.5) * width,
                bar: mark.bar,
                beat: mark.beat,
                beats: mark.beats,
            })
            .collect();
        let marks: Vec<_> =
            crate::beat_labels::fit(&places, LABEL_CHAR, crate::beat_labels::Anchor::Centre)
                .into_iter()
                .map(|label| (marks[label.index].tick, label.text, label.bar))
                .collect();
        let ws = self.ws;
        div()
            .flex()
            .flex_none()
            .h(px(RULER_HEIGHT))
            .pr(px(RIGHT))
            .child(div().flex_none().w(px(HEADER_WIDTH)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |b, window, _| {
                                cell.set(Some(b));
                                // The ruler was placed with the width of the last layout: at
                                // another width (a resized window or dock) the labels would
                                // stand off their steps, so this region is drawn again.
                                if view != Some(f32::from(b.size.width)) {
                                    window.request_animation_frame();
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_scroll_wheel(ws.listener(|this, event: &ScrollWheelEvent, _, cx| {
                        this.scroll_steps_sideways(event, cx);
                    }))
                    .children(marks.into_iter().map(|(tick, label, bar)| {
                        div()
                            .absolute()
                            // Over the middle of its step, where the dot is.
                            .left(place(tick))
                            .w(label_width)
                            .flex()
                            .justify_center()
                            .whitespace_nowrap()
                            .bottom(px(1.0))
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(if bar { t.text } else { t.text_muted })
                            .child(label)
                    })),
            )
    }

    /// A pad: what it is on the left, its steps on the right.
    fn row(&self, pad: usize, row: Vec<Option<StepMark>>, cells: Rc<Vec<Cell>>) -> Stateful<Div> {
        let (t, ws, index) = (self.t, self.ws, self.index);
        let accent = t.accent;
        let heard = self.drums.audible(pad);
        let step_ticks = self.props.step.ticks();
        div()
            .id(("drum-row", pad))
            .relative()
            .flex()
            .flex_grow()
            .flex_shrink_0()
            .flex_basis(px(ROW_HEIGHT))
            .max_h(px(ROW_MOST))
            .mb(px(ROW_GAP))
            .pr(px(RIGHT))
            .drag_over::<Dragged>(move |style, dragged, _, _| match dragged {
                Dragged::Sample(_) => style.bg(Rgba { a: 0.25, ..accent }),
                Dragged::Plugin(_) | Dragged::Hosted(_) | Dragged::Midi(_) => style,
            })
            .on_drop(ws.listener(move |this, dragged: &Dragged, _, cx| {
                if let Dragged::Sample(sample) = dragged {
                    this.set_pad_sample(index, pad, sample, cx);
                    this.choose_pad(pad, cx);
                }
            }))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(Rgba { a: 0.25, ..accent }))
            .on_drop(ws.listener(move |this, paths: &ExternalPaths, _, cx| {
                if let Some(sample) = this.first_dropped_sample(paths.paths(), cx) {
                    this.set_pad_sample(index, pad, &sample, cx);
                    this.choose_pad(pad, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                ws.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.choose_pad(pad, cx);
                    this.open_menu_at(MenuKind::DrumPad(pad), event.position, window, cx);
                }),
            )
            .child(self.header(pad, heard))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .help(tr(STEPS_HELP))
                    .on_mouse_down(
                        MouseButton::Left,
                        ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.press_step(pad, event.position, cx);
                        }),
                    )
                    .on_mouse_move(ws.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.sweep_step(pad, event.position, cx);
                        }
                    }))
                    .on_scroll_wheel(ws.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                        // Sideways (Shift+wheel, a trackpad) scrolls the steps; a plain wheel
                        // over a set step sets its velocity.
                        if this.scroll_steps_sideways(event, cx) {
                            return;
                        }
                        let delta = event.delta.pixel_delta(px(20.0)).y;
                        if delta != px(0.0) {
                            let notches = if delta > px(0.0) { 1 } else { -1 };
                            this.scroll_step(pad, event.position, notches, cx);
                        }
                    }))
                    .overflow_hidden()
                    .child(steps_canvas(
                        row,
                        cells,
                        (self.color, t.border, t.text),
                        (heard, self.props.scroll_x),
                        (step_ticks, self.props.lane),
                    )),
            )
    }

    /// A pad's button, name, sound, mute, solo and level.
    fn header(&self, pad: usize, heard: bool) -> Div {
        let (t, ws, index) = (self.t, self.ws, self.index);
        let settings = &self.drums.pads[pad];
        let pitch = settings.pitch;
        let lit = self.props.pressed & (1 << pitch) != 0;
        let chosen = pad == self.pad;
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        let ink = match (heard, chosen) {
            (false, _) => t.text_disabled,
            (true, true) => t.text,
            (true, false) => t.text_muted,
        };
        let play = div()
            .id(("pad-play", pad))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(if lit { self.color } else { t.control })
            .cursor_pointer()
            .when(!lit, |button| button.hover(move |style| style.bg(hover)))
            .help(tr("Play: press to hear this pad"))
            .child(crate::icons::icon(
                Icon::Play,
                10.0,
                if lit { t.on_accent } else { t.text_muted },
            ))
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.choose_pad(pad, cx);
                    this.audition_on(Some(index), Some(pitch));
                    cx.notify();
                }),
            );
        let name = match &self.props.renaming {
            Some((renamed, typed)) if *renamed == pad => div()
                .flex_1()
                .min_w(px(0.0))
                .px(px(4.0))
                .child(crate::arrangement::rename_field(
                    t,
                    typed,
                    &self.props.field_bounds,
                    18.0,
                ))
                .into_any_element(),
            _ => div()
                .id(("pad-name", pad))
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .help(tr(
                    "Pad: drop a sample on it to play that [Click] choose [Double-click] \
                     rename [Right-click] more",
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.finish_text(true, cx);
                        if event.click_count >= 2 {
                            this.rename_pad(pad, cx);
                        } else {
                            this.choose_pad(pad, cx);
                        }
                    }),
                )
                .child(
                    one_line(settings.name.clone().into())
                        .flex_1()
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(ink)
                        .when(chosen, |name| name.font_weight(FontWeight::SEMIBOLD)),
                )
                .child(
                    one_line(match settings.sample {
                        Some(_) => sound_name(settings),
                        // No room for "Built-in" here; the field below the grid has it.
                        // Nor anything to add when the pad is named after it.
                        None if settings.name == settings.sound.name() => SharedString::default(),
                        None => tr(settings.sound.name()).into(),
                    })
                    .flex_none()
                    .w(px(72.0))
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(if heard {
                        t.text_muted
                    } else {
                        t.text_disabled
                    }),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .w(px(HEADER_WIDTH))
            .h_full()
            .pl(px(6.0))
            .pr(px(8.0))
            // The chosen pad is marked as a selected row is elsewhere.
            .border_l_2()
            .border_color(if chosen { t.accent } else { t.panel })
            .when(chosen, |row| {
                row.bg(widgets::mix_over(t.panel, t.accent, 0.16))
            })
            .child(play)
            .child(name)
            .child(
                widgets::chip(("pad-mute", pad), t, "M", settings.mute, t.meter_warn)
                    .size(px(18.0))
                    .cursor_pointer()
                    .help(tr("Mute: silences this pad"))
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        this.mute_pad(pad, cx);
                    })),
            )
            .child(
                widgets::chip(("pad-solo", pad), t, "S", settings.solo, t.accent)
                    .size(px(18.0))
                    .cursor_pointer()
                    .help(tr("Solo: only this kit's soloed pads are heard"))
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        this.solo_pad(pad, cx);
                    })),
            )
            .child(controls::slider(
                t,
                ws,
                self.project(),
                Param::Drum(self.track, pad as u8, DrumParam::Level),
                48.0,
            ))
    }

    /// Under the last pad: a click adds one, a sample dropped here becomes one.
    fn add_row(&self) -> Stateful<Div> {
        let (t, ws, index) = (self.t, self.ws, self.index);
        let (hover, accent) = (t.control, t.accent);
        div()
            .id("add-pad")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(ROW_HEIGHT))
            .w(px(HEADER_WIDTH))
            .pl(px(12.0))
            .rounded(theme::RADIUS_SMALL)
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text_muted)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(crate::icons::icon(Icon::Plus, 11.0, t.text_muted))
            .child(tr("Pad"))
            .help(tr(
                "Add a pad: drop a sample here for a pad that plays it [Click] an empty one",
            ))
            .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.add_pad(cx)))
            .drag_over::<Dragged>(move |style, dragged, _, _| match dragged {
                Dragged::Sample(_) => style.bg(Rgba { a: 0.25, ..accent }),
                Dragged::Plugin(_) | Dragged::Hosted(_) | Dragged::Midi(_) => style,
            })
            .on_drop(ws.listener(move |this, dragged: &Dragged, _, cx| {
                if let Dragged::Sample(sample) = dragged {
                    this.add_sample_pad(index, sample, cx);
                }
            }))
    }

    /// The chosen pad's steps as bars, a value each (the tab picks which: velocity, chance,
    /// repeats or nudge), drawn with the pointer; the tabs and the pad's name at its left.
    fn lane(&self, row: Vec<Option<StepMark>>) -> Div {
        let (t, ws) = (self.t, self.ws);
        let cell = self.props.velocities.0.clone();
        let color = self.color;
        let ground = t.canvas;
        let middle_line = t.border;
        let scroll = self.props.scroll_x;
        let lane = self.props.lane;
        let empty = row.iter().all(Option::is_none);
        let name: SharedString = self
            .drums
            .pads
            .get(self.pad)
            .map(|pad| pad.name.clone().into())
            .unwrap_or_default();
        let tab = |which: StepLane| {
            let on = which == lane;
            let hover = t.control;
            div()
                .id(("step-lane", which as usize))
                .flex()
                .items_center()
                .justify_center()
                .w(px(64.0))
                .h(px(20.0))
                .rounded(theme::RADIUS_SMALL)
                .text_size(crate::theme::FONT_TEXT)
                .cursor_pointer()
                .when(on, |tab| {
                    tab.bg(Rgba {
                        a: 0.18,
                        ..t.accent
                    })
                    .text_color(t.accent)
                })
                .when(!on, |tab| {
                    tab.bg(Rgba { a: 0.05, ..t.text })
                        .text_color(t.text_muted)
                        .hover(move |style| style.bg(hover))
                })
                .child(which.name())
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.sequencer.steps.lane = which;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_grow()
            .flex_shrink_0()
            .flex_basis(px(VELOCITY_HEIGHT))
            .max_h(px(VELOCITY_MOST))
            .pr(px(RIGHT))
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(HEADER_WIDTH))
                    .px(px(12.0))
                    .py(px(6.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(tab(StepLane::Velocity))
                            .child(tab(StepLane::Chance)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(tab(StepLane::Repeats))
                            .child(tab(StepLane::Nudge)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .whitespace_nowrap()
                            .child(name),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_hidden()
                    .help(lane.help())
                    .on_scroll_wheel(ws.listener(|this, event: &ScrollWheelEvent, _, cx| {
                        this.scroll_steps_sideways(event, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        ws.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.sequencer.steps.drawing = None;
                            this.draw_lane(event.position, cx);
                        }),
                    )
                    .on_mouse_move(ws.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left)
                            && this.sequencer.steps.drawing.is_some()
                        {
                            this.draw_lane(event.position, cx);
                        }
                    }))
                    .child(
                        canvas(
                            move |b, _, _| cell.set(Some(b)),
                            move |b, (), window, _| {
                                window.paint_quad(fill(b, ground));
                                let room = f32::from(b.size.height) - 2.0 * VELOCITY_INSET;
                                let foot = f32::from(b.size.height) - VELOCITY_INSET;
                                let middle = foot - room / 2.0;
                                if lane == StepLane::Nudge {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            b.origin + point(px(0.0), px(middle.floor())),
                                            size(b.size.width, px(1.0)),
                                        ),
                                        middle_line,
                                    ));
                                }
                                for (at, mark) in row.iter().enumerate() {
                                    let Some(mark) = mark else { continue };
                                    let share = lane.share(*mark).clamp(0.0, 1.0);
                                    let (left, width) = step_span(&b, at, row.len(), scroll);
                                    let bar = width.clamp(2.0, 14.0);
                                    let (top, height) = if lane == StepLane::Nudge {
                                        let y = foot - share * room;
                                        (y.min(middle), (y - middle).abs().max(2.0))
                                    } else {
                                        let height = (share * room).max(2.0);
                                        (foot - height, height)
                                    };
                                    window.paint_quad(
                                        fill(
                                            Bounds::new(
                                                b.origin
                                                    + point(
                                                        px(left + (width - bar) / 2.0),
                                                        px(top),
                                                    ),
                                                size(px(bar), px(height)),
                                            ),
                                            color,
                                        )
                                        .corner_radii(px(1.5)),
                                    );
                                }
                            },
                        )
                        .size_full(),
                    )
                    .when(empty, |lane| {
                        lane.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(crate::theme::FONT_TEXT)
                                .text_color(t.text_muted)
                                .child(tr("Set a step above to see and draw how it plays")),
                        )
                    }),
            )
    }

    /// The chosen pad's sound: level, tune, decay, pan, choke group and sample.
    fn fields(&self) -> Div {
        let (t, ws, pad) = (self.t, self.ws, self.pad);
        let settings = &self.drums.pads[pad];
        let field = |label: &'static str, param: DrumParam, format: fn(f64) -> String| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .child(caption(t, label))
                .child(
                    controls::value_text(
                        ws,
                        self.project(),
                        Param::Drum(self.track, pad as u8, param),
                        format,
                    )
                    .px(px(6.0))
                    .py(px(2.0))
                    .min_w(px(50.0))
                    .rounded(theme::RADIUS_SMALL)
                    .bg(t.control)
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text),
                )
        };
        let choke = settings
            .choke
            .map_or_else(|| tr("None").to_owned(), |group| group.to_string());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.0))
            .h(px(FIELDS_HEIGHT))
            .px(px(12.0))
            .overflow_hidden()
            .border_t_1()
            .border_color(t.border)
            .child(
                one_line(settings.name.clone().into())
                    .flex_none()
                    .w(px(96.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text),
            )
            .child(field(tr("Level"), DrumParam::Level, |v| {
                format::decibels(v as f32)
            }))
            .child(field(tr("Tune"), DrumParam::Tune, |v| {
                format!("{v:+.1} st")
            }))
            .child(field(tr("Decay"), DrumParam::Decay, |v| {
                format!("{:.0}%", v * 100.0)
            }))
            .child(field(tr("Pan"), DrumParam::Pan, |v| format::pan(v as f32)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .child(caption(t, tr("Choke")))
                    .child(
                        menu_tool(
                            t,
                            ws,
                            "drum-choke",
                            choke,
                            MenuKind::DrumChoke(pad),
                            self.props.open_menu,
                        )
                        .help(tr(
                            "Choke group: a hit cuts off the other pads of its group, as a closed \
                             hat does an open one",
                        )),
                    ),
            )
            .child(self.sample_field(pad))
    }

    /// The chosen pad's sample, with a cross that takes it off.
    fn sample_field(&self, pad: usize) -> Div {
        let (t, ws, index) = (self.t, self.ws, self.index);
        let settings = &self.drums.pads[pad];
        let hover = t.text;
        div()
            .flex()
            .flex_1()
            .items_center()
            .min_w(px(0.0))
            .gap(px(5.0))
            .child(caption(t, tr("Sound")))
            .child(
                one_line(sound_name(settings))
                    .flex_1()
                    .max_w(px(160.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text),
            )
            .when(settings.sample.is_some(), |line| {
                line.child(
                    div()
                        .id("pad-clear-sample")
                        .flex_none()
                        .px(px(4.0))
                        .cursor_pointer()
                        .text_color(t.text_muted)
                        .hover(move |style| style.text_color(hover))
                        .child("×")
                        .help(tr(
                            "Take the sample off: the pad plays its built-in sound again",
                        ))
                        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                            this.clear_pad_sample(index, pad, cx);
                        })),
                )
            })
    }
}

/// Where step `at` of `steps` lies in `bounds` scrolled by `scroll`: its left, from theirs,
/// and its width.
fn step_span(bounds: &Bounds<Pixels>, at: usize, steps: usize, scroll: f32) -> (f32, f32) {
    let width = step_width(f32::from(bounds.size.width), steps);
    (at as f32 * width - scroll, width)
}

/// How large a step's dot is: its area grows with the velocity, up to what its cell holds.
fn dot_radius(velocity: u8, width: f32, height: f32) -> f32 {
    let most = (width.min(height) / 2.0 - 1.0).min(16.0);
    most * (0.3 + 0.7 * f32::from(velocity) / 127.0).sqrt()
}

/// How large an empty step's mark is: smaller where the steps are narrow, and larger with
/// the dots in tall rows.
fn mark_radius(beat: bool, width: f32, height: f32) -> f32 {
    let grown = (width.min(height) / ROW_HEIGHT).clamp(1.0, 1.8);
    (if beat { BEAT_MARK } else { MARK } * grown).min(width / 6.0)
}

/// A pad's steps: dots that grow with the velocity, small marks where there is none. They show
/// one thing at a time, what the open tab is about: with Chance, a step with a chance under 100
/// is a box filled from below as far, with its percent; with Repeats, one with
/// several hits is that many thin bars; with Nudge, one off the grid sits off its place, a line
/// back to it. One that is not heard is drawn faintly.
fn steps_canvas(
    row: Vec<Option<StepMark>>,
    cells: Rc<Vec<Cell>>,
    (color, line, text): (Rgba, Rgba, Rgba),
    (heard, scroll): (bool, f32),
    (step_ticks, lane): (u64, StepLane),
) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            let font = window.text_style().font();
            let faint = |ink: Rgba| Rgba {
                a: ink.a * if heard { 1.0 } else { SILENT },
                ..ink
            };
            for (at, (mark, cell)) in row.iter().zip(cells.iter()).enumerate() {
                let (left, width) = step_span(&bounds, at, row.len(), scroll);
                if left + width < 0.0 || left > f32::from(bounds.size.width) {
                    continue;
                }
                let height = f32::from(bounds.size.height);
                let origin = bounds.origin + point(px(left), px(0.0));
                if cell.bar && at > 0 {
                    window.paint_quad(fill(
                        Bounds::new(
                            origin - point(px(1.0), px(1.0)),
                            size(px(2.0), bounds.size.height + px(ROW_GAP)),
                        ),
                        line,
                    ));
                }
                let Some(mark) = mark else {
                    let center = origin + point(px(width / 2.0), px(height / 2.0));
                    let radius = mark_radius(cell.beat, width, height);
                    window.paint_quad(widgets::disc(center, radius, faint(cell.empty)));
                    continue;
                };
                // Only what the open tab is about; the rest is played all the same.
                let mark = StepMark {
                    velocity: mark.velocity,
                    chance: if lane == StepLane::Chance {
                        mark.chance
                    } else {
                        100
                    },
                    ratchet: if lane == StepLane::Repeats {
                        mark.ratchet
                    } else {
                        1
                    },
                    offset: if lane == StepLane::Nudge {
                        mark.offset
                    } else {
                        0
                    },
                };
                // Nudged: off its place by its share of the step, a line back to it.
                let shift = (mark.offset as f32 / step_ticks.max(1) as f32 * width)
                    .clamp(-width / 2.0, width / 2.0);
                let center_x = width / 2.0 + shift;
                if mark.offset != 0 {
                    let (from, to) = (center_x.min(width / 2.0), center_x.max(width / 2.0));
                    window.paint_quad(fill(
                        Bounds::new(
                            origin + point(px(from), px(height / 2.0 - 0.5)),
                            size(px(to - from), px(1.0)),
                        ),
                        faint(text),
                    ));
                }
                let strength = 0.45 + 0.55 * f32::from(mark.velocity) / 127.0;
                if mark.chance < 100 {
                    let block = Bounds::new(
                        origin + point(px(center_x - width / 2.0 + 2.0), px(3.0)),
                        size(px((width - 4.0).max(2.0)), px((height - 6.0).max(2.0))),
                    );
                    let under = faint(color);
                    window.paint_quad(gpui::quad(
                        block,
                        px(3.0),
                        Rgba {
                            a: under.a * 0.28,
                            ..under
                        },
                        px(1.0),
                        under,
                        gpui::BorderStyle::default(),
                    ));
                    let empty = block.size.height * (1.0 - f32::from(mark.chance) / 100.0);
                    let filled = Bounds::new(
                        block.origin + point(px(0.0), empty),
                        size(block.size.width, block.size.height - empty),
                    );
                    window
                        .with_content_mask(Some(gpui::ContentMask { bounds: filled }), |window| {
                            window.paint_quad(fill(block, under).corner_radii(px(3.0)))
                        });
                    if width >= 28.0 && height >= 14.0 {
                        widgets::paint_text(
                            window,
                            cx,
                            &format!("{}%", mark.chance),
                            &font,
                            crate::theme::FONT_SMALL,
                            text,
                            point(
                                block.origin.x + block.size.width / 2.0,
                                block.origin.y + (block.size.height - px(12.0)) / 2.0,
                            ),
                            widgets::Align::Center,
                        );
                    }
                } else if mark.ratchet > 1 {
                    let count = f32::from(mark.ratchet);
                    // Further from the next step than its bars are from each other.
                    let room = (width - 2.0 * (width * 0.12).clamp(2.0, 6.0)).max(2.0);
                    let gap = if room / count >= 4.0 { 2.0 } else { 1.0 };
                    let bar = ((room - gap * (count - 1.0)) / count).max(1.0);
                    let tall = (height - 6.0) * strength.max(0.5);
                    for hit in 0..mark.ratchet {
                        let x = center_x - room / 2.0 + f32::from(hit) * (bar + gap);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    origin + point(px(x), px((height - tall) / 2.0)),
                                    size(px(bar), px(tall)),
                                ),
                                faint(color),
                            )
                            .corner_radii(px(1.0)),
                        );
                    }
                } else {
                    let center = origin + point(px(center_x), px(height / 2.0));
                    let radius = dot_radius(mark.velocity, width, height);
                    window.paint_quad(widgets::disc(center, radius, faint(color)));
                }
            }
        },
    )
    .size_full()
}

/// The step under the playhead, highlighted over the pads during playback.
pub(crate) fn overlay(
    t: &Theme,
    tick: f64,
    clip: Option<(u64, u64)>,
    playing: bool,
    sequencer: &Sequencer,
) -> Canvas<()> {
    let (steps, list) = (sequencer.bounds.0.clone(), sequencer.list.0.clone());
    let step = sequencer.step.ticks();
    let scroll = sequencer.scroll_x;
    let color = Rgba { a: 0.18, ..t.text };
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let (Some(steps), Some(list), Some((start, length))) = (steps.get(), list.get(), clip)
            else {
                return;
            };
            let offset = tick - start as f64;
            if !playing || offset < 0.0 || offset >= length as f64 {
                return;
            }
            let at = (offset / step as f64) as usize;
            let (left, width) = step_span(&steps, at, step_count(length, step), scroll);
            // Scrolled out of sight, it is not drawn; at an edge, only its part in view.
            let right = (left + width).min(f32::from(steps.size.width));
            let left = left.max(0.0);
            if right <= left {
                return;
            }
            let width = right - left;
            window.paint_quad(fill(
                Bounds::new(
                    point(steps.origin.x + px(left), list.origin.y),
                    size(px(width), list.size.height),
                ),
                color,
            ));
        },
    )
}

/// The steps (pad, step) a sweep crossed on its straight way `from` one `to` another, without
/// the first.
fn steps_between(from: (usize, usize), to: (usize, usize)) -> Vec<(usize, usize)> {
    let far = from.0.abs_diff(to.0).max(from.1.abs_diff(to.1));
    let along = |a: usize, b: usize, n: usize| {
        let part = (b as f64 - a as f64) * n as f64 / far as f64;
        (a as f64 + part).round() as usize
    };
    (1..=far)
        .map(|n| (along(from.0, to.0, n), along(from.1, to.1, n)))
        .collect()
}

/// The velocities of the steps on a stroke's straight way `from` one `to` another, both
/// included.
fn velocities_between(from: (usize, u8), to: (usize, u8)) -> Vec<(usize, u8)> {
    let far = from.0.abs_diff(to.0);
    if far == 0 {
        return vec![to];
    }
    steps_between((0, from.0), (0, to.0))
        .into_iter()
        .enumerate()
        .map(|(n, (_, step))| {
            let part = (n + 1) as f32 / far as f32;
            let velocity = f32::from(from.1) + (f32::from(to.1) - f32::from(from.1)) * part;
            (step, velocity.round() as u8)
        })
        .collect()
}

impl Workspace {
    /// The open clip, its track's index and its drum settings, when it is a drum clip.
    pub(crate) fn step_clip(&self) -> Option<(usize, &MidiClip, &DrumSettings)> {
        let target = self.sequencer.target?;
        let index = self
            .project
            .tracks
            .iter()
            .position(|track| track.id == target.track)?;
        let clip = self.project.midi_clip(target.track, target.clip)?;
        let drums = self.project.tracks[index].instrument.as_ref()?.drums()?;
        Some((index, clip, drums))
    }

    /// Opens a clip where it is edited: a drum track's in the drum editor, any other in
    /// the piano roll.
    pub(crate) fn open_clip(&mut self, track: TrackId, clip: ClipId, cx: &mut Context<'_, Self>) {
        let audio = self.project.track(track).is_some_and(|t| {
            t.clips
                .iter()
                .any(|c| c.id() == clip && matches!(c, justice_core::Clip::Audio(_)))
        });
        if audio {
            self.open_audio_editor(track, clip, cx);
            return;
        }
        let drums = self
            .project
            .track(track)
            .and_then(|track| track.instrument.as_ref())
            .and_then(justice_core::Instrument::drums)
            .is_some();
        if drums {
            self.open_sequencer(track, clip, cx);
        } else {
            self.open_piano_roll(track, clip, cx);
        }
    }

    /// Shows a drum clip in the drum editor, with the dock tall enough for its pads.
    pub(crate) fn open_sequencer(
        &mut self,
        track: TrackId,
        clip: ClipId,
        cx: &mut Context<'_, Self>,
    ) {
        if self.project.midi_clip(track, clip).is_none() {
            return;
        }
        self.sequencer.target = Some(Target { track, clip });
        let tab = PanelId::Sequencer;
        self.open_editor_height(tab);
        self.panels.show(tab);
        cx.notify();
    }

    /// Replaces the open pattern's notes as one edit.
    fn set_step_notes(
        &mut self,
        notes: Vec<Note>,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(target) = self.sequencer.target else {
            return false;
        };
        self.set_clip_notes(target, notes, label, coalesce, cx)
    }

    /// The step of the open pattern under a window position.
    fn step_at(&self, at: Point<Pixels>) -> Option<usize> {
        let (_, clip, _) = self.step_clip()?;
        let bounds = self.sequencer.bounds.0.get()?;
        Some(step_under(
            f32::from(at.x - bounds.origin.x),
            f32::from(bounds.size.width),
            step_count(clip.length_ticks, self.sequencer.step.ticks()),
            self.sequencer.scroll_x,
        ))
    }

    /// Sets a step on or off; false if it already was.
    fn set_step(
        &mut self,
        pad: usize,
        step: usize,
        on: bool,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some((_, clip, drums)) = self.step_clip() else {
            return false;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return false;
        };
        let ticks = self.sequencer.step.ticks();
        let mut notes = clip.notes.as_ref().clone();
        let found: Vec<usize> = in_cell(&notes, pitch, step, ticks).collect();
        // Already as asked: on with a note there, or off with none.
        if on != found.is_empty() {
            return false;
        }
        if on {
            let id = NoteId::new(std::sync::Arc::make_mut(&mut self.project).alloc_id());
            notes.push(Note::new(
                id,
                pitch,
                STEP_VELOCITY,
                step as u64 * ticks,
                ticks,
            ));
            notes.sort_by_key(|note| (note.start_tick, note.pitch));
        } else {
            for index in found.into_iter().rev() {
                notes.remove(index);
            }
        }
        self.set_step_notes(notes, msg("Edit Steps"), coalesce, cx)
    }

    /// A press on a step: flips it, and sweeping with the button down sets others the same.
    fn press_step(&mut self, pad: usize, at: Point<Pixels>, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        let (Some(step), Some((_, clip, drums))) = (self.step_at(at), self.step_clip()) else {
            return;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return;
        };
        let on = in_cell(&clip.notes, pitch, step, self.sequencer.step.ticks())
            .next()
            .is_none();
        self.sequencer.pad = pad;
        self.sequencer.steps.paint = Some(on);
        self.sequencer.steps.last = Some((pad, step));
        self.set_step(pad, step, on, Coalesce::No, cx);
        if on {
            self.audition(Some(pitch));
        }
        cx.notify();
    }

    fn sweep_step(&mut self, pad: usize, at: Point<Pixels>, cx: &mut Context<'_, Self>) {
        let (Some(on), Some(step)) = (self.sequencer.steps.paint, self.step_at(at)) else {
            return;
        };
        if self.sequencer.steps.last == Some((pad, step)) {
            return;
        }
        let from = self.sequencer.steps.last.replace((pad, step));
        for (pad, step) in steps_between(from.unwrap_or((pad, step)), (pad, step)) {
            self.set_step(pad, step, on, Coalesce::WithPrevious, cx);
        }
    }

    /// With no pattern open, the drum editor shows the selected drum track's: the clip at the
    /// playhead, else its first.
    pub(crate) fn aim_sequencer(&mut self, position: f64) {
        if !self.panels.is_visible(PanelId::Sequencer) || self.step_clip().is_some() {
            return;
        }
        let Some(track) = self
            .selected_track
            .and_then(|at| self.project.tracks.get(at))
        else {
            return;
        };
        let drums = track.instrument.as_ref().and_then(|i| i.drums());
        let patterns = || {
            track
                .clips
                .iter()
                .filter(|clip| matches!(clip, justice_core::Clip::Midi(_)))
        };
        let here = |clip: &&justice_core::Clip| {
            (clip.start_tick() as f64..clip.end_tick() as f64).contains(&position)
        };
        if drums.is_some()
            && let Some(clip) = patterns().find(here).or_else(|| patterns().next())
        {
            self.sequencer.target = Some(Target {
                track: track.id,
                clip: clip.id(),
            });
        }
    }

    fn end_step_paint(&mut self, cx: &mut Context<'_, Self>) {
        self.sequencer.steps.paint = None;
        self.sequencer.steps.drawing = None;
        self.audition(None);
        cx.notify();
    }

    /// The pointer in the lane under the grid: the chosen pad's steps from where it was take
    /// the values (velocity, chance, repeats or nudge, as the tab says) on its straight way
    /// here. Steps without a hit stay empty.
    fn draw_lane(&mut self, at: Point<Pixels>, cx: &mut Context<'_, Self>) {
        let (Some(step), Some(bounds), Some(pad)) = (
            self.step_at(at),
            self.sequencer.velocities.0.get(),
            self.chosen_pad(),
        ) else {
            return;
        };
        let level = level_at(
            f32::from(at.y - bounds.origin.y),
            f32::from(bounds.size.height),
        );
        let Some((_, clip, drums)) = self.step_clip() else {
            return;
        };
        let lane = self.sequencer.steps.lane;
        let pitch = drums.pads[pad].pitch;
        let ticks = self.sequencer.step.ticks();
        let mut notes = clip.notes.as_ref().clone();
        let (from, was, committed) = self.sequencer.steps.drawing.unwrap_or((step, level, false));
        for (at, level) in velocities_between((from, was), (step, level)) {
            let found: Vec<usize> = in_cell(&notes, pitch, at, ticks).collect();
            for index in found {
                lane.set(&mut notes[index], level);
            }
        }
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let changed = self.set_step_notes(notes, lane.label(), coalesce, cx);
        self.sequencer.steps.drawing = Some((step, level, committed || changed));
    }

    /// Scrolling over a step makes it louder or softer.
    fn scroll_step(
        &mut self,
        pad: usize,
        at: Point<Pixels>,
        notches: i16,
        cx: &mut Context<'_, Self>,
    ) {
        // The list of pads is being scrolled, and a set step only came under the pointer.
        if self
            .sequencer
            .steps
            .scrolled
            .is_some_and(|last| last.elapsed() < LIST_SCROLL)
        {
            return;
        }
        let (Some(step), Some((_, clip, drums))) = (self.step_at(at), self.step_clip()) else {
            return;
        };
        let Some(pitch) = drums.pads.get(pad).map(|pad| pad.pitch) else {
            return;
        };
        let mut notes = clip.notes.as_ref().clone();
        let found: Vec<usize> = in_cell(&notes, pitch, step, self.sequencer.step.ticks()).collect();
        if found.is_empty() {
            return;
        }
        cx.stop_propagation();
        for index in found {
            let velocity = i16::from(notes[index].velocity) + notches * VELOCITY_STEP;
            notes[index].velocity = velocity.clamp(1, 127) as u8;
        }
        let now = Instant::now();
        let coalesce = match self.sequencer.steps.wheel {
            Some((p, s, last)) if p == pad && s == step && now - last < WHEEL_COALESCE => {
                Coalesce::WithPrevious
            }
            _ => Coalesce::No,
        };
        self.sequencer.steps.wheel = Some((pad, step, now));
        self.set_step_notes(notes, msg("Set Velocity"), coalesce, cx);
    }
}

impl Workspace {
    /// A sideways scroll over the steps, their ruler or velocity lane (Shift+wheel, or a
    /// trackpad's sideways move): the steps scroll, when they do not all fit. False for a
    /// plain wheel, which is the steps' own.
    pub(crate) fn scroll_steps_sideways(
        &mut self,
        event: &ScrollWheelEvent,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let delta = event.delta.pixel_delta(px(20.0));
        let by = if delta.x != px(0.0) {
            -f32::from(delta.x)
        } else if event.modifiers.shift {
            -f32::from(delta.y)
        } else {
            return false;
        };
        let (Some((_, clip, _)), Some(bounds)) = (self.step_clip(), self.sequencer.bounds.0.get())
        else {
            return false;
        };
        let steps = step_count(clip.length_ticks, self.sequencer.step.ticks());
        let room = scroll_room(f32::from(bounds.size.width), steps);
        cx.stop_propagation();
        self.sequencer.scroll_x = (self.sequencer.scroll_x + by).clamp(0.0, room);
        self.sequencer.scrolled_x = Some(Instant::now());
        cx.notify();
        true
    }

    /// While playing, the steps follow the playhead a page at a time (and stay within
    /// reach when the pattern or the view changes).
    pub(crate) fn follow_sequencer(&mut self, position: f64) {
        let (Some((_, clip, _)), Some(bounds)) = (self.step_clip(), self.sequencer.bounds.0.get())
        else {
            return;
        };
        let (start, length) = (clip.start_tick as f64, clip.length_ticks);
        let step = self.sequencer.step.ticks();
        let steps = step_count(length, step);
        let view = f32::from(bounds.size.width);
        let offset = position - start;
        let playing = self.transport.is_playing() && (0.0..length as f64).contains(&offset);
        let at = if playing {
            (offset / step as f64) as f32 * step_width(view, steps)
        } else {
            self.sequencer.scroll_x
        };
        let just = self
            .sequencer
            .scrolled_x
            .is_some_and(|last| last.elapsed() < FOLLOW_PAUSE);
        self.sequencer.scroll_x =
            follow(self.sequencer.scroll_x, at, view, steps, just || !playing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_sweep_fills_in_the_steps_it_skipped() {
        assert_eq!(steps_between((2, 1), (2, 4)), [(2, 2), (2, 3), (2, 4)]);
        assert_eq!(steps_between((2, 4), (2, 2)), [(2, 3), (2, 2)]);
        assert_eq!(steps_between((0, 0), (1, 2)).last(), Some(&(1, 2)));
        assert!(steps_between((3, 3), (3, 3)).is_empty());
    }
    use justice_core::{ClipId, DrumSound};
    use std::sync::Arc;

    #[test]
    fn compound_time_counts_dotted_quarters() {
        // Eighths are 2 sixteenth steps.
        assert_eq!(counted_beat(6, 8, 2), 6);
        assert_eq!(counted_beat(9, 8, 2), 6);
        assert_eq!(counted_beat(12, 8, 2), 6);
        for (n, d, per) in [(3, 8, 2), (5, 8, 2), (7, 8, 2), (3, 4, 4), (4, 4, 4)] {
            assert_eq!(counted_beat(n, d, per), per, "{n}/{d}");
        }
    }

    #[test]
    fn each_bar_of_a_pattern_is_counted_in_its_own_signature() {
        let signature = |n, d| justice_core::TimeSignature::new(n, d).expect("signature");
        let tempo = justice_core::Tempo::new(120.0).expect("tempo");
        let starts = |marks: &[BeatMark]| -> Vec<(u64, u64, u64)> {
            marks.iter().map(|m| (m.tick, m.bar, m.beat)).collect()
        };
        // A bar of 4/4, then 3/4: four beats, then three, then the next bar.
        let map = justice_core::TempoMap::from_changes(
            &[(0, tempo)],
            &[(0, signature(4, 4)), (1, signature(3, 4))],
        );
        assert_eq!(
            starts(&beat_marks(&map, 0, 7_680)),
            [
                (0, 1, 1),
                (960, 1, 2),
                (1_920, 1, 3),
                (2_880, 1, 4),
                (3_840, 2, 1),
                (4_800, 2, 2),
                (5_760, 2, 3),
                (6_720, 3, 1),
            ]
        );
        // From the middle of a bar: its bar line is not drawn, the next one is.
        assert_eq!(
            starts(&beat_marks(&map, 1_920, 2_880)),
            [(0, 1, 3), (960, 1, 4), (1_920, 2, 1)]
        );
        // 6/8 is counted in dotted quarters.
        let map = justice_core::TempoMap::from_changes(&[(0, tempo)], &[(0, signature(6, 8))]);
        assert_eq!(
            starts(&beat_marks(&map, 0, 2_880)),
            [(0, 1, 1), (1_440, 1, 2)]
        );
    }

    #[test]
    fn a_step_grows_with_its_velocity_and_stays_larger_than_an_empty_one() {
        // A wide step is as large as its row lets it be, a narrow one as its own width does.
        assert_eq!(dot_radius(127, 40.0, 24.0), 11.0);
        assert!((dot_radius(127, 9.0, 24.0) - 3.5).abs() < 1e-6);
        // A tall row's dots are larger, to a point.
        assert_eq!(dot_radius(127, 48.0, 30.0), 14.0);
        assert_eq!(dot_radius(127, 90.0, 64.0), 16.0);
        // So are the marks of empty steps, which stay well under the softest dot.
        assert!(mark_radius(false, 48.0, 42.0) > mark_radius(false, 48.0, 24.0));
        assert!(mark_radius(true, 48.0, 64.0) < 0.6 * dot_radius(1, 48.0, 64.0));
        assert!(dot_radius(100, 40.0, 24.0) > dot_radius(60, 40.0, 24.0));
        for width in [8.0, 24.0, 60.0] {
            assert!(dot_radius(1, width, 24.0) > mark_radius(true, width, 24.0));
        }
    }

    #[test]
    fn steps_cover_the_clip() {
        let step = StepSize::Sixteenth.ticks();
        assert_eq!(step_count(0, step), 1);
        assert_eq!(step_count(step * 32, step), 32);
        assert_eq!(step_count(step * 32 + 1, step), 33);
        // A bar of 4/4 in each step size.
        let bar = 4 * justice_core::TICKS_PER_QUARTER;
        let counts = StepSize::ALL.map(|size| step_count(bar, size.ticks()));
        assert_eq!(counts, [16, 32, 12]);
    }

    #[test]
    fn the_pointer_finds_its_step_and_stays_on_the_grid() {
        // 16 steps of 20 px.
        assert_eq!(step_under(0.0, 320.0, 16, 0.0), 0);
        assert_eq!(step_under(19.9, 320.0, 16, 0.0), 0);
        assert_eq!(step_under(20.0, 320.0, 16, 0.0), 1);
        assert_eq!(step_under(-5.0, 320.0, 16, 0.0), 0);
        assert_eq!(step_under(800.0, 320.0, 16, 0.0), 15);
    }

    #[test]
    fn the_lane_reaches_both_ends_before_its_edges() {
        assert_eq!(level_at(VELOCITY_INSET, 60.0), LEVELS);
        assert_eq!(level_at(0.0, 60.0), LEVELS);
        assert_eq!(level_at(60.0 - VELOCITY_INSET, 60.0), 0);
        assert_eq!(level_at(60.0, 60.0), 0);
        assert_eq!(level_at(30.0, 60.0), LEVELS / 2);
    }

    #[test]
    fn a_stroke_draws_the_velocities_it_passed() {
        assert_eq!(velocities_between((3, 40), (3, 90)), [(3, 90)]);
        assert_eq!(
            velocities_between((0, 100), (4, 20)),
            [(1, 80), (2, 60), (3, 40), (4, 20)]
        );
        assert_eq!(velocities_between((2, 10), (1, 30)), [(1, 30)]);
    }

    #[test]
    fn each_pad_shows_the_loudest_note_in_each_step() {
        let drums = DrumSettings::default();
        let kick = DrumSound::Kick.pitch();
        let step = StepSize::Sixteenth.ticks();
        let mut clip = MidiClip::new(ClipId::new(1), "Pattern", 0, step * 16);
        clip.notes = Arc::new(vec![
            Note::new(NoteId::new(2), kick, 60, 0, step),
            Note::new(NoteId::new(3), kick, 90, 10, step),
            Note::new(NoteId::new(4), kick, 70, step * 4, step),
            Note::new(NoteId::new(5), 99, 70, 0, step),
        ]);
        let grid = step_marks(&clip, &drums, step);
        assert_eq!(grid[0][0].map(|mark| mark.velocity), Some(90));
        assert_eq!(grid[0][4].map(|mark| mark.velocity), Some(70));
        assert_eq!(grid[0][1], None);
        assert!(grid[1..].iter().all(|row| row.iter().all(Option::is_none)));
    }

    #[test]
    fn narrow_steps_keep_their_least_width_and_scroll() {
        // 4 bars of 1/32 (128 steps) in 1024 px: 8 px each, so 14 px and room to scroll.
        assert_eq!(step_width(1_024.0, 128), MIN_STEP);
        assert_eq!(scroll_room(1_024.0, 128), 128.0 * 14.0 - 1_024.0);
        // Scrolled by 700 px, x 7 is 707 px in: step 50.
        assert_eq!(step_under(7.0, 1_024.0, 128, 700.0), 50);
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1_024.0), px(24.0)));
        assert_eq!(step_span(&bounds, 50, 128, 700.0), (0.0, 14.0));
        // Steps that fit do not scroll and share the width out, as before.
        assert_eq!(scroll_room(320.0, 16), 0.0);
        assert_eq!(step_span(&bounds, 3, 16, 0.0), (192.0, 64.0));
    }

    #[test]
    fn playback_pages_the_steps_unless_they_were_just_scrolled() {
        // 256 steps of 14 px: 3584 px in a view of 1024.
        let (view, steps) = (1_024.0, 256);
        // In view: stays.
        assert_eq!(follow(0.0, 500.0, view, steps, false), 0.0);
        // Past the right edge: the next page.
        assert_eq!(follow(0.0, 1_030.0, view, steps, false), 1_024.0);
        // The last page stops where the steps end.
        assert_eq!(
            follow(0.0, 3_500.0, view, steps, false),
            scroll_room(view, steps)
        );
        // Round the loop to the start.
        assert_eq!(follow(768.0, 10.0, view, steps, false), 0.0);
        // Just scrolled by hand: left where it is.
        assert_eq!(follow(300.0, 1_700.0, view, steps, true), 300.0);
        // Steps that fit never move.
        assert_eq!(follow(0.0, 100.0, 320.0, 16, false), 0.0);
    }

    #[test]
    fn each_lane_sets_its_value_from_the_level_drawn() {
        let mut note = Note::new(NoteId::new(1), 36, 100, 0, 120);
        StepLane::Chance.set(&mut note, LEVELS / 2);
        assert_eq!(note.chance, 50);
        StepLane::Repeats.set(&mut note, LEVELS);
        assert_eq!(note.ratchet, justice_core::model::MAX_RATCHET);
        StepLane::Repeats.set(&mut note, 0);
        assert_eq!(note.ratchet, 1);
        StepLane::Nudge.set(&mut note, LEVELS);
        assert_eq!(note.offset, justice_core::model::MAX_NOTE_OFFSET);
        // Near the middle: back on the grid.
        StepLane::Nudge.set(&mut note, LEVELS / 2 + 2);
        assert_eq!(note.offset, 0);
        StepLane::Velocity.set(&mut note, LEVELS);
        assert_eq!(note.velocity, 127);
        let mark = StepMark {
            velocity: 127,
            chance: 50,
            ratchet: 1,
            offset: 0,
        };
        assert!((StepLane::Chance.share(mark) - 0.5).abs() < 1e-6);
        assert!((StepLane::Nudge.share(mark) - 0.5).abs() < 1e-6);
    }
}
