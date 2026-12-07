//! Small, reusable building blocks: buttons, knobs, faders, readouts.
//!
//! Widgets take the [`Theme`] explicitly so they never reach for globals while painting.

use crate::theme::{self, Theme};
use gpui::{
    Bounds, Div, ElementId, PathBuilder, Pixels, Rgba, SharedString, Stateful, Window, canvas, div,
    point, prelude::*, px,
};
use std::f32::consts::PI;

/// A transport or toolbar button. `active` shows the latched state.
pub fn tool_button(
    id: impl Into<ElementId>,
    t: &Theme,
    glyph: impl Into<SharedString>,
    color: Rgba,
    active: bool,
) -> Stateful<Div> {
    let (bg, fg) = if active {
        (color, t.on_accent)
    } else {
        (t.control, color)
    };
    let hover = mix_over(bg, t.text, 0.08);
    let pressed = mix_over(bg, t.text, 0.16);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .min_w(px(32.0))
        .px(px(8.0))
        .rounded(theme::RADIUS)
        .bg(bg)
        .border_1()
        .border_color(if active { color } else { t.border })
        .text_sm()
        .text_color(fg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(pressed))
        .child(glyph.into())
}

/// A button that cannot be used yet. Rendered at the disabled text level and not clickable.
pub fn disabled_button(t: &Theme, glyph: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .min_w(px(32.0))
        .px(px(8.0))
        .rounded(theme::RADIUS)
        .bg(t.panel)
        .border_1()
        .border_color(t.border)
        .text_sm()
        .text_color(t.text_disabled)
        .child(glyph.into())
}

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
        .size(px(18.0))
        .rounded(px(2.0))
        .text_xs()
        .font_family(theme::mono_font())
        .bg(if active { color } else { t.control })
        .text_color(if active { t.on_accent } else { t.text_muted })
        .border_1()
        .border_color(if active { color } else { t.border })
        .child(label)
}

/// A label above a value, used in the top bar.
pub fn readout(t: &Theme, label: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(9.0))
                .text_color(t.text_muted)
                .child(label),
        )
        .child(
            div()
                .text_sm()
                .font_family(theme::mono_font())
                .text_color(t.text)
                .child(value.into()),
        )
}

/// A rotary parameter: painted knob, label and value.
///
/// `normalized` is 0..=1. Bipolar knobs draw their value arc from the centre.
pub fn knob(t: &Theme, label: &'static str, value: String, normalized: f32, bipolar: bool) -> Div {
    let track = t.border;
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
            .size(px(26.0)),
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
    let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0 - 2.0;
    let value_angle = KNOB_START + KNOB_SWEEP * normalized;
    let from = if bipolar {
        KNOB_START + KNOB_SWEEP * 0.5
    } else {
        KNOB_START
    };

    stroke_arc(
        window,
        center,
        radius,
        KNOB_START,
        KNOB_START + KNOB_SWEEP,
        track,
    );
    stroke_arc(
        window,
        center,
        radius,
        from.min(value_angle),
        from.max(value_angle),
        fill,
    );

    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(polar(center, radius * 0.25, value_angle));
    line.line_to(polar(center, radius - 1.0, value_angle));
    if let Ok(path) = line.build() {
        window.paint_path(path, pointer);
    }
}

fn stroke_arc(
    window: &mut Window,
    center: gpui::Point<Pixels>,
    radius: f32,
    from: f32,
    to: f32,
    color: Rgba,
) {
    if to - from < 0.01 {
        return;
    }
    let segments = ((to - from) / (PI / 24.0)).ceil().max(1.0) as usize;
    let mut builder = PathBuilder::stroke(px(2.0));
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
    let cap_y = (1.0 - normalized) * (well - 8.0);

    div()
        .flex()
        .gap(px(4.0))
        .h(height)
        .child(
            div()
                .relative()
                .w(px(14.0))
                .h_full()
                .child(
                    div()
                        .absolute()
                        .left(px(6.0))
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(t.border),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(cap_y))
                        .w(px(14.0))
                        .h(px(8.0))
                        .rounded(px(2.0))
                        .bg(t.text_muted)
                        .border_1()
                        .border_color(t.border),
                ),
        )
        .child(
            div()
                .w(px(6.0))
                .h_full()
                .rounded(px(1.0))
                .overflow_hidden()
                .bg(t.canvas)
                .border_1()
                .border_color(t.border),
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
