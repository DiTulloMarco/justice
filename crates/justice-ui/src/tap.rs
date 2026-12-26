//! Tap tempo: a small panel under the tempo with a pad. While it is open, a click on the pad,
//! any key of the computer keyboard or a note from a MIDI keyboard is a tap; from the second
//! tap on, the tempo follows the average gap between the taps.

use crate::{
    app::{Field, Workspace},
    theme::{self, Theme},
    widgets::mix_over,
};
use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, KeyDownEvent, MouseButton, Pixels, Point, div,
    hsla, point, prelude::*, px,
};
use justice_core::Coalesce;
use justice_i18n::{tr, tr_plural};
use std::time::{Duration, Instant};

/// Taps further apart than this start a new series (and a new undo step).
const TAP_TIMEOUT: Duration = Duration::from_secs(2);
/// How many of the latest taps the tempo averages.
const TAPS_KEPT: usize = 8;
/// How long the pad stays lit after a tap.
const FLASH: Duration = Duration::from_millis(110);
const WIDTH: f32 = 220.0;

#[derive(Debug, Default)]
pub(crate) struct TapTempo {
    /// Where the panel opened (the click on the tempo's ring), while it is open.
    open: Option<Point<Pixels>>,
    taps: Vec<Instant>,
    /// The pad is lit, from the tap with this number.
    lit: Option<u64>,
    count: u64,
}

impl TapTempo {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// The tempo the taps give: the average gap between them, or none before the second tap.
fn tapped_bpm(taps: &[Instant]) -> Option<f64> {
    let (first, last) = (taps.first()?, taps.last()?);
    let gaps = taps.len().checked_sub(1).filter(|&gaps| gaps > 0)?;
    let seconds = last.duration_since(*first).as_secs_f64() / gaps as f64;
    (seconds > 0.0).then(|| 60.0 / seconds)
}

impl Workspace {
    /// The ring over "bpm": opens the tap panel under it, or closes it.
    pub(crate) fn toggle_tap_panel(&mut self, at: Point<Pixels>, cx: &mut Context<'_, Self>) {
        if self.tap.is_open() {
            self.close_tap_panel(cx);
        } else {
            self.menu = None;
            self.tap = TapTempo {
                open: Some(at),
                ..TapTempo::default()
            };
            cx.notify();
        }
    }

    pub(crate) fn close_tap_panel(&mut self, cx: &mut Context<'_, Self>) {
        self.tap = TapTempo::default();
        cx.notify();
    }

    /// A key while the tap panel is open: Esc closes it, any other key without Ctrl or Alt
    /// taps (and plays no note). Returns whether the key was taken.
    pub(crate) fn tap_key(&mut self, event: &KeyDownEvent, cx: &mut Context<'_, Self>) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !self.tap.is_open() || modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        cx.stop_propagation();
        if event.keystroke.key == "escape" {
            self.close_tap_panel(cx);
        } else if !event.is_held {
            self.tap(cx);
        }
        true
    }

    /// One tap: lights the pad and, from the second tap of a series, sets the tempo.
    pub(crate) fn tap(&mut self, cx: &mut Context<'_, Self>) {
        let now = Instant::now();
        let tap = &mut self.tap;
        if tap
            .taps
            .last()
            .is_some_and(|last| now.duration_since(*last) > TAP_TIMEOUT)
        {
            tap.taps.clear();
        }
        tap.taps.push(now);
        if tap.taps.len() > TAPS_KEPT {
            tap.taps.remove(0);
        }
        tap.count += 1;
        let count = tap.count;
        tap.lit = Some(count);
        // Heard as the metronome's click: the higher one starts a series.
        let first = tap.taps.len() == 1;
        self.transport.click(first);
        let tap = &mut self.tap;
        // The second tap of a series starts the undo step; later ones join it.
        let coalesce = if tap.taps.len() == 2 {
            Coalesce::No
        } else {
            Coalesce::WithPrevious
        };
        if let Some(bpm) = tapped_bpm(&tap.taps) {
            let bpm = (bpm * 10.0).round() / 10.0;
            self.set_field(Field::Tempo, bpm, true, coalesce, cx);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLASH).await;
            this.update(cx, |this, cx| {
                if this.tap.lit == Some(count) {
                    this.tap.lit = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The tap panel, under the tempo's ring, with a transparent backdrop that closes it.
    pub(crate) fn tap_panel_view(
        &self,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let at = self.tap.open?;
        let lit = self.tap.lit.is_some();
        let taps = self.tap.taps.len();
        let pad = div()
            .id("tap-pad")
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .h(px(118.0))
            .rounded(theme::RADIUS_LARGE)
            .border_1()
            .cursor_pointer()
            .when(lit, |pad| {
                pad.bg(mix_over(t.control, t.accent, 0.35))
                    .border_color(t.accent)
            })
            .when(!lit, |pad| {
                pad.bg(mix_over(t.canvas, t.control, 0.6))
                    .border_color(t.border)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.tap(cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(5.0))
                    .child(
                        div()
                            .font_family(theme::mono_font())
                            .text_size(px(30.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child(format!("{:.1}", self.field_value(crate::app::Field::Tempo))),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(tr("bpm")),
                    ),
            )
            .child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(match taps {
                        0 => tr("tap in time").to_owned(),
                        n => tr_plural!("{n} tap", "{n} taps", n),
                    }),
            );
        let panel = div()
            .id("tap-panel")
            .absolute()
            .left((at.x - px(WIDTH / 2.0)).max(px(4.0)))
            .top(at.y + px(30.0))
            .w(px(WIDTH))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(theme::RADIUS_LARGE)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(2.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text)
                            .child(tr("Tap tempo")),
                    )
                    .child(crate::palette::keycap(t, "Esc")),
            )
            .child(pad)
            .child(
                div()
                    .px(px(2.0))
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(tr("Any key, a MIDI note, or the pad")),
            );
        Some(
            div()
                .id("tap-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_tap_panel(cx)),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::tapped_bpm;
    use std::time::{Duration, Instant};

    #[test]
    fn taps_half_a_second_apart_are_120_bpm() {
        let start = Instant::now();
        let taps: Vec<Instant> = (0..4)
            .map(|n| start + Duration::from_millis(500 * n))
            .collect();
        assert_eq!(tapped_bpm(&taps[..1]), None);
        let bpm = tapped_bpm(&taps).expect("a tempo");
        assert!((bpm - 120.0).abs() < 1e-9, "{bpm}");
    }
}
