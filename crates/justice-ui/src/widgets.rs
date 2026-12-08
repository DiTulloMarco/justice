//! Small, reusable building blocks: buttons, knobs, faders, readouts.
//!
//! Widgets take the [`Theme`] explicitly so they never reach for globals while painting.

use crate::theme::{self, Theme};
use gpui::{
    Bounds, Div, ElementId, PathBuilder, Pixels, Rgba, Stateful, Window, canvas, div, point,
    prelude::*, px,
};
use std::f32::consts::PI;

/// A small latched chip such as mute or solo.
pub fn chip(
    id: impl Into<ElementId>,
    t: &Theme,
    label: &'static str,
    active: bool,
    color: Rgba,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(px(4.0))
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::BOLD)
        .bg(if active { color } else { t.control })
        .text_color(if active { t.on_accent } else { t.text_muted })
        .when(!active, |chip| {
            let (bg, fg) = (mix_over(t.control, t.text, 0.08), t.text);
            chip.hover(move |style| style.bg(bg).text_color(fg))
        })
        .child(label)
}

/// A rotary parameter: painted knob, label and value.
///
/// `normalized` is 0..=1. Bipolar knobs draw their value arc from the centre.
pub fn knob(t: &Theme, label: &'static str, value: String, normalized: f32, bipolar: bool) -> Div {
    let track = t.control;
    let fill = t.accent;
    let pointer = t.text;
    let normalized = normalized.clamp(0.0, 1.0);

    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.0))
        .w(px(52.0))
        .child(
            div()
                .text_size(px(9.0))
                .text_color(t.text_muted)
                .child(label),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    paint_knob(window, bounds, normalized, bipolar, track, fill, pointer);
                },
            )
            .size(px(32.0)),
        )
        .child(
            div()
                .text_size(px(10.0))
                .font_family(theme::mono_font())
                .text_color(t.text)
                .child(value),
        )
}

/// A labelled discrete value (waveform, filter type) styled like a knob slot.
pub fn selector(t: &Theme, label: &'static str, value: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.0))
        .w(px(52.0))
        .child(
            div()
                .text_size(px(9.0))
                .text_color(t.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(26.0))
                .w(px(46.0))
                .rounded(px(2.0))
                .bg(t.control)
                .border_1()
                .border_color(t.border)
                .text_size(px(10.0))
                .text_color(t.text)
                .child(value),
        )
}

const KNOB_START: f32 = 0.75 * PI;
const KNOB_SWEEP: f32 = 1.5 * PI;

fn paint_knob(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    normalized: f32,
    bipolar: bool,
    track: Rgba,
    fill: Rgba,
    pointer: Rgba,
) {
    let center = bounds.center();
    let outer = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0;
    let ring = outer - 2.0;
    let value_angle = KNOB_START + KNOB_SWEEP * normalized;
    let from = if bipolar {
        KNOB_START + KNOB_SWEEP * 0.5
    } else {
        KNOB_START
    };

    // Value ring: a groove with the value arc laid in it.
    stroke_arc(
        window,
        center,
        ring,
        KNOB_START,
        KNOB_START + KNOB_SWEEP,
        3.0,
        track,
    );
    stroke_arc(
        window,
        center,
        ring,
        from.min(value_angle),
        from.max(value_angle),
        3.0,
        fill,
    );

    // Cap: a raised disc with a pointer line.
    let cap = outer - 6.5;
    window.paint_quad(gpui::quad(
        Bounds::new(
            point(center.x - px(cap), center.y - px(cap)),
            gpui::size(px(cap * 2.0), px(cap * 2.0)),
        ),
        px(cap),
        track,
        px(0.0),
        gpui::transparent_black(),
        gpui::BorderStyle::default(),
    ));
    let mut line = PathBuilder::stroke(px(2.0));
    line.move_to(polar(center, cap * 0.2, value_angle));
    line.line_to(polar(center, cap - 1.0, value_angle));
    if let Ok(path) = line.build() {
        window.paint_path(path, pointer);
    }
}

pub(crate) fn stroke_arc(
    window: &mut Window,
    center: gpui::Point<Pixels>,
    radius: f32,
    from: f32,
    to: f32,
    width: f32,
    color: Rgba,
) {
    if to - from < 0.01 {
        return;
    }
    let segments = ((to - from) / (PI / 24.0)).ceil().max(1.0) as usize;
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(polar(center, radius, from));
    for step in 1..=segments {
        let angle = from + (to - from) * step as f32 / segments as f32;
        builder.line_to(polar(center, radius, angle));
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn polar(center: gpui::Point<Pixels>, radius: f32, angle: f32) -> gpui::Point<Pixels> {
    point(
        center.x + px(radius * angle.cos()),
        center.y + px(radius * angle.sin()),
    )
}

/// A vertical fader showing a gain position, with a meter well beside it.
///
/// The meter stays empty until the live engine publishes levels (roadmap M3).
pub fn fader(t: &Theme, volume_db: f32, height: Pixels) -> Div {
    let normalized = fader_position(volume_db);
    let well = f32::from(height);
    let cap_height = 22.0;
    let cap_y = (1.0 - normalized) * (well - cap_height);
    let unity_y = (1.0 - fader_position(0.0)) * (well - cap_height) + cap_height / 2.0;
    let meter = || div().w(px(4.0)).h_full().rounded(px(2.0)).bg(t.canvas);

    div()
        .flex()
        .gap(px(6.0))
        .h(height)
        .child(
            div()
                .relative()
                .w(px(22.0))
                .h_full()
                // Groove, filled from the bottom up to the cap.
                .child(
                    div()
                        .absolute()
                        .left(px(9.0))
                        .top(px(cap_height / 2.0))
                        .bottom(px(cap_height / 2.0))
                        .w(px(4.0))
                        .rounded(px(2.0))
                        .bg(t.canvas),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(9.0))
                        .top(px(cap_y + cap_height / 2.0))
                        .bottom(px(cap_height / 2.0))
                        .w(px(4.0))
                        .rounded(px(2.0))
                        .bg(mix_over(t.canvas, t.accent, 0.7)),
                )
                // 0 dB mark.
                .child(
                    div()
                        .absolute()
                        .left(px(2.0))
                        .top(px(unity_y))
                        .w(px(4.0))
                        .h(px(1.0))
                        .bg(t.text_muted),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(cap_y))
                        .w(px(22.0))
                        .h(px(cap_height))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .bg(mix_over(t.control, t.text, 0.12))
                        .border_1()
                        .border_color(mix_over(t.control, t.text, 0.22))
                        .child(div().w(px(12.0)).h(px(2.0)).rounded(px(1.0)).bg(t.text)),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(2.0))
                .h_full()
                .child(meter())
                .child(meter()),
        )
}

/// Fader travel for a gain: linear in dB from -60 dB to +6 dB, with -inf at the bottom.
#[must_use]
pub fn fader_position(volume_db: f32) -> f32 {
    ((volume_db + 60.0) / 66.0).clamp(0.0, 1.0)
}

/// Blends `over` on top of `base` at the given strength, for hover and pressed states.
#[must_use]
pub fn mix_over(base: Rgba, over: Rgba, amount: f32) -> Rgba {
    let amount = amount * over.a;
    Rgba {
        r: base.r + (over.r - base.r) * amount,
        g: base.g + (over.g - base.g) * amount,
        b: base.b + (over.b - base.b) * amount,
        a: base.a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_maps_unity_near_the_top() {
        assert_eq!(fader_position(-96.0), 0.0);
        assert_eq!(fader_position(6.0), 1.0);
        assert!((fader_position(0.0) - 60.0 / 66.0).abs() < 1e-6);
    }
}
