//! Typing a control's value: a double-click on the number of a knob, fader or strip opens a
//! field over it. What is typed is read back through the control's own way of writing its
//! value, so "-6", "1.2k", "25L", "C3" and "off" work wherever the control writes such.

use crate::app::Workspace;
use crate::text_input::{TextEdit, TextTarget};
use crate::theme::{self, Theme};
use crate::widgets;
use gpui::{AnyElement, Bounds, Context, Pixels, div, prelude::*, px};
use justice_core::{Coalesce, Param};
use justice_i18n::tr_format;

/// How a control writes its value.
pub(crate) type Format = fn(f64) -> String;

/// The field open over a control's number.
#[derive(Clone, Copy)]
pub(crate) struct TypedValue {
    param: Param,
    format: Format,
    at: Bounds<Pixels>,
}

/// A written number: the number, the scale of its unit, and whether it has a unit.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Written {
    number: f64,
    scale: f64,
    unit: bool,
}

impl Written {
    fn value(self) -> f64 {
        self.number * self.scale
    }
}

fn read(text: &str) -> Option<Written> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let plain = |number| Written {
        number,
        scale: 1.0,
        unit: false,
    };
    match text.as_str() {
        "c" | "centre" | "center" => return Some(plain(0.0)),
        "-inf" | "-inf db" => return Some(plain(f64::NEG_INFINITY)),
        _ => {}
    }
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | '.')))
        .unwrap_or(text.len());
    let number: f64 = text[..end].parse().ok()?;
    let scale = match text[end..].trim() {
        "" => return Some(plain(number)),
        "khz" | "k" | "s" => 1000.0,
        "l" => -1.0,
        unit if unit.starts_with(|c: char| c.is_alphabetic() || c == '%') => 1.0,
        _ => return None,
    };
    Some(Written {
        number,
        scale,
        unit: true,
    })
}

/// The value of `param` that `format` writes as `text`, the nearest one when it is out of
/// range; `None` when the text says no value.
fn parse(text: &str, param: Param, current: f64, format: Format) -> Option<f64> {
    let spec = param.spec();
    let same = |value: f64| format(value).trim().eq_ignore_ascii_case(text.trim());
    if let Some(choices) = spec.choices()
        && let Some(value) = (0..choices)
            .map(|choice| spec.min + choice as f64 * spec.step)
            .find(|&value| same(value))
    {
        return Some(value);
    }
    if let Some(value) = [spec.min, spec.max].into_iter().find(|&value| same(value)) {
        return Some(value);
    }
    let typed = read(text)?;
    // "20L" says a place between the speakers: only a control that writes such takes it.
    let sided = |text: &str| {
        let text = text.trim();
        text.ends_with(['l', 'L', 'r', 'R']) && read(text).is_some_and(|written| written.unit)
    };
    if sided(text) && !sided(&format(spec.min)) {
        return None;
    }
    // A word in place of a number ("Off") stands at the end of the range it is at.
    let shown = |place: f64| {
        read(&format(spec.from_normalized(place))).map_or(
            if place < 0.5 {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            },
            Written::value,
        )
    };
    // Without a unit it is in the unit on screen, if that makes a value in range: "2" over
    // "1.20 kHz" is 2 kHz, but "800" is 800 Hz.
    let mut target = typed.value();
    if !typed.unit
        && let Some(on_screen) = read(&format(current))
        && on_screen.scale > 1.0
        && target * on_screen.scale <= shown(1.0)
    {
        target *= on_screen.scale;
    }
    // Every value from the first shown as the target or more, to the last shown as it, is
    // written the same: the middle one is what was meant.
    let first = |reached: &dyn Fn(f64) -> bool| {
        let (mut low, mut high) = (0.0, 1.0);
        if reached(shown(low)) {
            return low;
        }
        for _ in 0..50 {
            let middle = f64::midpoint(low, high);
            if reached(shown(middle)) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    };
    let from = first(&|value| value >= target);
    let to = first(&|value| value > target);
    let value = f64::midpoint(spec.from_normalized(from), spec.from_normalized(to));
    let value = (value * 1e4).round() / 1e4;
    // The number itself, where the control's value is that number (or its hundredth, for
    // a percentage) and shows as close to it: "1000" is 1000 Hz, not the middle of 1.00 kHz.
    let off = |value: f64| {
        read(&format(value)).map_or(f64::INFINITY, |shown| (shown.value() - target).abs())
    };
    let exact = [target, target / 100.0]
        .into_iter()
        .filter(|exact| (spec.min..=spec.max).contains(exact))
        .find(|&exact| off(exact).is_finite() && off(exact) <= off(value));
    Some(exact.unwrap_or(value))
}

impl Workspace {
    /// Opens the field over a control's number at `at`.
    pub(crate) fn type_value(
        &mut self,
        param: Param,
        format: Format,
        at: Bounds<Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        self.finish_text(true, cx);
        self.drag = None;
        let value = self.param_value(param).unwrap_or(param.spec().default);
        self.typed_value = Some(TypedValue { param, format, at });
        self.text_edit = Some(TextEdit::new(TextTarget::Value, format(value), true));
        cx.notify();
    }

    /// Ends the field: `text` is the value typed, `None` when it was given up.
    pub(crate) fn finish_value(&mut self, text: Option<&str>, cx: &mut Context<'_, Self>) {
        let Some(TypedValue { param, format, .. }) = self.typed_value.take() else {
            return;
        };
        let Some(text) = text else {
            return;
        };
        let current = self.param_value(param).unwrap_or(param.spec().default);
        // Left as it was: writing it back would round the value to what is shown.
        if text.trim() == format(current).trim() {
            return;
        }
        match parse(text, param, current, format) {
            Some(value) => {
                self.set_param(param, value, Coalesce::No, cx);
            }
            None => self.notify_user(
                tr_format!("“{text}” is not a value", text = text.trim()),
                cx,
            ),
        }
    }

    pub(crate) fn typed_value_view(&self, t: &Theme) -> Option<AnyElement> {
        let field = self.typed_value.as_ref()?;
        let typed = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::Value)?
            .typed();
        // As wide as its text needs: beside a strip's knob there is little room.
        let letters = typed.text.chars().count() as f32;
        let width = field
            .at
            .size
            .width
            .max(px((letters * 6.2 + 10.0).max(40.0)));
        let height = px(18.0);
        let center = field.at.center();
        Some(
            div()
                .absolute()
                .left((center.x - width / 2.0).max(px(2.0)))
                .top(center.y - height / 2.0)
                .w(width)
                .h(height)
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .rounded(theme::RADIUS_SMALL)
                .bg(t.canvas)
                .border_1()
                .border_color(t.accent)
                .font_family(theme::mono_font())
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text)
                .child(crate::effect_picker::report_bounds(
                    self.text_bounds.clone(),
                ))
                .child(widgets::edited_text(t, &typed, 12.0))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format;
    use justice_core::{EffectId, EffectParam, TrackId};

    fn volume() -> Param {
        Param::MasterVolume
    }

    fn effect(param: EffectParam) -> Param {
        Param::Effect(TrackId::new(1), EffectId::new(2), param)
    }

    #[test]
    fn decibels_are_read_as_they_are_written() {
        let db: Format = |v| format::decibels(v as f32);
        let read = |text| parse(text, volume(), 0.0, db).unwrap();
        assert!((read("-6") - -6.0).abs() < 0.01, "{}", read("-6"));
        assert!((read("-3,5 dB") - -3.5).abs() < 0.01);
        assert!((read("+2.0 dB") - 2.0).abs() < 0.01);
        assert_eq!(read("-inf"), volume().spec().min);
        assert_eq!(read("99"), volume().spec().max);
        assert_eq!(parse("loud", volume(), 0.0, db), None);
        assert_eq!(parse("", volume(), 0.0, db), None);
        // A place between the speakers is no volume; a pan takes it.
        assert_eq!(parse("100L", volume(), 0.0, db), None);
        assert_eq!(parse("20 r", volume(), 0.0, db), None);
        let pan = Param::TrackPan(TrackId::new(1));
        let place: Format = |v| format::pan(v as f32);
        assert_eq!(parse("100L", pan, 0.0, place), Some(-1.0));
        assert_eq!(parse("25r", pan, 0.0, place), Some(0.25));
    }

    #[test]
    fn a_plain_number_takes_the_unit_on_screen_when_that_fits() {
        let hertz: Format = |v| format::hertz(v as f32);
        let param = effect(EffectParam::EqMidFreq);
        let near = |value: f64, wanted: f64| (value / wanted - 1.0).abs() < 0.01;
        let read = |text, current| parse(text, param, current, hertz).unwrap();
        assert!(near(read("2", 1200.0), 2000.0));
        assert!(near(read("800", 1200.0), 800.0));
        assert!(near(read("1.2k", 300.0), 1200.0));
        assert!(near(read("440", 300.0), 440.0));
    }

    #[test]
    fn a_typed_number_is_the_value_itself() {
        let hertz: Format = |v| format::hertz(v as f32);
        let cutoff = Param::Synth(TrackId::new(1), justice_core::SynthParam::Cutoff);
        assert_eq!(parse("1000", cutoff, 500.0, hertz), Some(1000.0));
        assert_eq!(parse("1.5k", cutoff, 500.0, hertz), Some(1500.0));
        let percent: Format = |v| format!("{:.0}%", v * 100.0);
        let sustain = Param::Synth(TrackId::new(1), justice_core::SynthParam::AmpSustain);
        assert_eq!(parse("100", sustain, 0.6, percent), Some(1.0));
        assert_eq!(parse("35", sustain, 0.6, percent), Some(0.35));
        let pan: Format = |v| format::pan(v as f32);
        let track = Param::TrackPan(TrackId::new(1));
        assert_eq!(parse("25L", track, 0.0, pan), Some(-0.25));
    }

    #[test]
    fn pan_sides_and_the_word_off() {
        let pan: Format = |v| format::pan(v as f32);
        let param = Param::TrackPan(TrackId::new(1));
        let read = |text| parse(text, param, 0.0, pan).unwrap();
        assert!((read("25L") - -0.25).abs() < 0.005);
        assert!((read("40r") - 0.4).abs() < 0.005);
        assert!(read("c").abs() < 0.005);
        let cut = effect(EffectParam::EqLowCut);
        let off = parse("off", cut, 100.0, crate::eq::low_cut).unwrap();
        assert_eq!(crate::eq::low_cut(off), "Off");
        let hz = parse("120", cut, 100.0, crate::eq::low_cut).unwrap();
        assert_eq!(crate::eq::low_cut(hz), "120 Hz");
    }
}
