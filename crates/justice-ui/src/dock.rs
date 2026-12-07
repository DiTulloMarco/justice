//! The bottom dock: an Ableton-style device chain for the selected track, or the mixer.
//!
//! Devices read left to right in signal order: instrument first, then audio effects, ending at
//! the track's mixer channel. Every device is a card with a title bar and parameter sections,
//! the same frame that hosted CLAP plugins will use (ADR-0012).

use crate::{
    app::{DockView, Workspace},
    format,
    theme::{self, Theme},
    widgets,
};
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};
use justice_core::{
    EnvelopeSettings, FilterKind, Instrument, SubtractiveSettings, Track, Waveform,
};

impl Workspace {
    pub(crate) fn dock(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let body = match self.dock {
            DockView::Devices => div()
                .id("dock-body")
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .overflow_x_scroll()
                .child(self.device_chain(t))
                .into_any_element(),
            DockView::Mixer => self.mixer(t, cx).into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .flex_none()
            .h(theme::DOCK_HEIGHT)
            .bg(t.panel)
            .border_t_1()
            .border_color(t.border)
            .child(self.dock_tabs(t, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(body),
            )
    }

    fn dock_tabs(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let tab = |id: &'static str, label: &'static str, view: DockView| {
            let active = self.dock == view;
            div()
                .id(id)
                .flex()
                .items_center()
                .h_full()
                .px(theme::PADDING)
                .text_size(px(11.0))
                .text_color(if active { t.text } else { t.text_muted })
                .border_b_2()
                .border_color(if active { t.accent } else { t.panel })
                .cursor_pointer()
                .hover(|style| style.text_color(t.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.dock = view;
                    cx.notify();
                }))
                .child(label)
        };

        let selected = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index).map(|track| (index, track)));

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(theme::STRIP_HEIGHT)
            .pr(theme::PADDING)
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .h_full()
                    .child(tab("dock-devices", "Devices", DockView::Devices))
                    .child(tab("dock-mixer", "Mixer", DockView::Mixer)),
            )
            .children(selected.map(|(index, track)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .child(div().size(px(8.0)).rounded(px(2.0)).bg(t.clip_color(index)))
                    .child(SharedString::from(track.name.clone()))
            }))
    }

    fn device_chain(&self, t: &Theme) -> Div {
        let Some(track) = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
        else {
            return empty_hint(t, "Select a track to see its devices.");
        };

        let instrument = match &track.instrument {
            Some(Instrument::Subtractive(settings)) => subtractive_card(t, settings),
            None => empty_slot(
                t,
                "Drop an instrument here",
                "Instruments come from the browser",
            ),
        };

        div()
            .flex()
            .items_start()
            .gap(px(6.0))
            .p(px(8.0))
            .h_full()
            .child(instrument)
            .child(signal_arrow(t))
            .child(empty_slot(
                t,
                "Drop audio effects here",
                "Built-in effects in M6 · CLAP in M8",
            ))
            .child(signal_arrow(t))
            .child(channel_card(t, track))
    }

    fn mixer(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let master = &self.project.master;
        // Track strips scroll; the master stays pinned on the right, as in Ableton and FL.
        div()
            .flex()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .child(
                div()
                    .id("mixer-strips")
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_x_scroll()
                    .children(
                        self.project
                            .tracks
                            .iter()
                            .enumerate()
                            .map(|(index, track)| {
                                let selected = self.selected_track == Some(index);
                                channel_strip(t, index, track, selected).on_click(
                                    cx.listener(move |this, _, _, cx| this.select_track(index, cx)),
                                )
                            }),
                    ),
            )
            .child(
                strip_frame(t, false)
                    .border_l_1()
                    .child(div().flex_none().h(px(3.0)).w_full().bg(t.text_muted))
                    .child(strip_name(t, "Master", "--".to_owned()))
                    .child(strip_fader(t, master.volume_db))
                    .child(div().flex().gap(px(3.0)).child(widgets::chip(
                        "limiter",
                        t,
                        "L",
                        master.limiter_enabled,
                        t.accent,
                    ))),
            )
    }
}

fn empty_hint(t: &Theme, text: &'static str) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .text_color(t.text_muted)
        .child(text)
}

fn signal_arrow(t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(150.0))
        .text_color(t.text_disabled)
        .child("›")
}

/// The common frame of every device: title bar with power state, then the body.
fn device_card(t: &Theme, title: &'static str, kind: &'static str, enabled: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(160.0))
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .bg(t.elevated)
        .border_1()
        .border_color(t.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .h(px(22.0))
                .px(px(6.0))
                .bg(t.control)
                .border_b_1()
                .border_color(t.border)
                .child(div().size(px(8.0)).rounded(px(4.0)).bg(if enabled {
                    t.accent
                } else {
                    t.text_disabled
                }))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(title),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(9.0))
                        .text_color(t.text_muted)
                        .child(kind),
                ),
        )
}

fn section(t: &Theme, label: &'static str, controls: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(4.0))
        .border_r_1()
        .border_color(t.border)
        .child(
            div()
                .text_size(px(9.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_muted)
                .child(label),
        )
        .child(div().flex().gap(px(2.0)).children(controls))
}

fn subtractive_card(t: &Theme, s: &SubtractiveSettings) -> Div {
    let osc = &s.oscillator;
    let filter = &s.filter;
    let waveform = match osc.waveform {
        Waveform::Sine => "Sine",
        Waveform::Saw => "Saw",
        Waveform::Square => "Square",
        Waveform::Triangle => "Tri",
    };
    let filter_kind = match filter.kind {
        FilterKind::LowPass => "LP",
        FilterKind::BandPass => "BP",
        FilterKind::HighPass => "HP",
    };

    device_card(t, "Subtractive", "INSTRUMENT", true).child(
        div()
            .flex()
            .flex_1()
            .child(section(
                t,
                "OSC",
                vec![
                    widgets::selector(t, "Wave", waveform),
                    widgets::knob(
                        t,
                        "Octave",
                        format!("{:+}", osc.octave),
                        (f32::from(osc.octave) + 4.0) / 8.0,
                        true,
                    ),
                    widgets::knob(
                        t,
                        "Detune",
                        format!("{:+.0} ct", osc.detune_cents),
                        (osc.detune_cents + 100.0) / 200.0,
                        true,
                    ),
                    widgets::knob(
                        t,
                        "PW",
                        format!("{:.0}%", osc.pulse_width * 100.0),
                        (osc.pulse_width - 0.05) / 0.9,
                        false,
                    ),
                ],
            ))
            .child(section(
                t,
                "FILTER",
                vec![
                    widgets::selector(t, "Type", filter_kind),
                    widgets::knob(
                        t,
                        "Cutoff",
                        format::hertz(filter.cutoff_hz),
                        log_norm(filter.cutoff_hz, 20.0, 20_000.0),
                        false,
                    ),
                    widgets::knob(
                        t,
                        "Res",
                        format!("{:.2}", filter.resonance),
                        log_norm(filter.resonance, 0.1, 10.0),
                        false,
                    ),
                    widgets::knob(
                        t,
                        "Env",
                        format!("{:+.0}%", filter.env_amount * 100.0),
                        (filter.env_amount + 1.0) / 2.0,
                        true,
                    ),
                ],
            ))
            .child(envelope_section(t, "AMP ENV", &s.amp_envelope))
            .child(envelope_section(t, "FILTER ENV", &s.filter_envelope))
            .child(
                section(
                    t,
                    "OUT",
                    vec![
                        widgets::knob(
                            t,
                            "Gain",
                            format::decibels(s.gain_db),
                            (s.gain_db + 60.0) / 72.0,
                            false,
                        ),
                        widgets::knob(
                            t,
                            "Voices",
                            s.polyphony.to_string(),
                            f32::from(s.polyphony) / 64.0,
                            false,
                        ),
                    ],
                )
                .border_r_0(),
            ),
    )
}

fn envelope_section(t: &Theme, label: &'static str, env: &EnvelopeSettings) -> Div {
    let time = |ms: f32| log_norm(ms + 1.0, 1.0, 60_001.0);
    section(
        t,
        label,
        vec![
            widgets::knob(
                t,
                "A",
                format::millis(env.attack_ms),
                time(env.attack_ms),
                false,
            ),
            widgets::knob(
                t,
                "D",
                format::millis(env.decay_ms),
                time(env.decay_ms),
                false,
            ),
            widgets::knob(
                t,
                "S",
                format!("{:.0}%", env.sustain * 100.0),
                env.sustain,
                false,
            ),
            widgets::knob(
                t,
                "R",
                format::millis(env.release_ms),
                time(env.release_ms),
                false,
            ),
        ],
    )
}

/// The end of every chain: where the track meets its mixer channel.
fn channel_card(t: &Theme, track: &Track) -> Div {
    device_card(t, "Channel", "MIXER", true).w(px(120.0)).child(
        div()
            .flex()
            .flex_1()
            .justify_center()
            .gap(px(2.0))
            .py(px(4.0))
            .child(widgets::knob(
                t,
                "Volume",
                format::decibels(track.volume_db),
                widgets::fader_position(track.volume_db),
                false,
            ))
            .child(widgets::knob(
                t,
                "Pan",
                format::pan(track.pan),
                (track.pan + 1.0) / 2.0,
                true,
            )),
    )
}

fn empty_slot(t: &Theme, title: &'static str, detail: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .w(px(200.0))
        .h(px(160.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(t.border)
        .text_color(t.text_muted)
        .child(div().text_sm().child(title))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(t.text_disabled)
                .child(detail),
        )
}

fn strip_frame(t: &Theme, selected: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .w(px(84.0))
        .h_full()
        .pb(px(6.0))
        .bg(if selected { t.elevated } else { t.panel })
        .border_r_1()
        .border_color(t.border)
}

fn strip_name(t: &Theme, name: impl Into<SharedString>, pan: String) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .px(px(4.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(t.text)
                .overflow_hidden()
                .child(name.into()),
        )
        .child(
            div()
                .text_size(px(10.0))
                .font_family(theme::mono_font())
                .text_color(t.text_muted)
                .child(pan),
        )
}

fn strip_fader(t: &Theme, volume_db: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .gap(px(4.0))
        .child(widgets::fader(t, volume_db, px(96.0)))
        .child(
            div()
                .text_size(px(10.0))
                .font_family(theme::mono_font())
                .text_color(t.text)
                .child(format::decibels(volume_db)),
        )
}

fn channel_strip(t: &Theme, index: usize, track: &Track, selected: bool) -> gpui::Stateful<Div> {
    strip_frame(t, selected)
        .id(("strip", index))
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .h(px(3.0))
                .w_full()
                .bg(t.clip_color(index)),
        )
        .child(strip_name(
            t,
            SharedString::from(track.name.clone()),
            format::pan(track.pan),
        ))
        .child(strip_fader(t, track.volume_db))
        .child(
            div()
                .flex()
                .gap(px(3.0))
                .child(widgets::chip(
                    ("strip-mute", index),
                    t,
                    "M",
                    track.mute,
                    t.meter_warn,
                ))
                .child(widgets::chip(
                    ("strip-solo", index),
                    t,
                    "S",
                    track.solo,
                    t.accent,
                )),
        )
}

/// Position of `value` on a logarithmic scale from `min` to `max`, as 0..=1.
fn log_norm(value: f32, min: f32, max: f32) -> f32 {
    let value = value.clamp(min, max);
    (value / min).ln() / (max / min).ln()
}

#[cfg(test)]
mod tests {
    use super::log_norm;

    #[test]
    fn log_scale_hits_the_ends_and_the_geometric_middle() {
        assert!(log_norm(20.0, 20.0, 20_000.0).abs() < 1e-6);
        assert!((log_norm(20_000.0, 20.0, 20_000.0) - 1.0).abs() < 1e-6);
        assert!((log_norm(632.456, 20.0, 20_000.0) - 0.5).abs() < 1e-3);
        assert_eq!(log_norm(1.0, 20.0, 20_000.0), 0.0);
    }
}
