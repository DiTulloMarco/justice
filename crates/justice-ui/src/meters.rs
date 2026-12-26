//! Level meters on the mixer strips.
//!
//! Meters change on every frame, so they are not part of the cached mixer region
//! (`docs/gpui.md`, rule 3). The cached fader paints two empty meter wells; a [`slot`] over them
//! records where they were laid out, and [`overlay`], painted over the mixer by the workspace
//! on every frame, fills them with the left and right levels the engine reports.

use crate::{
    theme::Theme,
    widgets::{FADER_CAP_HEIGHT, METER_WELL_STEP, METER_WELL_WIDTH, METER_WELLS_X},
};
use gpui::{
    Bounds, Canvas, ContentMask, Pixels, Rgba, Window, canvas, div, fill, point, prelude::*, px,
    size,
};
use justice_engine::EngineHandle;
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

/// Slot key of the master strip; tracks use their index.
pub(crate) const MASTER: usize = usize::MAX;
/// Slot key of the master's loudness readout.
const LOUDNESS: usize = usize::MAX - 1;
/// Rows of the loudness readout, their height, and its width.
const LOUDNESS_ROWS: f32 = 5.0;
const LOUDNESS_ROW: f32 = 14.0;
const LOUDNESS_WIDTH: f32 = 70.0;

/// Width of a well in a track header, and the gap between two wells anywhere.
const HEADER_WELL: f32 = 2.0;
const WELL_GAP: f32 = METER_WELL_STEP - METER_WELL_WIDTH;

/// Lowest level shown, in dBFS; the top of a meter is +6 dBFS.
const FLOOR_DB: f32 = -60.0;
/// Above this the meter turns to the warning colour.
const WARN_DB: f32 = -12.0;
/// How fast a meter falls after a peak, in dB per second.
const FALL_DB_PER_SECOND: f32 = 24.0;
/// How long a peak's line stays before it falls with the meter, in seconds.
const HOLD_SECONDS: f32 = 2.5;

/// Where each meter was laid out, and the clip of its strip (a strip scrolled under the master
/// strip is partly hidden).
#[derive(Clone, Default)]
pub(crate) struct MeterSlots(Rc<RefCell<HashMap<usize, Slot>>>);

/// A meter's wells, and the visible part of its strip.
type Slot = (Bounds<Pixels>, Bounds<Pixels>);

impl PartialEq for MeterSlots {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl MeterSlots {
    /// Forgets every position: the region that reports them is being built again.
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// Forgets the positions of the tracks `shown` turns down: a strip reports its own only
    /// when it is laid out, not when it is drawn from its cache.
    pub(crate) fn keep(&self, shown: impl Fn(usize) -> bool) {
        self.0
            .borrow_mut()
            .retain(|key, _| [MASTER, LOUDNESS].contains(key) || shown(*key));
    }
}

/// A track header's slim meter: two empty wells as tall as the parent, filled by [`overlay`].
pub(crate) fn header_meter(t: &Theme, slots: &MeterSlots, key: usize) -> impl IntoElement {
    let slots = slots.0.clone();
    let well = || div().h_full().w(px(HEADER_WELL)).bg(t.canvas);
    div()
        .relative()
        .flex()
        .flex_none()
        .justify_between()
        .h_full()
        .w(px(2.0 * HEADER_WELL + WELL_GAP))
        .child(well())
        .child(well())
        .child(
            canvas(
                move |bounds, window, _| {
                    let clip = window.content_mask().bounds;
                    slots.borrow_mut().insert(key, (bounds, clip));
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
}

/// Placed over a fader (`widgets::fader`), in a relatively positioned parent of the same
/// size: records where the fader's meter wells were laid out.
pub(crate) fn slot(slots: &MeterSlots, key: usize) -> impl IntoElement {
    let slots = slots.0.clone();
    div()
        .absolute()
        .top(px(FADER_CAP_HEIGHT / 2.0))
        .bottom(px(FADER_CAP_HEIGHT / 2.0))
        .left(px(METER_WELLS_X))
        .w(px(METER_WELL_STEP + METER_WELL_WIDTH))
        .child(
            canvas(
                move |bounds, window, _| {
                    let clip = window.content_mask().bounds;
                    slots.borrow_mut().insert(key, (bounds, clip));
                },
                |_, (), _, _| {},
            )
            .size_full(),
        )
}

/// Under the master fader: records where the loudness readout goes; [`overlay`] writes it.
pub(crate) fn loudness_slot(slots: &MeterSlots) -> impl IntoElement {
    let slots = slots.0.clone();
    div()
        .flex()
        .flex_col()
        .justify_end()
        .flex_none()
        .w(px(LOUDNESS_WIDTH))
        .pb(px(18.0))
        .child(
            div()
                .flex_none()
                .w_full()
                .h(px(LOUDNESS_ROWS * LOUDNESS_ROW))
                .child(
                    canvas(
                        move |bounds, window, _| {
                            let clip = window.content_mask().bounds;
                            slots.borrow_mut().insert(LOUDNESS, (bounds, clip));
                        },
                        |_, (), _, _| {},
                    )
                    .size_full(),
                ),
        )
}

/// Levels on screen: peaks from the engine, falling at a fixed rate, and each meter's
/// highest recent peak, held a moment as a line before it falls too.
#[derive(Default)]
pub(crate) struct Levels {
    tracks: Vec<[Meter; 2]>,
    master: [Meter; 2],
    updated: Option<Instant>,
    /// The master's loudness, as the engine last measured it.
    loudness: Option<justice_engine::MasterLoudness>,
}

/// One meter: its level, and its held peak with how long it has been held, in seconds.
#[derive(Clone, Copy, Default)]
struct Meter {
    level: f32,
    held: f32,
    held_for: f32,
}

impl Meter {
    /// Follows a new peak (`None` when the engine sent none) over `elapsed` seconds, in
    /// which a level falls by `fall`.
    fn follow(&mut self, peak: Option<f32>, elapsed: f32, fall: f32) {
        let fallen = self.level * fall;
        self.level = peak.map_or(fallen, |peak| peak.max(fallen));
        if self.level < db_to_gain(FLOOR_DB) {
            self.level = 0.0;
        }
        if self.level >= self.held {
            self.held = self.level;
            self.held_for = 0.0;
        } else {
            self.held_for += elapsed;
            if self.held_for > HOLD_SECONDS {
                // Falls as the meter does, and catches the meter's next peak on its way.
                self.held = (self.held * fall).max(self.level);
            }
        }
        if self.held < db_to_gain(FLOOR_DB) {
            self.held = 0.0;
        }
    }

    fn is_on(&self) -> bool {
        self.level > 0.0 || self.held > 0.0
    }
}

impl Levels {
    /// Takes the peaks since the last frame. Returns whether any meter is above the floor,
    /// that is whether another frame is needed.
    pub(crate) fn update(&mut self, engine: Option<&EngineHandle>, tracks: usize) -> bool {
        let now = Instant::now();
        let elapsed = self
            .updated
            .map_or(0.0, |at| now.duration_since(at).as_secs_f32());
        self.updated = Some(now);
        let fall = db_to_gain(-FALL_DB_PER_SECOND * elapsed);
        self.tracks.resize(tracks, [Meter::default(); 2]);
        let ballistic = |shown: &mut [Meter; 2], peak: [f32; 2]| {
            for (shown, peak) in shown.iter_mut().zip(peak) {
                shown.follow(peak.is_finite().then_some(peak), elapsed, fall);
            }
        };
        let (meters, master) = match engine {
            Some(engine) => (Some(engine.meters()), engine.telemetry().take_master_peak()),
            None => (None, [0.0; 2]),
        };
        self.loudness = engine.map(|engine| engine.telemetry().loudness());
        for (index, shown) in self.tracks.iter_mut().enumerate() {
            ballistic(shown, meters.map_or([0.0; 2], |meters| meters.take(index)));
        }
        ballistic(&mut self.master, master);
        if !self.is_active() {
            self.updated = None;
        }
        self.is_active()
    }

    fn is_active(&self) -> bool {
        let on = |meters: &[Meter; 2]| meters.iter().any(Meter::is_on);
        on(&self.master) || self.tracks.iter().any(on)
    }

    fn snapshot(&self) -> Vec<(usize, [Meter; 2])> {
        self.tracks
            .iter()
            .copied()
            .enumerate()
            .chain(std::iter::once((MASTER, self.master)))
            .collect()
    }
}

/// Paints every meter into its slot. Laid over the mixer panel; paints nothing outside it.
pub(crate) fn overlay(t: &Theme, slots: &MeterSlots, levels: &Levels) -> Canvas<()> {
    let slots = slots.0.clone();
    let loudness = levels.loudness;
    let levels = levels.snapshot();
    let (text, muted, warn) = (t.text, t.text_muted, t.meter_warn);
    let colors = Colors {
        ok: t.meter_ok,
        warn: t.meter_warn,
        clip: t.meter_clip,
    };
    canvas(
        |_, _, _| {},
        move |area, (), window, cx| {
            let slots = slots.borrow();
            if let (Some((bounds, clip)), Some(reading)) = (slots.get(&LOUDNESS), loudness)
                && let Some(mask) = clip.intersect(&area).nonempty()
            {
                window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                    paint_loudness(window, cx, *bounds, &reading, [text, muted, warn]);
                });
            }
            for (key, [left, right]) in &levels {
                let Some((bounds, clip)) = slots.get(key) else {
                    continue;
                };
                let Some(mask) = clip.intersect(&area).nonempty() else {
                    continue;
                };
                window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                    let (width, step) = well_places(f32::from(bounds.size.width));
                    let well = |index: f32| {
                        Bounds::new(
                            point(bounds.origin.x + px(index * step), bounds.origin.y),
                            size(px(width), bounds.size.height),
                        )
                    };
                    paint_meter(window, well(0.0), left.level, &colors);
                    paint_meter(window, well(1.0), right.level, &colors);
                    // Header meters are too slim for a held peak; the mixer's show it.
                    if f32::from(bounds.size.width) > 2.0 * HEADER_WELL + WELL_GAP {
                        paint_held(window, well(0.0), left.held, colors.clip);
                        paint_held(window, well(1.0), right.held, colors.clip);
                    }
                    // The master's RMS (400 ms), as a line across both wells: the body
                    // of the sound under its peaks.
                    if *key == MASTER
                        && let Some(y) = loudness.and_then(|reading| rms_line(reading.rms_db))
                    {
                        let top = bounds.origin.y + bounds.size.height * (1.0 - y);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x, top - px(1.0)),
                                size(px(METER_WELL_STEP + METER_WELL_WIDTH), px(2.0)),
                            ),
                            text,
                        ));
                    }
                });
            }
        },
    )
}

/// Short-term and integrated LUFS, true peak and the limiter's gain reduction, one per row:
/// a label on the left, the value on the right.
fn paint_loudness(
    window: &mut Window,
    cx: &mut gpui::App,
    bounds: Bounds<Pixels>,
    reading: &justice_engine::MasterLoudness,
    [text, muted, warn]: [Rgba; 3],
) {
    let font = gpui::font(crate::theme::mono_font());
    let number = |value: f32| {
        if value.is_finite() {
            format!("{value:.1}")
        } else {
            "–".to_owned()
        }
    };
    // Below the meter's own gate (as the sound dies away after a stop) there is no loudness
    // to speak of.
    let loudness = |value: f32| {
        number(if value < -70.0 {
            f32::NEG_INFINITY
        } else {
            value
        })
    };
    let reduction = if reading.gain_reduction_db < -0.05 {
        number(reading.gain_reduction_db)
    } else {
        "0.0".to_owned()
    };
    let rows = [
        ("LUFS", String::new(), muted),
        ("S", loudness(reading.short_term), text),
        ("I", loudness(reading.integrated), text),
        (
            "TP",
            number(reading.true_peak_db),
            if reading.true_peak_db > -1.0 {
                warn
            } else {
                text
            },
        ),
        (
            "GR",
            reduction,
            if reading.gain_reduction_db < -0.05 {
                warn
            } else {
                muted
            },
        ),
    ];
    let size = px(10.0);
    for (row, (label, value, color)) in rows.into_iter().enumerate() {
        let y = bounds.origin.y + px(row as f32 * LOUDNESS_ROW);
        crate::widgets::paint_text(
            window,
            cx,
            label,
            &font,
            size,
            muted,
            point(bounds.origin.x, y),
            crate::widgets::Align::Left,
        );
        // Right-aligned: shape once to measure.
        let width = window
            .text_system()
            .shape_line(
                value.clone().into(),
                size,
                &[gpui::TextRun {
                    len: value.len(),
                    font: font.clone(),
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width;
        crate::widgets::paint_text(
            window,
            cx,
            &value,
            &font,
            size,
            color,
            point(bounds.origin.x + bounds.size.width - px(6.0) - width, y),
            crate::widgets::Align::Left,
        );
    }
}

struct Colors {
    ok: Rgba,
    warn: Rgba,
    clip: Rgba,
}

fn paint_meter(window: &mut Window, bounds: Bounds<Pixels>, level: f32, colors: &Colors) {
    if level <= 0.0 {
        return;
    }
    let height = f32::from(bounds.size.height);
    let bottom = bounds.origin.y + bounds.size.height;
    let to_px = |db: f32| position(db) * height;
    let top = to_px(gain_to_db(level));
    // Green to -12 dB, yellow to 0 dB, red above.
    for (from, to, color) in [
        (0.0, to_px(WARN_DB), colors.ok),
        (to_px(WARN_DB), to_px(0.0), colors.warn),
        (to_px(0.0), height, colors.clip),
    ] {
        let to = to.min(top);
        if to <= from {
            continue;
        }
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.origin.x, bottom - px(to)),
                size(bounds.size.width, px(to - from)),
            ),
            color,
        ));
    }
}

/// A meter's held peak: a short line across its well, while there is one.
fn paint_held(window: &mut Window, bounds: Bounds<Pixels>, held: f32, color: Rgba) {
    if held <= 0.0 {
        return;
    }
    let y = position(gain_to_db(held)) * f32::from(bounds.size.height);
    window.paint_quad(fill(
        Bounds::new(
            point(
                bounds.origin.x,
                bounds.origin.y + bounds.size.height - px(y) - px(1.0),
            ),
            size(bounds.size.width, px(2.0)),
        ),
        color,
    ));
}

/// Where the RMS line goes, as a height fraction; none when it is silent or off the scale.
fn rms_line(rms_db: f32) -> Option<f32> {
    (rms_db.is_finite() && rms_db > FLOOR_DB).then(|| position(rms_db))
}

/// Height fraction of a level in dBFS.
/// The meter reads on the fader's own scale, beside it.
fn position(db: f32) -> f32 {
    crate::widgets::fader_position(db)
}

/// The width of each of two wells that share `width`, and how far apart they start.
fn well_places(width: f32) -> (f32, f32) {
    let well = (width - WELL_GAP) / 2.0;
    (well, well + WELL_GAP)
}

fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1.0e-9).log10()
}

fn db_to_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

trait NonEmpty: Sized {
    fn nonempty(self) -> Option<Self>;
}

impl NonEmpty for Bounds<Pixels> {
    fn nonempty(self) -> Option<Self> {
        (self.size.width > px(0.0) && self.size.height > px(0.0)).then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rms_line_shows_only_on_the_scale() {
        assert_eq!(rms_line(f32::NEG_INFINITY), None);
        assert_eq!(rms_line(-70.0), None);
        assert_eq!(rms_line(f32::NAN), None);
        assert!(
            (rms_line(-27.0).expect("on the scale") - crate::widgets::fader_position(-27.0)).abs()
                < 1e-6
        );
        assert_eq!(rms_line(12.0), Some(1.0));
    }

    #[test]
    fn meter_scale_runs_from_minus_sixty_to_plus_six() {
        assert_eq!(position(-80.0), 0.0);
        assert_eq!(position(-60.0), 0.0);
        assert!((position(0.0) - crate::widgets::fader_position(0.0)).abs() < 1.0e-6);
        assert_eq!(position(12.0), 1.0);
    }

    #[test]
    fn two_wells_share_the_width_they_are_given() {
        // The mixer's, and a track header's.
        let mixer = METER_WELL_STEP + METER_WELL_WIDTH;
        assert_eq!(well_places(mixer), (METER_WELL_WIDTH, METER_WELL_STEP));
        assert_eq!(
            well_places(2.0 * HEADER_WELL + WELL_GAP),
            (HEADER_WELL, HEADER_WELL + WELL_GAP)
        );
    }

    #[test]
    fn levels_fall_after_a_peak_and_reach_zero() {
        let meter = |level| Meter {
            level,
            held: level,
            held_for: 0.0,
        };
        let mut levels = Levels {
            tracks: vec![[meter(1.0), meter(0.25)]],
            master: [meter(0.5); 2],
            updated: Some(Instant::now() - std::time::Duration::from_millis(500)),
            loudness: None,
        };
        assert!(levels.update(None, 1));
        // Half a second at 24 dB/s: 12 dB down.
        assert!((gain_to_db(levels.tracks[0][0].level) + 12.0).abs() < 0.5);
        levels.updated = Some(Instant::now() - std::time::Duration::from_secs(5));
        assert!(!levels.update(None, 1));
        assert!(levels.tracks[0].iter().all(|meter| !meter.is_on()));
        assert!(levels.master.iter().all(|meter| !meter.is_on()));
    }

    #[test]
    fn a_held_peak_stays_then_falls_to_the_next_peak() {
        let fall = |seconds: f32| db_to_gain(-FALL_DB_PER_SECOND * seconds);
        let mut meter = Meter::default();
        meter.follow(Some(1.0), 0.0, 1.0);
        // The level falls at once, the held peak stays for HOLD_SECONDS.
        for _ in 0..20 {
            meter.follow(None, 0.1, fall(0.1));
        }
        assert!(meter.level < 0.1);
        assert!((meter.held - 1.0).abs() < 1e-6);
        // Then it falls as the meter does, and a new, lower peak stops it.
        for _ in 0..10 {
            meter.follow(None, 0.1, fall(0.1));
        }
        assert!(meter.held < 1.0);
        meter.follow(Some(0.5), 0.1, fall(0.1));
        meter.follow(None, 0.1, fall(0.1));
        assert!((meter.held - 0.5).abs() < 1e-6);
    }
}
