//! The tempo lane, under the ruler: the song's tempo as a step line with a handle at each
//! change, and its time signatures as flags on their bar lines. Hidden until opened (the
//! palette, or the ruler's menu), except for a project that has changes: then it opens by
//! itself, so they are never out of sight of someone who did not make them. While it is
//! hidden, the ruler marks each change.
//!
//! Every change is one undo step (`Edit::SetTempoMap`), and audio clips follow it as they
//! follow the top bar's tempo (`arrange::follow_time`).

use crate::app::{Drag, Workspace};
use crate::text_input::{TextEdit, TextTarget, Typed};
use crate::theme::Theme;
use crate::timeline::Timeline;
use crate::widgets::{Align, paint_text};
use gpui::{
    App, Bounds, Context, Font, MouseMoveEvent, Pixels, Point, Window, fill, point, px, size,
};
use justice_core::{Coalesce, Edit, SongTime, Tempo, TempoMap, TimeSignature, Track, arrange};
use justice_i18n::{msg, tr, tr_format};
use std::sync::Arc;

/// Height of the lane.
pub(crate) const HEIGHT: f32 = 36.0;
/// The upper part, with the tempo line; the signatures' flags are under it.
const TEMPO_PART: f32 = 22.0;
/// Side of a tempo change's handle.
const HANDLE: f32 = 7.0;
/// How near a handle or flag a press takes it, in pixels.
const GRAB: f32 = 5.0;
/// How wide a signature's flag is taken to be, for a press.
const FLAG_WIDTH: f32 = 26.0;
/// Pixels of pointer travel before a drag picks moving or setting.
const DRAG_START: f32 = 3.0;
/// BPM a pixel of vertical travel changes the tempo.
const BPM_PER_PX: f64 = 0.25;

pub(crate) const ADD_TEMPO: &str = msg("Add Tempo Change");
pub(crate) const SET_TEMPO: &str = msg("Set Tempo Change");
pub(crate) const MOVE_TEMPO: &str = msg("Move Tempo Change");
pub(crate) const DELETE_TEMPO: &str = msg("Delete Tempo Change");
pub(crate) const ADD_SIGNATURE: &str = msg("Add Signature Change");
pub(crate) const SET_SIGNATURE: &str = msg("Set Signature Change");
pub(crate) const MOVE_SIGNATURE: &str = msg("Move Signature Change");
pub(crate) const DELETE_SIGNATURE: &str = msg("Delete Signature Change");

/// A tempo change's handle or a signature's flag: `None` for the song's first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempoPick {
    Tempo(Option<usize>),
    Signature(Option<usize>),
}

/// A value being typed into the lane: on `time`, which holds the change just added when
/// `added` (nothing of it is in the project until the value is entered).
#[derive(Clone, Debug)]
pub(crate) struct TempoTyping {
    pub time: Arc<SongTime>,
    pub pick: TempoPick,
    pub added: bool,
}

/// What the arrangement draws of the lane.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LaneProps {
    pub time: Arc<SongTime>,
    pub pick: Option<TempoPick>,
    pub typing: Option<(TempoPick, Typed)>,
}

/// The tempo range the line is drawn in: the song's tempos, with room around them.
fn bpm_range(time: &SongTime) -> (f64, f64) {
    let tempos = std::iter::once(time.tempo)
        .chain(time.tempo_changes.iter().map(|change| change.tempo))
        .map(Tempo::bpm);
    let (low, high) = tempos.fold((f64::MAX, f64::MIN), |(low, high), bpm| {
        (low.min(bpm), high.max(bpm))
    });
    if high - low < 1.0 {
        (low - 10.0, high + 10.0)
    } else {
        let room = (high - low) * 0.15;
        (low - room, high + room)
    }
}

/// The y of `bpm` in the tempo part, from the lane's top.
fn bpm_y(bpm: f64, (low, high): (f64, f64)) -> f32 {
    let share = ((bpm - low) / (high - low).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
    3.0 + (1.0 - share as f32) * (TEMPO_PART - 6.0)
}

/// Each tempo segment: its pick, start tick and tempo.
fn tempo_segments(time: &SongTime) -> Vec<(TempoPick, u64, Tempo)> {
    std::iter::once((TempoPick::Tempo(None), 0, time.tempo))
        .chain(
            time.tempo_changes
                .iter()
                .enumerate()
                .map(|(index, change)| (TempoPick::Tempo(Some(index)), change.tick, change.tempo)),
        )
        .collect()
}

/// Each signature segment: its pick, start tick and signature.
fn signature_segments(time: &SongTime, map: &TempoMap) -> Vec<(TempoPick, u64, TimeSignature)> {
    std::iter::once((TempoPick::Signature(None), 0, time.time_signature))
        .chain(
            time.signature_changes
                .iter()
                .enumerate()
                .map(|(index, change)| {
                    (
                        TempoPick::Signature(Some(index)),
                        map.bar_start(change.bar),
                        change.signature,
                    )
                }),
        )
        .collect()
}

/// What a press at `(x, y)` in the lane takes: a handle (the first segment's at its value's
/// label, at the lane's left edge) or a flag.
pub(crate) fn hit(time: &SongTime, timeline: &Timeline, x: f32, y: f32) -> Option<TempoPick> {
    let map = time.map();
    if y < TEMPO_PART {
        let range = bpm_range(time);
        tempo_segments(time)
            .into_iter()
            .filter(|(pick, ..)| *pick != TempoPick::Tempo(None))
            .find(|(_, tick, tempo)| {
                (timeline.tick_to_x(*tick as f64) - x).abs() <= GRAB
                    && (bpm_y(tempo.bpm(), range) - y).abs() <= GRAB + HANDLE
            })
            .map(|(pick, ..)| pick)
    } else {
        signature_segments(time, &map)
            .into_iter()
            .rev()
            .find(|(_, tick, _)| {
                let at = timeline.tick_to_x(*tick as f64);
                (at - GRAB..at + FLAG_WIDTH).contains(&x)
            })
            .map(|(pick, ..)| pick)
    }
}

/// Whether `y` (from the lane's top) is in the tempo part.
pub(crate) fn in_tempo_part(y: f32) -> bool {
    y < TEMPO_PART
}

/// The bar line nearest `tick`.
fn nearest_bar(map: &TempoMap, tick: f64) -> u64 {
    let at = map.bar_beat(tick.max(0.0) as u64).bar;
    let (start, next) = (map.bar_start(at) as f64, map.bar_start(at + 1) as f64);
    if tick - start > next - tick {
        at + 1
    } else {
        at
    }
}

/// The text a value shows: whole BPM without decimals.
fn bpm_text(tempo: Tempo) -> String {
    let bpm = tempo.bpm();
    if bpm.fract() == 0.0 {
        format!("{bpm:.0}")
    } else {
        format!("{bpm:.2}")
    }
}

fn signature_text(signature: TimeSignature) -> String {
    format!("{}/{}", signature.numerator(), signature.denominator())
}

/// "n/d" as a signature.
pub(crate) fn parse_signature(text: &str) -> Option<TimeSignature> {
    let (numerator, denominator) = text.trim().split_once('/')?;
    TimeSignature::new(
        numerator.trim().parse().ok()?,
        denominator.trim().parse().ok()?,
    )
    .ok()
}

/// Paints the lane over `bounds` (the timeline's width, the lane's height).
pub(crate) fn paint(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    lane: &LaneProps,
    timeline: &Timeline,
    bounds: Bounds<Pixels>,
) {
    window.paint_quad(fill(bounds, t.panel));
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.origin.x, bounds.bottom() - px(1.0)),
            size(bounds.size.width, px(1.0)),
        ),
        t.border,
    ));
    paint_tempo_line(window, cx, t, font, lane, timeline, bounds);
    paint_signature_flags(window, cx, t, font, lane, timeline, bounds);
}

/// The step line, a handle at each change and its value beside it.
fn paint_tempo_line(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    lane: &LaneProps,
    timeline: &Timeline,
    bounds: Bounds<Pixels>,
) {
    let time = &lane.time;
    let range = bpm_range(time);
    let segments = tempo_segments(time);
    let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let width = f32::from(bounds.size.width);
    let at = |x: f32, y: f32| point(px(left + x), px(top + y));
    let mut previous: Option<f32> = None;
    // The values in the accent where it reads on the lane, else in the muted text colour.
    let ink = if crate::theme::reads_on(t.accent, t.panel) {
        t.accent
    } else {
        t.text_muted
    };
    // Where the last label ends: one with no room after it is left out.
    let mut room_from = f32::MIN;
    for (index, &(pick, tick, tempo)) in segments.iter().enumerate() {
        let x0 = timeline.tick_to_x(tick as f64).max(0.0);
        let x1 = segments
            .get(index + 1)
            .map_or(width, |next| timeline.tick_to_x(next.1 as f64))
            .min(width);
        let y = bpm_y(tempo.bpm(), range);
        if x1 > x0 {
            window.paint_quad(fill(
                Bounds::new(at(x0, y), size(px(x1 - x0), px(1.0))),
                t.accent,
            ));
        }
        // The jump at the change.
        if let Some(before) = previous
            && (0.0..=width).contains(&x0)
        {
            let (from, to) = (before.min(y), before.max(y));
            window.paint_quad(fill(
                Bounds::new(at(x0, from), size(px(1.0), px(to - from + 1.0))),
                t.accent,
            ));
        }
        previous = Some(y);
        let typed = lane.typing.as_ref().filter(|(typing, _)| *typing == pick);
        let label = typed.map_or_else(|| bpm_text(tempo), |(_, typed)| typed.text.to_string());
        if pick == TempoPick::Tempo(None) {
            paint_label(
                window,
                cx,
                t,
                font,
                at(4.0, 1.0),
                &label,
                typed.is_some(),
                ink,
            );
            room_from = 4.0 + label_width(&label);
            continue;
        }
        if !(-HANDLE..=width + HANDLE).contains(&x0) {
            continue;
        }
        let selected = lane.pick == Some(pick);
        paint_handle(window, t, at(x0, y), selected);
        let label_x = x0 + HANDLE;
        if label_x >= room_from + 4.0 || typed.is_some() {
            paint_label(
                window,
                cx,
                t,
                font,
                at(label_x, (y - 8.0).max(0.0)),
                &label,
                typed.is_some(),
                ink,
            );
            room_from = label_x + label_width(&label);
        }
    }
}

/// A change's square handle, centred on `at`; filled while selected.
fn paint_handle(window: &mut Window, t: &Theme, at: Point<Pixels>, selected: bool) {
    let half = HANDLE / 2.0;
    let square = Bounds::new(
        point(at.x - px(half), at.y - px(half)),
        size(px(HANDLE), px(HANDLE)),
    );
    if selected {
        window.paint_quad(fill(square.dilate(px(1.0)), t.text));
        window.paint_quad(fill(square, t.accent));
    } else {
        window.paint_quad(fill(square, t.accent));
        window.paint_quad(fill(square.dilate(px(-1.5)), t.panel));
    }
}

/// About how wide a label is in the small monospace text.
fn label_width(text: &str) -> f32 {
    7.0 * text.chars().count() as f32
}

/// A value beside its handle or flag; underlined while it is being typed.
#[allow(clippy::too_many_arguments)]
fn paint_label(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    at: Point<Pixels>,
    text: &str,
    typing: bool,
    color: gpui::Rgba,
) {
    let color = if typing { t.text } else { color };
    paint_text(
        window,
        cx,
        text,
        font,
        crate::theme::FONT_SMALL,
        color,
        at,
        Align::Left,
    );
    if typing {
        let width = label_width(text).max(14.0);
        window.paint_quad(fill(
            Bounds::new(point(at.x, at.y + px(13.0)), size(px(width), px(1.0))),
            t.accent,
        ));
    }
}

/// The signatures' flags, on their bar lines.
fn paint_signature_flags(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    lane: &LaneProps,
    timeline: &Timeline,
    bounds: Bounds<Pixels>,
) {
    let map = lane.time.map();
    let width = f32::from(bounds.size.width);
    let (left, top) = (
        f32::from(bounds.left()),
        f32::from(bounds.top()) + TEMPO_PART,
    );
    let mut room_from = f32::MIN;
    for (pick, tick, signature) in signature_segments(&lane.time, &map) {
        let x = timeline.tick_to_x(tick as f64);
        if !(-FLAG_WIDTH..=width).contains(&x) {
            continue;
        }
        let selected = lane.pick == Some(pick);
        let color = if selected { t.text } else { t.text_muted };
        window.paint_quad(fill(
            Bounds::new(
                point(px(left + x), px(top)),
                size(px(1.0), px(HEIGHT - TEMPO_PART - 1.0)),
            ),
            color,
        ));
        let typed = lane.typing.as_ref().filter(|(typing, _)| *typing == pick);
        let label = typed.map_or_else(
            || signature_text(signature),
            |(_, typed)| typed.text.to_string(),
        );
        // A label with no room after the one before is left out.
        if x + 3.0 < room_from + 4.0 && typed.is_none() {
            continue;
        }
        paint_label(
            window,
            cx,
            t,
            font,
            point(px(left + x + 3.0), px(top - 1.0)),
            &label,
            typed.is_some(),
            color,
        );
        room_from = x + 3.0 + label_width(&label);
    }
}

/// While the lane is hidden: a short mark on the ruler's foot at each change, tempo in the
/// accent colour, signatures muted.
pub(crate) fn paint_hidden_marks(
    window: &mut Window,
    t: &Theme,
    time: &SongTime,
    timeline: &Timeline,
    (origin, foot): (Point<Pixels>, f32),
    width: f32,
) {
    let map = time.map();
    let marks = time
        .tempo_changes
        .iter()
        .map(|change| (change.tick, t.accent))
        .chain(
            time.signature_changes
                .iter()
                .map(|change| (map.bar_start(change.bar), t.text_muted)),
        );
    for (tick, color) in marks {
        let x = timeline.tick_to_x(tick as f64);
        if (0.0..=width).contains(&x) {
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + px(x.floor() - 1.0), origin.y + px(foot - 4.0)),
                    size(px(3.0), px(4.0)),
                ),
                color,
            ));
        }
    }
}

/// The lane's two parts, for the help bar: what the pointer can do there.
pub(crate) fn strips() -> impl gpui::IntoElement {
    use gpui::prelude::*;
    let strip = |top: f32, height: f32, text: &'static str| {
        gpui::div()
            .absolute()
            .top(px(top))
            .left_0()
            .right_0()
            .h(px(height))
            .child(crate::help::top_strip(text, px(height)))
    };
    let ruler = f32::from(crate::theme::RULER_HEIGHT);
    gpui::div()
        .absolute()
        .top(px(ruler))
        .left_0()
        .right_0()
        .h(px(HEIGHT))
        .child(strip(
            0.0,
            TEMPO_PART,
            tr(
                "Tempo change: from here the song plays at this speed [Double-click] add one \
                 or type its value [Drag] move or set it [Delete] remove it",
            ),
        ))
        .child(strip(
            TEMPO_PART,
            HEIGHT - TEMPO_PART,
            tr(
                "Time signature: from this bar on, the beats in a bar and the beat note \
                 [Double-click] add one or type it [Drag] move it by bars [Delete] remove it",
            ),
        ))
}

/// The lane's header, beside it in the track headers' column: what its two parts show.
pub(crate) fn header(t: &Theme) -> gpui::Stateful<gpui::Div> {
    use crate::help::Help as _;
    use gpui::prelude::*;
    let part = |height: f32, text: &'static str| {
        gpui::div()
            .flex()
            .items_center()
            .h(px(height))
            .px(crate::theme::PADDING)
            .text_size(crate::theme::FONT_SMALL)
            .child(text)
    };
    gpui::div()
        .id("tempo-lane-header")
        .flex()
        .flex_col()
        .flex_none()
        .h(px(HEIGHT))
        .border_b_1()
        .border_color(t.border)
        .help(tr(
            "Tempo lane: the song's tempo and time signatures along it [Double-click] add a \
             change [Drag] move or set one [Delete] remove the selected one",
        ))
        .child(part(TEMPO_PART, tr("Tempo")).text_color(t.accent))
        .child(part(HEIGHT - TEMPO_PART - 1.0, tr("Signature")).text_color(t.text_muted))
}

impl Workspace {
    /// The lane's handle or flag that is selected and shown: a selected clip, time range or
    /// note takes it over, so Delete only removes what can be seen selected.
    pub(crate) fn tempo_pick(&self) -> Option<TempoPick> {
        self.tempo_pick.filter(|pick| {
            // A change that is gone (undone elsewhere) is no pick.
            let there = match *pick {
                TempoPick::Tempo(Some(index)) => index < self.project.tempo_changes.len(),
                TempoPick::Signature(Some(index)) => index < self.project.signature_changes.len(),
                TempoPick::Tempo(None) | TempoPick::Signature(None) => true,
            };
            there
                && self.clips.selection.is_empty()
                && self.selection.is_none()
                && !self.has_selected_notes()
        })
    }

    /// Selects a handle or flag, and nothing else.
    fn pick_tempo(&mut self, pick: TempoPick) {
        self.clips.selection = Arc::default();
        self.set_selection(None);
        self.piano.selection = Arc::default();
        self.tempo_pick = Some(pick);
    }

    /// Shows or hides the lane.
    pub(crate) fn toggle_tempo_lane(&mut self, cx: &mut Context<'_, Self>) {
        self.tempo_lane = !self.tempo_lane;
        if !self.tempo_lane {
            self.tempo_pick = None;
        }
        cx.notify();
    }

    /// What the arrangement draws of the lane; `None` while it is hidden.
    pub(crate) fn lane_props(&self) -> Option<LaneProps> {
        if !self.tempo_lane {
            return None;
        }
        let typing = self.tempo_typing.as_ref();
        let time = typing.map_or_else(
            || Arc::new(SongTime::of(&self.project)),
            |typing| Arc::clone(&typing.time),
        );
        Some(LaneProps {
            time,
            pick: self.tempo_pick(),
            typing: typing.and_then(|typing| {
                let edit = self.text_edit.as_ref()?;
                matches!(edit.target, TextTarget::TempoValue).then(|| (typing.pick, edit.typed()))
            }),
        })
    }

    /// Commits the song's time `after`, reached from `base` with the tracks `base_tracks` at
    /// a gesture's start: audio clips follow from there, so nothing is rounded twice.
    pub(crate) fn commit_time(
        &mut self,
        label: &'static str,
        (base, base_tracks): (&SongTime, &[Arc<Track>]),
        after: SongTime,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let before = SongTime::of(&self.project);
        if after == before {
            return false;
        }
        let made = arrange::follow_time(base_tracks, &base.map(), &after.map());
        let tracks = self.project.tracks.clone();
        let same =
            tracks.len() == made.len() && tracks.iter().zip(&made).all(|(a, b)| Arc::ptr_eq(a, b));
        let clips = (!same).then(|| {
            Box::new(Edit::SetTracks {
                label,
                before: tracks,
                after: made,
            })
        });
        self.commit(
            Edit::SetTempoMap {
                label,
                before: Arc::new(before),
                after: Arc::new(after),
                clips,
            },
            coalesce,
            cx,
        );
        true
    }

    /// A left press in the lane, `x` in the timeline and `y` from the lane's top.
    pub(crate) fn press_tempo_lane(
        &mut self,
        x: f32,
        y: f32,
        clicks: usize,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.finish_text(true, cx);
        let time = SongTime::of(&self.project);
        let picked = hit(&time, &self.timeline, x, y);
        // The first tempo's value, at the lane's left edge.
        let picked = picked.or_else(|| {
            (in_tempo_part(y) && x < 40.0 && clicks >= 2).then_some(TempoPick::Tempo(None))
        });
        match picked {
            Some(pick) if clicks >= 2 => {
                self.pick_tempo(pick);
                self.type_tempo_value(Arc::new(time), pick, false, cx);
            }
            Some(pick) => {
                self.pick_tempo(pick);
                let start = match pick {
                    TempoPick::Tempo(segment) => time.tempo_of(segment).bpm(),
                    TempoPick::Signature(_) => 0.0,
                };
                self.tempo_drag_base = Some((Arc::new(time), self.project.tracks.clone()));
                self.drag = Some(Drag::TempoLane {
                    pick,
                    press: (x, y),
                    start,
                    vertical: None,
                    moved: false,
                });
            }
            None if clicks >= 2 => {
                let tick = self.tick_at(x, free).max(0.0);
                let added = if in_tempo_part(y) {
                    time.with_tempo_added(tick.round() as u64)
                        .map(|(after, index)| (after, TempoPick::Tempo(Some(index))))
                } else {
                    let bar = nearest_bar(&time.map(), tick);
                    time.with_signature_added(bar)
                        .map(|(after, index)| (after, TempoPick::Signature(Some(index))))
                };
                if let Some((after, pick)) = added {
                    self.pick_tempo(pick);
                    self.type_tempo_value(Arc::new(after), pick, true, cx);
                }
            }
            None => self.tempo_pick = None,
        }
        cx.notify();
    }

    /// Starts typing a change's value; `time` holds it (and the change, when `added`).
    fn type_tempo_value(
        &mut self,
        time: Arc<SongTime>,
        pick: TempoPick,
        added: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.drag = None;
        let text = match pick {
            TempoPick::Tempo(segment) => bpm_text(time.tempo_of(segment)),
            TempoPick::Signature(segment) => signature_text(time.signature_of(segment)),
        };
        self.tempo_typing = Some(TempoTyping { time, pick, added });
        self.text_edit = Some(TextEdit::new(TextTarget::TempoValue, text, true));
        cx.notify();
    }

    /// The typed value entered (`text`) or let go (`None`, Esc): a change just added and
    /// let go leaves nothing behind.
    pub(crate) fn finish_tempo_value(&mut self, text: Option<&str>, cx: &mut Context<'_, Self>) {
        let Some(typing) = self.tempo_typing.take() else {
            return;
        };
        let Some(text) = text else {
            return;
        };
        let base = SongTime::of(&self.project);
        let tracks = self.project.tracks.clone();
        let after = match typing.pick {
            TempoPick::Tempo(segment) => {
                let Ok(bpm) = text.trim().replace(',', ".").parse::<f64>() else {
                    self.notify_user(tr_format!("“{text}” is not a number", text = text), cx);
                    return;
                };
                let Ok(tempo) = Tempo::new((bpm * 100.0).round() / 100.0) else {
                    self.notify_user(
                        tr_format!(
                            "Tempo goes from {least} to {most} BPM",
                            least = Tempo::MIN,
                            most = Tempo::MAX
                        ),
                        cx,
                    );
                    return;
                };
                typing.time.with_tempo(segment, tempo)
            }
            TempoPick::Signature(segment) => {
                let Some(signature) = parse_signature(text) else {
                    self.notify_user(
                        tr("A time signature is beats per bar and a beat note, as 3/4 or 6/8"),
                        cx,
                    );
                    return;
                };
                typing.time.with_signature(segment, signature)
            }
        };
        let label = match (typing.pick, typing.added) {
            (TempoPick::Tempo(_), true) => ADD_TEMPO,
            (TempoPick::Tempo(_), false) => SET_TEMPO,
            (TempoPick::Signature(_), true) => ADD_SIGNATURE,
            (TempoPick::Signature(_), false) => SET_SIGNATURE,
        };
        // Added and entered: the change and its value are one step.
        self.commit_time(label, (&base, &tracks), after, Coalesce::No, cx);
    }

    /// Dragging a handle or flag: sideways moves it on the grid (a signature by bars), up
    /// and down sets a tempo (whole BPM, Shift: 0.01). One undo step for the gesture.
    pub(crate) fn drag_tempo_lane(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::TempoLane {
            pick,
            press,
            start,
            vertical,
            moved,
        }) = self.drag
        else {
            return;
        };
        let Some((base, tracks)) = self.tempo_drag_base.clone() else {
            return;
        };
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let y = f32::from(event.position.y - bounds.origin.y);
        let (dx, dy) = (x - press.0, y - press.1);
        let vertical = match vertical {
            Some(vertical) => vertical,
            None if dx.abs().max(dy.abs()) < DRAG_START => return,
            // A signature has no value to drag.
            None => matches!(pick, TempoPick::Tempo(_)) && dy.abs() > dx.abs(),
        };
        let (after, label) = match pick {
            TempoPick::Tempo(segment) if vertical => {
                let bpm = start - f64::from(dy) * BPM_PER_PX;
                let bpm = if event.modifiers.shift {
                    (bpm * 100.0).round() / 100.0
                } else {
                    bpm.round()
                };
                let Ok(tempo) = Tempo::new(bpm.clamp(Tempo::MIN, Tempo::MAX)) else {
                    return;
                };
                (base.with_tempo(segment, tempo), SET_TEMPO)
            }
            TempoPick::Tempo(Some(index)) => {
                let tick = self.tick_at(x, event.modifiers.alt).max(0.0).round() as u64;
                let gap = self.grid_step().max(1);
                (base.with_tempo_moved(index, tick, gap), MOVE_TEMPO)
            }
            TempoPick::Signature(Some(index)) => {
                let tick = self.timeline.x_to_tick(x).max(0.0);
                let bar = nearest_bar(&base.map(), tick);
                (base.with_signature_moved(index, bar), MOVE_SIGNATURE)
            }
            // The song's first tempo and signature stay at its start.
            TempoPick::Tempo(None) | TempoPick::Signature(None) => return,
        };
        let coalesce = if moved {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let changed = self.commit_time(label, (&base, &tracks), after, coalesce, cx);
        self.drag = Some(Drag::TempoLane {
            pick,
            press,
            start,
            vertical: Some(vertical),
            moved: moved || changed,
        });
    }

    /// Delete on a selected handle or flag: the change goes; the song's first stays.
    pub(crate) fn delete_tempo_pick(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(pick) = self.tempo_pick() else {
            return false;
        };
        let base = SongTime::of(&self.project);
        let tracks = self.project.tracks.clone();
        let (after, label) = match pick {
            TempoPick::Tempo(Some(index)) => (base.without_tempo(index), DELETE_TEMPO),
            TempoPick::Signature(Some(index)) => (base.without_signature(index), DELETE_SIGNATURE),
            TempoPick::Tempo(None) | TempoPick::Signature(None) => {
                self.notify_user(
                    tr("The song's first tempo and signature stay; type to change them"),
                    cx,
                );
                return true;
            }
        };
        self.tempo_pick = None;
        self.commit_time(label, (&base, &tracks), after, Coalesce::No, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> SongTime {
        SongTime {
            tempo: Tempo::new(120.0).expect("tempo"),
            time_signature: TimeSignature::new(4, 4).expect("signature"),
            tempo_changes: vec![justice_core::TempoChange {
                tick: 3_840,
                tempo: Tempo::new(90.0).expect("tempo"),
            }],
            signature_changes: vec![justice_core::SignatureChange {
                bar: 2,
                signature: TimeSignature::new(3, 4).expect("signature"),
            }],
        }
    }

    #[test]
    fn a_press_takes_the_handle_or_flag_under_it() {
        let time = song();
        // 0.05 px a tick: the change at 3840 is at x 192.
        let timeline = Timeline::new(48.0, justice_core::TICKS_PER_QUARTER);
        let y = bpm_y(90.0, bpm_range(&time));
        assert_eq!(
            hit(&time, &timeline, 193.0, y),
            Some(TempoPick::Tempo(Some(0)))
        );
        assert_eq!(hit(&time, &timeline, 150.0, y), None);
        // Bar 2 starts at 7680, x 384; its flag reaches to the right.
        assert_eq!(
            hit(&time, &timeline, 390.0, TEMPO_PART + 4.0),
            Some(TempoPick::Signature(Some(0)))
        );
        assert_eq!(
            hit(&time, &timeline, 10.0, TEMPO_PART + 4.0),
            Some(TempoPick::Signature(None))
        );
    }

    #[test]
    fn a_signature_lands_on_the_nearest_bar_line() {
        let map = song().map();
        // 4/4 bars to 7680, then 3/4: 7680 + 2880 = 10 560.
        assert_eq!(nearest_bar(&map, 9_000.0), 2);
        assert_eq!(nearest_bar(&map, 9_200.0), 3);
        assert_eq!(nearest_bar(&map, 1_000.0), 0);
    }

    #[test]
    fn typed_signatures_are_read() {
        let three_four = TimeSignature::new(3, 4).expect("signature");
        assert_eq!(parse_signature(" 3 / 4 "), Some(three_four));
        assert_eq!(parse_signature("3/5"), None);
        assert_eq!(parse_signature("7"), None);
    }

    #[test]
    fn the_line_keeps_inside_its_part() {
        let range = bpm_range(&song());
        for bpm in [20.0, 90.0, 120.0, 999.0] {
            let y = bpm_y(bpm, range);
            assert!((0.0..TEMPO_PART).contains(&y), "{bpm}: {y}");
        }
        assert!(bpm_y(120.0, range) < bpm_y(90.0, range));
    }
}
