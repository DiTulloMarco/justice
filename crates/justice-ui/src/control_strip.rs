//! The piano roll's strip under the notes shows one thing at a time (recording_freeze.png
//! part 2): the velocities, or a controller lane of the clip (pitch bend, the mod wheel…)
//! drawn as a line through its points. The chooser at its left picks which.
//!
//! - A press on the strip adds a point there (on the grid; Alt for anywhere) and drags it.
//! - A press on a point drags it, between its neighbours; a double-click removes it.

use crate::piano_roll::{Geometry, KEYS_WIDTH, VELOCITY_HEIGHT, VELOCITY_PAD};
use crate::{app::Workspace, theme::Theme};
use gpui::{Context, Pixels, Point, Rgba, Window, fill, point, px, size};
use justice_core::controls::{Control, ControlLane};
use justice_core::{Clip, Coalesce, MidiClip};
use justice_i18n::{msg, tr};
use std::sync::Arc;

/// How near a point the pointer grabs it, in pixels.
const POINT_GRAB: f32 = 6.0;
/// How near the middle line a pitch bend point is drawn onto it (0), in pixels.
const MIDDLE_SNAP: f32 = 4.0;

/// The name the chooser shows for what the strip shows (`None`: the velocities).
pub(crate) fn lane_name(shown: Option<Control>) -> String {
    match shown {
        None => tr("Velocity").into(),
        Some(Control::PitchBend) => tr("Pitch bend").into(),
        Some(Control::MOD_WHEEL) => tr("Mod wheel").into(),
        Some(Control::SUSTAIN) => tr("Sustain").into(),
        Some(Control::EXPRESSION) => tr("Expression").into(),
        Some(Control::Cc(number)) => format!("CC {number}"),
    }
}

/// What the chooser offers: the velocities, the usual controls, and any other the clip has.
pub(crate) fn choices(clip: Option<&MidiClip>) -> Vec<Option<Control>> {
    let mut out = vec![
        None,
        Some(Control::PitchBend),
        Some(Control::MOD_WHEEL),
        Some(Control::SUSTAIN),
        Some(Control::EXPRESSION),
    ];
    let mut others: Vec<Control> = clip
        .map(|clip| clip.controls.iter().map(|lane| lane.control).collect())
        .unwrap_or_default();
    others.sort();
    for control in others {
        if !out.contains(&Some(control)) {
            out.push(Some(control));
        }
    }
    out
}

/// The y of `value` in the strip.
pub(crate) fn y_of(g: &Geometry, control: Control, value: f32) -> f32 {
    let (lo, hi) = control.range();
    let share = ((value - lo) / (hi - lo)).clamp(0.0, 1.0);
    g.height - share * (VELOCITY_HEIGHT - VELOCITY_PAD)
}

/// The value at `y` in the strip.
pub(crate) fn value_at(g: &Geometry, control: Control, y: f32) -> f32 {
    let (lo, hi) = control.range();
    let share = ((g.height - y) / (VELOCITY_HEIGHT - VELOCITY_PAD)).clamp(0.0, 1.0);
    lo + (hi - lo) * share
}

/// The value at `y`, pitch bend snapping to 0 near its middle line unless `free` (Alt).
fn drawn_value(g: &Geometry, control: Control, y: f32, free: bool) -> f32 {
    if control == Control::PitchBend && !free && (y - y_of(g, control, 0.0)).abs() <= MIDDLE_SNAP {
        return 0.0;
    }
    value_at(g, control, y)
}

/// Draws `control`'s lane of `clip` in the strip (the caller masks it to the strip): the
/// middle line for pitch bend with its range, the line, and its points.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    window: &mut Window,
    cx: &mut gpui::App,
    t: &Theme,
    font: &gpui::Font,
    g: &Geometry,
    o: Point<Pixels>,
    clip: &MidiClip,
    control: Control,
    color: Rgba,
) {
    let at = |x: f32, y: f32, w: f32, h: f32| {
        gpui::Bounds::new(point(o.x + px(x), o.y + px(y)), size(px(w), px(h)))
    };
    let guide = Rgba { a: 0.14, ..t.text };
    if control == Control::PitchBend {
        let y = y_of(g, control, 0.0).floor();
        window.paint_quad(fill(at(KEYS_WIDTH, y, g.width - KEYS_WIDTH, 1.0), guide));
        for (text, value, dy) in [("+2 st", 1.0, 2.0), ("\u{2212}2 st", -1.0, -14.0)] {
            crate::widgets::paint_text(
                window,
                cx,
                text,
                font,
                crate::theme::FONT_SMALL,
                t.text_muted,
                point(
                    o.x + px(g.width - 22.0),
                    o.y + px(y_of(g, control, value) + dy),
                ),
                crate::widgets::Align::Center,
            );
        }
    }
    let Some(lane) = clip.controls.iter().find(|lane| lane.control == control) else {
        // Nothing drawn yet: where it rests, faint.
        let y = y_of(g, control, control.rest()).floor();
        window.paint_quad(fill(
            at(KEYS_WIDTH, y, g.width - KEYS_WIDTH, 1.0),
            Rgba { a: 0.3, ..color },
        ));
        return;
    };
    let ink = Rgba { a: 0.95, ..color };
    let mut last: Option<f32> = None;
    let mut x = KEYS_WIDTH.floor();
    while x < g.width {
        let Some(value) = lane.value_at(g.tick_at(x + 0.5)) else {
            break;
        };
        let y = y_of(g, control, value);
        // A column from the last y to this one, so a steep line stays joined.
        let (top, bottom) = match last {
            Some(prev) => (prev.min(y), prev.max(y)),
            None => (y, y),
        };
        window.paint_quad(fill(at(x, top - 0.75, 1.0, bottom - top + 1.5), ink));
        last = Some(y);
        x += 1.0;
    }
    for p in &lane.points {
        let x = g.x_of(p.tick as f64);
        if x < KEYS_WIDTH - 4.0 || x > g.width + 4.0 {
            continue;
        }
        window.paint_quad(crate::widgets::disc(
            point(o.x + px(x), o.y + px(y_of(g, control, p.value))),
            3.5,
            ink,
        ));
    }
}

/// The index of the point of `lane` at `x`, `y`, if any.
fn point_at(lane: &ControlLane, g: &Geometry, x: f32, y: f32) -> Option<usize> {
    lane.points
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let dx = g.x_of(p.tick as f64) - x;
            let dy = y_of(g, lane.control, p.value) - y;
            (index, dx.hypot(dy))
        })
        .filter(|(_, distance)| *distance <= POINT_GRAB)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// `lane` with the point at `from` moved to `tick`, kept between its neighbours.
fn moved(lane: &ControlLane, from: u64, tick: u64, value: f32) -> ControlLane {
    let mut out = lane.clone();
    let Some(index) = out.points.iter().position(|p| p.tick == from) else {
        out.put(tick, value);
        return out;
    };
    let low = index.checked_sub(1).map_or(0, |i| out.points[i].tick + 1);
    let high = out.points.get(index + 1).map_or(u64::MAX, |p| p.tick - 1);
    out.points.remove(index);
    out.put(tick.clamp(low, high.max(low)), value);
    out
}

impl Workspace {
    /// Changes the open clip's lane of `control` with `change`, as one edit (a lane left
    /// without points goes). False when nothing changed.
    fn set_clip_lane(
        &mut self,
        control: Control,
        change: impl FnOnce(&mut ControlLane),
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some((index, _)) = self.piano_clip() else {
            return false;
        };
        let Some(target) = self.piano.target else {
            return false;
        };
        let mut tracks = self.project.tracks.clone();
        let Some(Clip::Midi(clip)) = Arc::make_mut(&mut tracks[index])
            .clips
            .iter_mut()
            .find(|clip| clip.id() == target.clip)
        else {
            return false;
        };
        let at = match clip
            .controls
            .iter()
            .position(|lane| lane.control == control)
        {
            Some(at) => at,
            None => {
                clip.controls.push(ControlLane::new(control));
                clip.controls.len() - 1
            }
        };
        change(&mut clip.controls[at]);
        if clip.controls[at].points.is_empty() {
            clip.controls.remove(at);
        }
        self.set_tracks(tracks, label, coalesce, cx)
    }

    /// A press on the strip while it shows `control`, at `x`, `y` in the piano roll.
    pub(crate) fn press_control(
        &mut self,
        control: Control,
        (x, y): (f32, f32),
        double: bool,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some((_, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip()) else {
            return;
        };
        let lane = clip
            .controls
            .iter()
            .find(|lane| lane.control == control)
            .cloned()
            .unwrap_or_else(|| ControlLane::new(control));
        if let Some(index) = point_at(&lane, &g, x, y) {
            let tick = lane.points[index].tick;
            if double {
                self.set_clip_lane(
                    control,
                    |lane| {
                        lane.points.retain(|p| p.tick != tick);
                    },
                    msg("Delete Point"),
                    Coalesce::No,
                    cx,
                );
                return;
            }
            self.drag = Some(crate::app::Drag::ControlPoint {
                control,
                tick,
                committed: false,
            });
            return;
        }
        let tick = self.piano_snap(g.tick_at(x), free).round().max(0.0) as u64;
        let value = drawn_value(&g, control, y, free);
        if self.set_clip_lane(
            control,
            |lane| lane.put(tick, value),
            msg("Add Point"),
            Coalesce::No,
            cx,
        ) {
            self.drag = Some(crate::app::Drag::ControlPoint {
                control,
                tick,
                committed: true,
            });
        }
    }

    /// Follows the pointer while a point of the strip is dragged.
    pub(crate) fn drag_control_point(
        &mut self,
        (control, from, committed): (Control, u64, bool),
        position: Point<Pixels>,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let (Some((bounds, g)), Some((_, clip))) = (self.piano_geometry(), self.piano_clip())
        else {
            return;
        };
        let x = f32::from(position.x - bounds.origin.x);
        let y = f32::from(position.y - bounds.origin.y);
        let Some(lane) = clip.controls.iter().find(|lane| lane.control == control) else {
            return;
        };
        let tick = self.piano_snap(g.tick_at(x), free).round().max(0.0) as u64;
        let after = moved(lane, from, tick, drawn_value(&g, control, y, free));
        let Some(now) = after
            .points
            .iter()
            .find(|p| !lane.points.contains(p))
            .map(|p| p.tick)
        else {
            return;
        };
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        if self.set_clip_lane(
            control,
            |lane| *lane = after,
            msg("Move Point"),
            coalesce,
            cx,
        ) {
            self.drag = Some(crate::app::Drag::ControlPoint {
                control,
                tick: now,
                committed: true,
            });
        }
    }

    /// What the strip shows, from its chooser.
    pub(crate) fn show_piano_lane(&mut self, shown: Option<Control>, cx: &mut Context<'_, Self>) {
        self.piano.shown = shown;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_point_stays_between_its_neighbours() {
        let mut lane = ControlLane::new(Control::PitchBend);
        lane.put(0, 0.0);
        lane.put(480, 0.5);
        lane.put(960, 0.0);
        let out = moved(&lane, 480, 2000, 1.0);
        let ticks: Vec<u64> = out.points.iter().map(|p| p.tick).collect();
        assert_eq!(ticks, vec![0, 959, 960]);
        let out = moved(&lane, 480, 0, -1.0);
        assert_eq!(out.points[1].tick, 1);
        assert_eq!(out.points[1].value, -1.0);
    }

    #[test]
    fn the_chooser_offers_the_usual_controls_and_the_clip_s_own() {
        let mut clip = MidiClip::new(justice_core::ClipId::new(1), "c", 0, 960);
        clip.controls = vec![
            ControlLane::new(Control::Cc(74)),
            ControlLane::new(Control::MOD_WHEEL),
        ];
        let offered = choices(Some(&clip));
        assert_eq!(offered.len(), 6);
        assert_eq!(offered[5], Some(Control::Cc(74)));
        assert_eq!(lane_name(Some(Control::Cc(74))), "CC 74");
    }

    #[test]
    fn pitch_bend_snaps_to_zero_near_its_middle_unless_free() {
        let g = Geometry {
            width: 800.0,
            height: 400.0,
            view: crate::timeline::Timeline::new(96.0, justice_core::TICKS_PER_QUARTER),
            scroll_y: 0.0,
            row: 15.0,
            fold: None,
        };
        let middle = y_of(&g, Control::PitchBend, 0.0);
        assert_eq!(
            drawn_value(&g, Control::PitchBend, middle + 3.0, false),
            0.0
        );
        assert_ne!(drawn_value(&g, Control::PitchBend, middle + 3.0, true), 0.0);
        assert_ne!(
            drawn_value(&g, Control::PitchBend, middle + 6.0, false),
            0.0
        );
        assert_ne!(
            drawn_value(
                &g,
                Control::MOD_WHEEL,
                y_of(&g, Control::MOD_WHEEL, 0.5),
                false
            ),
            0.0
        );
    }
}
