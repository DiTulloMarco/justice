//! Panels and their frames: the docked browser, the bottom dock, and floating panels.
//!
//! Every panel can be docked in its slot or float over the workspace (ADR-0015). The frame
//! (title, dock/float, close) is the same in both places; only the content differs.
//!
//! The device chain follows ADR-0012: instrument, then audio effects, left to right in signal
//! order. The mixer shows one strip per track with the master pinned on the right.

use crate::{
    app::{Drag, Workspace},
    format,
    icons::{self, Icon},
    palette::Command,
    panels::{PanelId, Placement},
    region::{self, ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, MouseButton, MouseDownEvent, SharedString, Stateful,
    StyleRefinement, Window, div, prelude::*, px,
};
use justice_core::{
    Coalesce, Edit, EnvelopeSettings, FilterKind, Instrument, Project, SubtractiveSettings, Track,
    Waveform,
};

impl Workspace {
    /// A panel's content, independent of where it is shown.
    ///
    /// Contents are cached regions: moving or resizing a floating panel lays out its content
    /// again, but nothing else in the window.
    fn panel_content(&self, id: PanelId) -> AnyElement {
        let style = || StyleRefinement::default().flex_1().size_full();
        let regions = self.regions();
        match id {
            PanelId::Browser => region::cached(&regions.browser, style()),
            PanelId::Devices => region::cached(&regions.devices, style()),
            PanelId::Mixer => region::cached(&regions.mixer, style()),
        }
    }

    /// Dock/float and close buttons shared by every panel frame.
    fn panel_controls(&self, id: PanelId, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let floating = self.panels.get(id).placement == Placement::Floating;
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                frame_button(
                    t,
                    SharedString::from(format!("place-{}", id.title())),
                    if floating { Icon::Dock } else { Icon::Float },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_command(Command::TogglePlacement(id), window, cx);
                })),
            )
            .child(
                frame_button(
                    t,
                    SharedString::from(format!("close-{}", id.title())),
                    Icon::Close,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_command(Command::TogglePanel(id), window, cx);
                })),
            )
    }

    pub(crate) fn docked_browser(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::BROWSER_WIDTH)
            .bg(t.panel)
            .border_r_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(theme::STRIP_HEIGHT)
                    .pl(theme::PADDING)
                    .pr(px(4.0))
                    .border_b_1()
                    .border_color(t.border)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child("Browser")
                    .child(self.panel_controls(PanelId::Browser, t, cx)),
            )
            .child(self.panel_content(PanelId::Browser))
    }

    /// The bottom dock: every open, docked bottom panel as a tab.
    pub(crate) fn bottom_dock(&self, t: &Theme, cx: &Context<'_, Self>) -> Option<Div> {
        let active = self.panels.bottom_tab()?;
        let tabs = self.panels.bottom_tabs();

        let tab_strip = div().flex().h_full().children(tabs.into_iter().map(|id| {
            let current = id == active;
            div()
                .id(SharedString::from(format!("tab-{}", id.title())))
                .flex()
                .items_center()
                .h_full()
                .px(theme::PADDING)
                .text_size(px(11.0))
                .text_color(if current { t.text } else { t.text_muted })
                .border_b_2()
                .border_color(if current { t.accent } else { t.panel })
                .cursor_pointer()
                .hover(|style| style.text_color(t.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panels.show(id);
                    cx.notify();
                }))
                .child(id.title())
        }));

        let selected = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index).map(|track| (index, track)));

        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .h(theme::DOCK_HEIGHT)
                .bg(t.panel)
                .border_t_1()
                .border_color(t.border)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(theme::STRIP_HEIGHT)
                        .pr(px(4.0))
                        .border_b_1()
                        .border_color(t.border)
                        .child(tab_strip)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .children(
                                    selected.map(|(index, track)| track_badge(t, index, track)),
                                )
                                .child(self.panel_controls(active, t, cx)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_hidden()
                        .child(self.panel_content(active)),
                ),
        )
    }

    /// Floating panels, back to front, positioned inside the workspace area.
    pub(crate) fn floating_panels(&self, t: &Theme, cx: &Context<'_, Self>) -> Vec<Stateful<Div>> {
        self.panels
            .floating()
            .into_iter()
            .map(|id| self.floating_panel(id, t, cx))
            .collect()
    }

    fn floating_panel(&self, id: PanelId, t: &Theme, cx: &Context<'_, Self>) -> Stateful<Div> {
        let bounds = self.panels.get(id).float_bounds;
        let front = self.panels.floating().last() == Some(&id);

        div()
            .id(SharedString::from(format!("float-{}", id.title())))
            .occlude()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .flex()
            .flex_col()
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(t.panel)
            .border_1()
            .border_color(if front { t.text_disabled } else { t.border })
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.35),
                offset: gpui::point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.panels.raise(id);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("float-title-{}", id.title())))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(26.0))
                    .pl(theme::PADDING)
                    .pr(px(4.0))
                    .bg(t.control)
                    .border_b_1()
                    .border_color(t.border)
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.panels.raise(id);
                            this.drag = Some(Drag::MovePanel {
                                id,
                                start_mouse: event.position,
                                start_origin: this.panels.get(id).float_bounds.origin,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if front { t.text } else { t.text_muted })
                            .child(id.title()),
                    )
                    .child(self.panel_controls(id, t, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(self.panel_content(id)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("float-grip-{}", id.title())))
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(14.0))
                    .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.panels.raise(id);
                            this.drag = Some(Drag::ResizePanel {
                                id,
                                start_mouse: event.position,
                                start_size: this.panels.get(id).float_bounds.size,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .right(px(3.0))
                            .bottom(px(3.0))
                            .size(px(6.0))
                            .border_r_2()
                            .border_b_2()
                            .border_color(t.text_disabled),
                    ),
            )
    }
}

/// Mute and solo chips for a track, wired to undoable edits.
pub(crate) fn mute_solo(index: usize, track: &Track, t: &Theme, ws: &WorkspaceHandle) -> Div {
    let id = track.id;
    let (mute, solo) = (track.mute, track.solo);
    div()
        .flex()
        .gap(px(3.0))
        .child(
            widgets::chip(("mute", index), t, "M", mute, t.meter_warn)
                .cursor_pointer()
                .on_click(ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.commit(
                        Edit::SetTrackMute {
                            track: id,
                            before: mute,
                            after: !mute,
                        },
                        Coalesce::No,
                        cx,
                    );
                })),
        )
        .child(
            widgets::chip(("solo", index), t, "S", solo, t.accent)
                .cursor_pointer()
                .on_click(ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.commit(
                        Edit::SetTrackSolo {
                            track: id,
                            before: solo,
                            after: !solo,
                        },
                        Coalesce::No,
                        cx,
                    );
                })),
        )
}

/// Props of the mixer region.
#[derive(Clone, PartialEq)]
pub(crate) struct MixerProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
}

impl Props for MixerProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let master = &self.project.master;
        // Track strips scroll; the master stays pinned on the right, as in Ableton and FL.
        div()
            .flex()
            .flex_1()
            .w_full()
            .h_full()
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
                                let selected = self.selected == Some(index);
                                channel_strip(
                                    t,
                                    index,
                                    track,
                                    selected,
                                    mute_solo(index, track, t, ws),
                                )
                                .on_click(
                                    ws.listener(move |this, _, _, cx| this.select_track(index, cx)),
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
            .into_any_element()
    }
}

fn frame_button(t: &Theme, id: SharedString, icon: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .hover(|style| style.bg(t.elevated))
        .child(icons::icon(icon, 12.0, t.text_muted))
}

fn track_badge(t: &Theme, index: usize, track: &Track) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.0))
        .text_color(t.text_muted)
        .child(div().size(px(8.0)).rounded(px(2.0)).bg(t.clip_color(index)))
        .child(SharedString::from(track.name.clone()))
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

fn section(t: &Theme, label: &'static str, controls: Vec<AnyElement>) -> Div {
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

fn effects_slot(t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(28.0))
        .h(px(160.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(t.border)
        .text_color(t.text_disabled)
        .child("+")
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
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(name.into()),
        )
        .child(
            div()
                .text_size(px(10.0))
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
        .child(widgets::fader(t, volume_db, px(92.0)))
        .child(
            div()
                .text_size(px(10.0))
                .font_family(theme::mono_font())
                .text_color(t.text)
                .child(format::decibels(volume_db)),
        )
}

fn channel_strip(
    t: &Theme,
    index: usize,
    track: &Track,
    selected: bool,
    chips: Div,
) -> gpui::Stateful<Div> {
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
        .child(chips)
}

/// Props of the device chain region: the selected track's devices.
#[derive(Clone, PartialEq)]
pub(crate) struct DevicesProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
}

impl Props for DevicesProps {
    fn render(&self, t: &Theme, _: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .id("devices-scroll")
            .flex()
            .size_full()
            .overflow_x_scroll()
            .child(device_chain(t, &self.project, self.selected))
            .into_any_element()
    }
}

fn device_chain(t: &Theme, project: &Project, selected: Option<usize>) -> Div {
    let Some(track) = selected.and_then(|index| project.tracks.get(index)) else {
        return empty_hint(t, "Select a track to see its devices.");
    };

    let instrument = match &track.instrument {
        Some(Instrument::Subtractive(settings)) => subtractive_card(t, settings),
        None => empty_slot(t, "No instrument", "Instruments come from the browser"),
    };

    div()
        .flex()
        .items_start()
        .gap(px(6.0))
        .p(px(8.0))
        .h_full()
        .child(instrument)
        .child(signal_arrow(t))
        .child(effects_slot(t))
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
