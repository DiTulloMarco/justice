//! Interactive controls: knobs, faders, selectors and pan bound to a [`Param`].
//!
//! Every control behaves the same way (`DESIGN.md` §8):
//! - drag up or down to change the value, Shift for fine control; one drag is one undo step;
//! - scroll to step it; quick successive scrolls are one undo step;
//! - double-click to reset it to its default;
//! - a selector also steps forward on a click.
//!
//! Controls work in normalised travel (`Spec::to_normalized`), so a log-scaled cutoff and a
//! linear pan respond to the pointer the same way. Drags are followed by the workspace's
//! window-wide listener (`docs/gpui.md` rule 10), not by the control itself.

use crate::help::Help as _;
use crate::icons::WaveShape;
use crate::typed_value::Format;
use crate::{
    app::{Drag, Workspace},
    region::WorkspaceHandle,
    theme::Theme,
    widgets,
};
use gpui::{
    AnyElement, Context, Div, MouseButton, MouseDownEvent, Pixels, Point, ScrollWheelEvent, Window,
    div, prelude::*,
};
use justice_core::{Coalesce, DrumParam, Edit, Param, Project};
use justice_i18n::{msg, tr};
use std::time::{Duration, Instant};
use std::{cell::Cell, rc::Rc};

/// Pointer travel, in pixels, that sweeps a knob across its whole range.
const KNOB_TRAVEL: f32 = 200.0;
/// Shift divides the speed of a drag by this.
const FINE: f64 = 10.0;
/// Scroll steps closer together than this are one undo step.
const WHEEL_GESTURE: Duration = Duration::from_millis(600);
/// The wheel stays with what it began on until it has rested this long.
const WHEEL_REST: Duration = Duration::from_millis(400);

/// What a turn of the wheel acts on: the control it began on, or the panel (`None`), so
/// that controls passing under the pointer are not turned as well.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wheel(Option<(Option<Param>, Instant)>);

impl Wheel {
    /// A turn over `target` at `now`: whether it acts there. What holds the wheel goes on
    /// holding it, whatever it is over, until it rests.
    fn takes(&mut self, target: Option<Param>, now: Instant) -> bool {
        let held = self
            .0
            .filter(|(_, last)| now.saturating_duration_since(*last) < WHEEL_REST)
            .map_or(target, |(owner, _)| owner);
        self.0 = Some((held, now));
        held == target
    }

    /// Whether the panel holds the wheel.
    fn is_panels(&self) -> bool {
        matches!(self.0, Some((None, _)))
    }
}
/// Travel of one scroll step, for continuous parameters.
const WHEEL_STEP: f64 = 0.02;

/// A rotary knob for `param`. `format` writes the value under it.
pub(crate) fn knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    label: &'static str,
    format: Format,
) -> AnyElement {
    let spec = param.spec();
    let value = param.get(project).unwrap_or(spec.default);
    bind(
        div().child(widgets::knob(
            t,
            label,
            format(value),
            spec.to_normalized(value) as f32,
            spec.bipolar,
        )),
        ws,
        param,
        || KNOB_TRAVEL,
        marker(t, project, param),
        Some((format, Some(KNOB_NUMBER))),
    )
}

/// The colour of the dot that marks a control: red for one with automation, accent for one
/// bound to a MIDI controller.
pub(crate) fn marker(t: &Theme, project: &Project, param: Param) -> Option<gpui::Rgba> {
    if crate::automation::is_automated(project, param) {
        return Some(t.record);
    }
    project
        .midi_map
        .iter()
        .any(|mapping| mapping.param == param)
        .then_some(t.accent)
}

/// The mixer's pan knob for `param`: drag, scroll, double-click to centre.
pub(crate) fn pan_knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
) -> AnyElement {
    let value = param.get(project).unwrap_or(param.spec().default);
    small_knob(t, ws, project, param, widgets::pan_knob(t, value as f32))
}

/// A small volume knob for `param`, on the fader's scale: drag, scroll, double-click for its
/// default.
pub(crate) fn volume_knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
) -> AnyElement {
    let value = param.get(project).unwrap_or(param.spec().default);
    let knob = widgets::volume_knob(t, travel_of(param, value) as f32);
    small_knob(t, ws, project, param, knob)
}

/// `picture` as a small knob for `param`.
pub(crate) fn small_knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    picture: AnyElement,
) -> AnyElement {
    bind(
        // The strip around it shows a hand; a knob keeps the default arrow.
        div().cursor(gpui::CursorStyle::Arrow).child(picture),
        ws,
        param,
        || KNOB_TRAVEL,
        marker(t, project, param),
        None,
    )
}

/// How a track header's knob for `param`, its volume or pan, looks at `value`.
pub(crate) fn header_knob(t: &Theme, param: Param, value: f64) -> widgets::SmallKnob {
    match param {
        Param::TrackPan(_) => widgets::SmallKnob::pan(t, value as f32),
        _ => widgets::SmallKnob::level(t, travel_of(param, value) as f32, t.accent),
    }
}

/// A send's knob for `param` (a [`Param::Send`]): drag, scroll, double-click for off.
pub(crate) fn send_knob(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    pre_fader: bool,
) -> AnyElement {
    let spec = param.spec();
    let value = param.get(project).unwrap_or(spec.default);
    bind(
        div()
            .cursor(gpui::CursorStyle::Arrow)
            .child(widgets::send_knob(
                t,
                travel_of(param, value) as f32,
                pre_fader,
            )),
        ws,
        param,
        // Most of a send's range is quiet: a shorter travel brings it in sooner.
        || SEND_TRAVEL,
        marker(t, project, param),
        None,
    )
}

/// Pointer travel that sweeps a send knob across its range.
const SEND_TRAVEL: f32 = 120.0;

/// A selector for a stepped `param`: shows `names[value]`; a click steps to the next one.
pub(crate) fn selector(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    label: &'static str,
    names: &'static [&'static str],
) -> AnyElement {
    let spec = param.spec();
    let value = param.get(project).unwrap_or(spec.default);
    let name = names
        .get((value - spec.min).round() as usize)
        .map_or("?", |name| tr(name));
    let on_down = ws.listener(move |this, event: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        if event.click_count == 1 {
            this.step_param(param, 1.0, true, Coalesce::No, cx);
        }
    });
    let button = widgets::selector(t, label, name).on_mouse_down(MouseButton::Left, on_down);
    choice(t, ws, project, param, button)
}

/// The synth's waveforms, in the order of its parameter's values.
const WAVES: [&str; 4] = [
    msg("Sine: the pure tone, with nothing for the filter to cut"),
    msg("Saw: bright and full"),
    msg("Square: hollow; PW sets how wide the pulse is"),
    msg("Triangle: soft, a little brighter than a sine"),
];

/// The synth's wave for `param`: a button for each shape, the pulse as wide as `width`.
pub(crate) fn wave_picker(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    width: f32,
) -> AnyElement {
    let spec = param.spec();
    let chosen = param.get(project).unwrap_or(spec.default) - spec.min;
    let shapes = [
        WaveShape::Sine,
        WaveShape::Saw,
        WaveShape::pulse(width),
        WaveShape::Triangle,
    ];
    let buttons = shapes.into_iter().enumerate().map(|(index, shape)| {
        let on_down = ws.listener(move |this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.set_param(param, spec.min + index as f64, Coalesce::No, cx);
        });
        widgets::wave_button(t, ("wave", index), shape, chosen.round() as usize == index)
            .on_mouse_down(MouseButton::Left, on_down)
            .hint(tr(WAVES[index]), None)
    });
    let row = widgets::labelled(
        t,
        tr("Wave"),
        div().flex().gap(gpui::px(2.0)).children(buttons),
    );
    choice(t, ws, project, param, row)
}

/// A row of small named buttons for `param`, one per choice: (name, "Full name: what it does").
pub(crate) fn chip_picker(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    choices: &'static [(&'static str, &'static str)],
) -> AnyElement {
    let spec = param.spec();
    let chosen = param.get(project).unwrap_or(spec.default) - spec.min;
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    let buttons = choices.iter().enumerate().map(|(index, (name, help))| {
        let lit = chosen.round() as usize == index;
        div()
            .id(("choice", index))
            .flex()
            .items_center()
            .h(gpui::px(16.0))
            .px(gpui::px(5.0))
            .rounded(crate::theme::RADIUS_SMALL)
            .bg(if lit {
                widgets::menu_open(t)
            } else {
                t.control
            })
            .text_size(crate::theme::FONT_SMALL)
            .text_color(if lit { t.text } else { t.text_muted })
            .when(!lit, |button| button.hover(move |style| style.bg(hover)))
            .child(tr(name))
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_param(param, spec.min + index as f64, Coalesce::No, cx);
                }),
            )
            .hint(tr(help), None)
    });
    let row = div().flex().gap(gpui::px(2.0)).children(buttons);
    choice(t, ws, project, param, row)
}

/// What every control that picks one of a few has: scrolling steps it, a right-click opens
/// its menu, and it shows whether it is automated or mapped.
fn choice(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    control: Div,
) -> AnyElement {
    // Its place, for MIDI Learn's outline.
    let spot = crate::arrangement::BoundsCell::default();
    div()
        .cursor_pointer()
        .child(crate::effect_picker::report_bounds(spot.clone()))
        .on_mouse_down(
            MouseButton::Right,
            ws.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.midi.pressed_control = spot.0.get().map(|bounds| (param, bounds));
                this.open_menu_at(
                    crate::menu::MenuKind::Control(param),
                    event.position,
                    window,
                    cx,
                );
            }),
        )
        .on_scroll_wheel(ws.listener(move |this, event, window, cx| {
            this.wheel_param(param, event, window, cx);
        }))
        .relative()
        .help(crate::help::choice_text(param))
        .child(control)
        .when_some(marker(t, project, param), |element, color| {
            element.child(
                div()
                    .absolute()
                    .top(gpui::px(1.0))
                    .right(gpui::px(1.0))
                    .size(gpui::px(5.0))
                    .rounded_full()
                    .bg(color),
            )
        })
        .into_any_element()
}

/// A volume fader for `param`; the cap follows the pointer.
/// A fader filling the height its parent gives it (`h_full`).
pub(crate) fn fader(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
) -> AnyElement {
    let value = param.get(project).unwrap_or(param.spec().default);
    // The cap travels the well minus its own height; dragging by that much sweeps the range.
    // The well is as tall as the last layout made it.
    let travel = Rc::new(Cell::new(
        widgets::FADER_MIN_HEIGHT - widgets::FADER_CAP_HEIGHT,
    ));
    let laid_out = travel.clone();
    let fader = widgets::fader(t, value as f32, move |height| {
        laid_out.set(height - widgets::FADER_CAP_HEIGHT);
    });
    bind(
        div().h_full().child(fader),
        ws,
        param,
        move || travel.get(),
        marker(t, project, param),
        None,
    )
}

/// A dragged text value, such as a strip's pan; a double-click types it.
pub(crate) fn value_text(
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    format: Format,
) -> Div {
    let value = param.get(project).unwrap_or(param.spec().default);
    let element = bind(
        // Every value looks the same: one face with digits of one width, one size.
        div()
            .font_family(crate::theme::mono_font())
            .text_size(crate::theme::FONT_SMALL)
            .child(format(value)),
        ws,
        param,
        || KNOB_TRAVEL,
        None,
        Some((format, None)),
    );
    div().child(element)
}

/// A small slider lying down, `width` long; a double-click resets it.
pub(crate) fn slider(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    width: f32,
) -> AnyElement {
    let value = param.get(project).unwrap_or(param.spec().default);
    let at = travel_of(param, value).clamp(0.0, 1.0) as f32;
    bind(
        div()
            .flex()
            .flex_none()
            .items_center()
            .w(gpui::px(width))
            .h(gpui::px(18.0))
            .cursor_pointer()
            .child(
                div()
                    .w_full()
                    .h(gpui::px(6.0))
                    .rounded(gpui::px(3.0))
                    .bg(t.canvas)
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(at))
                            .rounded(gpui::px(3.0))
                            .bg(t.text_muted),
                    ),
            ),
        ws,
        param,
        move || width,
        marker(t, project, param),
        None,
    )
}

/// Height of the number at a knob's foot.
const KNOB_NUMBER: f32 = 15.0;

/// Makes `element` a control for `param`: drag, scroll, double-click reset, and a right-click
/// menu (MIDI Learn). `number` is how it writes its value and how much of its foot the number
/// takes (`None`: all of it is the number): a double-click there types a value instead.
fn bind(
    element: Div,
    ws: &WorkspaceHandle,
    param: Param,
    travel: impl Fn() -> f32 + 'static,
    marker: Option<gpui::Rgba>,
    number: Option<(Format, Option<f32>)>,
) -> AnyElement {
    let place = crate::arrangement::BoundsCell::default();
    let spot = place.clone();
    element
        .relative()
        .help(if matches!(number, Some((_, None))) {
            crate::help::value_text(param)
        } else {
            crate::help::param_text(param)
        })
        // Its place, for typing a value into its number and for MIDI Learn's outline.
        .child(crate::effect_picker::report_bounds(place.clone()))
        .when_some(marker, |element, color| {
            element.child(
                div()
                    .absolute()
                    .top(gpui::px(1.0))
                    .right(gpui::px(1.0))
                    .size(gpui::px(5.0))
                    .rounded_full()
                    .bg(color),
            )
        })
        .on_mouse_down(
            MouseButton::Right,
            ws.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.midi.pressed_control = spot.0.get().map(|bounds| (param, bounds));
                this.open_menu_at(
                    crate::menu::MenuKind::Control(param),
                    event.position,
                    window,
                    cx,
                );
            }),
        )
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                // The strip or panel behind the control must not react to it.
                cx.stop_propagation();
                this.select_track_of(param, cx);
                let number = number.and_then(|(format, foot)| {
                    let mut at = place.0.get()?;
                    if let Some(foot) = foot {
                        at.origin.y = at.bottom() - gpui::px(foot);
                        at.size.height = gpui::px(foot);
                    }
                    (event.position.y >= at.top()).then_some((format, at))
                });
                if event.click_count >= 2
                    && let Some((format, at)) = number
                {
                    this.type_value(param, format, at, cx);
                } else if event.click_count >= 2 {
                    this.reset_param(param, cx);
                } else {
                    this.start_param_drag(param, event.position, travel());
                }
            }),
        )
        .on_scroll_wheel(ws.listener(move |this, event, window, cx| {
            this.wheel_param(param, event, window, cx);
        }))
        .into_any_element()
}

/// A value's place on its control's travel, 0..=1: the fader's scale for volumes and the
/// send scale for sends (both finer around 0 dB), else the parameter's own. The values
/// saved stay in dB: only the travel differs.
fn travel_of(param: Param, value: f64) -> f64 {
    match param {
        Param::TrackVolume(_) | Param::MasterVolume => {
            f64::from(widgets::fader_position(value as f32))
        }
        Param::Send(..) => f64::from(widgets::send_position(value as f32)),
        _ => param.spec().to_normalized(value),
    }
}

/// The value at a place on the travel: the inverse of [`travel_of`].
fn value_at(param: Param, position: f64) -> f64 {
    let spec = param.spec();
    let at = position.clamp(0.0, 1.0) as f32;
    match param {
        Param::TrackVolume(_) | Param::MasterVolume => {
            spec.quantize(f64::from(widgets::fader_db(at)))
        }
        Param::Send(..) => spec.quantize(f64::from(widgets::send_db(at))),
        _ => spec.from_normalized(position),
    }
}

/// How far a drag has moved `param`, in pixels: up is more. A pan, and a pad's level (a
/// slider lying down), also follow the pointer sideways, as they read: right is more.
fn travelled(param: Param, from: Point<Pixels>, to: Point<Pixels>) -> f64 {
    let up = f64::from(f32::from(from.y - to.y));
    match param {
        Param::TrackPan(_) | Param::Drum(_, _, DrumParam::Pan | DrumParam::Level) => {
            up + f64::from(f32::from(to.x - from.x))
        }
        _ => up,
    }
}

impl Workspace {
    /// Starts dragging a control. Nothing changes until the pointer moves.
    fn start_param_drag(&mut self, param: Param, from: Point<Pixels>, travel: f32) {
        let spec = param.spec();
        let start = self.param_value(param).unwrap_or(spec.default);
        self.drag = Some(Drag::Param {
            param,
            from,
            start: travel_of(param, start),
            travel,
            fine: false,
            committed: false,
        });
    }

    /// Follows a control drag: the travel since the start sets the value (`travelled`).
    pub(crate) fn drag_param(&mut self, to: Point<Pixels>, fine: bool, cx: &mut Context<'_, Self>) {
        let Some(Drag::Param {
            param,
            mut from,
            mut start,
            travel,
            fine: was_fine,
            committed,
        }) = self.drag
        else {
            return;
        };
        let speed = |fine: bool| if fine { FINE } else { 1.0 } * f64::from(travel.max(1.0));
        if fine != was_fine {
            // Shift pressed or released mid-drag: carry on from here at the new speed,
            // without a jump.
            start += travelled(param, from, to) / speed(was_fine);
            from = to;
        }
        let position = start + travelled(param, from, to) / speed(fine);
        // Choices move a whole step at a time; rounding happens in `from_normalized`.
        let value = value_at(param, position);
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let changed = self.set_param(param, value, coalesce, cx);
        self.drag = Some(Drag::Param {
            param,
            from,
            start,
            travel,
            fine,
            committed: committed || changed,
        });
    }

    /// The wheel reached a scrolling panel: no control under the pointer took it.
    pub(crate) fn note_panel_scroll(&mut self) {
        self.wheel.takes(None, Instant::now());
    }

    /// Whether the wheel now turns `param`; false in the middle of a scroll that began on
    /// the panel or on another control. Only the panel's own scroll goes on to it.
    pub(crate) fn wheel_turns(&mut self, param: Param, cx: &mut Context<'_, Self>) -> bool {
        let turns = self.wheel.takes(Some(param), Instant::now());
        if !self.wheel.is_panels() {
            cx.stop_propagation();
        }
        turns
    }

    /// Scrolling over a control steps it, unless the scroll began on the panel around it.
    pub(crate) fn wheel_param(
        &mut self,
        param: Param,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.wheel_turns(param, cx) {
            return;
        }
        let delta = event.delta.pixel_delta(window.line_height());
        let amount = f32::from(delta.y - delta.x);
        if amount == 0.0 {
            return;
        }
        let coalesce = match self.last_param_wheel {
            Some((last, at)) if last == param && at.elapsed() < WHEEL_GESTURE => {
                Coalesce::WithPrevious
            }
            _ => Coalesce::No,
        };
        self.last_param_wheel = Some((param, Instant::now()));
        let direction = f64::from(amount.signum());
        let fine = if event.modifiers.shift {
            1.0 / FINE
        } else {
            1.0
        };
        self.step_param(param, direction * fine, false, coalesce, cx);
    }

    /// Moves a parameter by `steps`: one whole choice for stepped parameters (wrapping past
    /// the last when `wrap`), otherwise `WHEEL_STEP` of travel per step.
    fn step_param(
        &mut self,
        param: Param,
        steps: f64,
        wrap: bool,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) {
        let spec = param.spec();
        let value = self.param_value(param).unwrap_or(spec.default);
        let next = match spec.choices() {
            Some(choices) => {
                let index = ((value - spec.min) / spec.step).round() + steps.signum();
                let index = if wrap {
                    index.rem_euclid(choices as f64)
                } else {
                    index
                };
                spec.min + index * spec.step
            }
            None => value_at(param, travel_of(param, value) + steps * WHEEL_STEP),
        };
        self.set_param(param, next, coalesce, cx);
    }

    /// Double-click: back to the default value, as one undo step.
    pub(crate) fn reset_param(&mut self, param: Param, cx: &mut Context<'_, Self>) {
        self.drag = None;
        self.set_param(param, param.spec().default, Coalesce::No, cx);
    }

    /// Commits a new value for a parameter. Returns true if the project changed.
    pub(crate) fn set_param(
        &mut self,
        param: Param,
        value: f64,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        // An automated parameter: the turn writes automation at the playhead.
        if self.write_automation(param, param.spec().quantize(value), coalesce, cx) {
            return true;
        }
        let Ok(before) = param.get(&self.project) else {
            return false;
        };
        let after = param.spec().quantize(value);
        if after == before {
            return false;
        }
        // A fader of one of several selected tracks moves all of them together.
        if let Param::TrackVolume(track) = param
            && let Some(tracks) = self.group_volume(track, after - before)
        {
            return self.set_tracks(tracks, msg("Set Track Volumes"), coalesce, cx);
        }
        if let Some(changed) = self.set_param_and_reslice(param, after, coalesce, cx) {
            return changed;
        }
        self.commit(
            Edit::SetParam {
                param,
                before,
                after,
            },
            coalesce,
            cx,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_drags_on_the_faders_scale_and_keeps_its_db() {
        let track = justice_core::TrackId::new(1);
        let volume = Param::TrackVolume(track);
        // 0 dB sits where the fader draws it, and comes back as 0 dB.
        assert!((travel_of(volume, 0.0) - f64::from(widgets::fader_position(0.0))).abs() < 1e-9);
        assert!((value_at(volume, travel_of(volume, -9.0)) + 9.0).abs() < 1e-3);
        assert_eq!(value_at(volume, 0.0), -60.0);
        assert_eq!(value_at(volume, 1.0), 6.0);
        // Other parameters keep their own scale.
        let pan = Param::TrackPan(track);
        assert_eq!(travel_of(pan, 0.0), pan.spec().to_normalized(0.0));
    }

    #[test]
    fn a_pan_follows_the_pointer_sideways_too() {
        let track = justice_core::TrackId::new(1);
        let at = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
        let (pan, volume) = (Param::TrackPan(track), Param::TrackVolume(track));
        assert_eq!(travelled(pan, at(10.0, 10.0), at(40.0, 10.0)), 30.0);
        assert_eq!(travelled(pan, at(10.0, 10.0), at(10.0, 0.0)), 10.0);
        assert_eq!(travelled(volume, at(10.0, 10.0), at(40.0, 0.0)), 10.0);
    }

    #[test]
    fn the_wheel_stays_with_what_it_began_on_until_it_rests() {
        let track = justice_core::TrackId::new(1);
        let (a, b) = (Param::TrackVolume(track), Param::TrackPan(track));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut wheel = Wheel::default();
        assert!(wheel.takes(Some(a), at(0)));
        assert!(!wheel.takes(Some(b), at(100)), "another knob passes by");
        assert!(!wheel.is_panels(), "nor does the panel scroll");
        assert!(!wheel.takes(None, at(400)), "the panel too");
        assert!(wheel.takes(Some(a), at(700)), "back on the first");
        assert!(wheel.takes(None, at(1_200)) && wheel.is_panels(), "rested");
        assert!(!wheel.takes(Some(b), at(1_500)));
        assert!(wheel.takes(Some(b), at(2_000)));
    }
}
