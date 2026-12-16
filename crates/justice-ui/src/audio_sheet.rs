//! The audio settings sheet (Ctrl+,): output device, buffer size and sample rate.
//!
//! It drops from the top like the command palette (ADR-0015) and applies each choice at once:
//! the engine restarts on the new setup within a few milliseconds, and playback carries on
//! from where it was. Choices are saved per device ([`justice_audio::AudioSettings`]).

use crate::{
    app::Workspace,
    palette::{self, Dismiss},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    Context, Div, FontWeight, MouseButton, SharedString, Stateful, Window, div, prelude::*, px,
};
use justice_audio::{AudioDeviceInfo, BUFFER_CHOICES};
use std::time::{Duration, Instant};

/// Open sheet state: the devices found when it opened.
pub(crate) struct AudioSheet {
    /// `None` while the devices are being listed, on a background thread.
    devices: Option<Result<Vec<AudioDeviceInfo>, String>>,
}

/// How often to look for the chosen device while playing on another one.
const DEVICE_WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// Looking for the chosen output device while it is unplugged.
#[derive(Default)]
pub(crate) struct DeviceWatch {
    /// A listing is running on a background thread.
    listing: bool,
    /// When the last listing finished.
    last: Option<Instant>,
}

impl Workspace {
    /// The chosen device's id when the engine is not playing on it: unplugged, or plugged
    /// back in and not reopened yet.
    pub(crate) fn chosen_device_away(&self) -> Option<&str> {
        let chosen = self.audio_settings.device.as_deref()?;
        let running = self
            .transport
            .audio()
            .map(|audio| audio.stream.device.id.as_str());
        (running != Some(chosen)).then_some(chosen)
    }

    /// While the chosen device is away, lists the devices every couple of seconds on a
    /// background thread, and goes back to it as soon as it is there again. Called from the
    /// top bar's periodic poll.
    pub(crate) fn watch_chosen_device(&mut self, cx: &mut Context<'_, Self>) {
        if self.chosen_device_away().is_none()
            || self.device_watch.listing
            || self
                .device_watch
                .last
                .is_some_and(|last| last.elapsed() < DEVICE_WATCH_INTERVAL)
        {
            return;
        }
        self.device_watch.listing = true;
        self.list_devices(cx, |this, devices, cx| {
            this.device_watch.listing = false;
            this.device_watch.last = Some(Instant::now());
            let Some(chosen) = this.chosen_device_away().map(str::to_owned) else {
                return;
            };
            if let Ok(devices) = devices
                && devices.iter().any(|device| device.id == chosen)
            {
                let notice = match this.restart_audio() {
                    Ok(name) => format!("{name} is back; playing on it."),
                    Err(error) => format!("No audio output, playback is silent: {error}"),
                };
                this.notify_device(notice, cx);
            }
        });
    }

    /// Lists the devices again for the open sheet, after one came or went.
    pub(crate) fn refresh_audio_devices(&mut self, cx: &mut Context<'_, Self>) {
        if self.audio_sheet.is_some() {
            self.list_devices(cx, |_, _, _| {});
        }
    }

    /// Lists the output devices on a background thread (ALSA is asked what each one
    /// supports: a few hundred milliseconds), hands the open sheet the result, then runs
    /// `then`.
    fn list_devices(
        &mut self,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, &Result<Vec<AudioDeviceInfo>, String>, &mut Context<'_, Self>)
        + 'static,
    ) {
        let listing = cx
            .background_executor()
            .spawn(async { crate::audio::devices().map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let devices = listing.await;
            this.update(cx, |this, cx| {
                then(this, &devices, cx);
                if let Some(sheet) = this.audio_sheet.as_mut() {
                    sheet.devices = Some(devices);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens the sheet, listing the devices there are now (plugged in since start included).
    pub(crate) fn open_audio_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.palette = None;
        self.audio_sheet = Some(AudioSheet { devices: None });
        window.focus(&self.palette_focus);
        cx.notify();
        self.list_devices(cx, |_, _, _| {});
    }

    fn close_audio_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.audio_sheet = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// Saves the settings and restarts the engine on them.
    fn apply_audio_settings(&mut self, cx: &mut Context<'_, Self>) {
        if let Err(error) = self.audio_settings.save() {
            self.notify_user(format!("Audio settings not saved: {error}"), cx);
        }
        if let Err(error) = self.restart_audio() {
            self.notify_device(format!("No audio output, playback is silent: {error}"), cx);
        }
        cx.notify();
    }

    fn choose_device(&mut self, id: Option<String>, cx: &mut Context<'_, Self>) {
        // Choosing the device already chosen still reopens it when it is not the one
        // playing (plugged back in).
        if self.audio_settings.device != id || self.chosen_device_away().is_some() {
            self.audio_settings.device = id;
            self.device_watch = DeviceWatch::default();
            self.apply_audio_settings(cx);
        }
    }

    /// Changes the running device's buffer or rate.
    fn change_running_device(
        &mut self,
        change: impl FnOnce(&mut justice_audio::DeviceSettings),
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self
            .transport
            .audio()
            .map(|audio| audio.stream.device.id.clone())
        else {
            return;
        };
        self.audio_settings.update_device(&id, change);
        self.apply_audio_settings(cx);
    }

    pub(crate) fn audio_sheet_view(&self, t: &Theme, cx: &Context<'_, Self>) -> Option<Div> {
        let sheet = self.audio_sheet.as_ref()?;
        let running = self.transport.audio();
        let config = running.map(|audio| audio.stream.config);
        let devices: &[AudioDeviceInfo] = match &sheet.devices {
            Some(Ok(devices)) => devices,
            _ => &[],
        };
        // What the running device supports, as found when it was opened: it may be one the
        // list leaves out, such as PipeWire's stand-in for the default output.
        let running_info = running.map(|audio| &audio.stream.device);
        let running_id = running_info.map(|device| device.id.as_str());
        let away = self.chosen_device_away();
        let away_name = away.map(|id| self.audio_settings.name_of(id));
        let mut default_name = devices.iter().find(|device| device.is_default).map_or_else(
            || "Follows the system output".to_owned(),
            |device| device.name.clone(),
        );
        // Playing on the default while the chosen device is away: say so where it shows.
        if let (Some(away_name), Some(running)) = (away_name, running_info) {
            default_name = format!("{} · playing until {away_name} is back", running.name);
        }

        // Output device: follow the system default, or a fixed device.
        let mut device_rows = vec![
            device_row(
                t,
                "audio-device-default".into(),
                "System default".into(),
                default_name.into(),
                // Selected: what is playing. While the chosen device is away, that is the
                // default (the fallback), though the choice is kept for when it is back.
                self.audio_settings.device.is_none() || away.is_some(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.choose_device(None, cx)))
            .into_any_element(),
        ];
        for (index, device) in devices.iter().enumerate() {
            let id = device.id.clone();
            let mut detail = if device.is_default {
                format!("{} · default", device.id)
            } else {
                device.id.clone()
            };
            if away == Some(device.id.as_str()) {
                detail = "Connected again · switching to it…".to_owned();
            } else if away.is_some() && running_id == Some(device.id.as_str()) {
                detail.push_str(" · playing for now");
            }
            device_rows.push(
                device_row(
                    t,
                    ("audio-device", index).into(),
                    device.name.clone().into(),
                    detail.into(),
                    away.is_none()
                        && self.audio_settings.device.as_deref() == Some(device.id.as_str()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_device(Some(id.clone()), cx);
                }))
                .into_any_element(),
            );
        }
        // The chosen device while it is unplugged: still chosen, used again when it is back.
        if let (Some(Ok(_)), Some(chosen)) = (&sheet.devices, self.audio_settings.device.as_deref())
            && !devices.iter().any(|device| device.id == chosen)
        {
            device_rows.push(
                device_row(
                    t,
                    "audio-device-missing".into(),
                    self.audio_settings.name_of(chosen).to_owned().into(),
                    "Not connected · Justice switches back to it when it is plugged in".into(),
                    false,
                )
                .into_any_element(),
            );
        }
        if sheet.devices.is_none() {
            device_rows.push(note(t, "Looking for devices…".to_owned()).into_any_element());
        }
        if let Some(Err(error)) = &sheet.devices {
            device_rows
                .push(note(t, format!("Could not list devices: {error}")).into_any_element());
        }

        // Buffer sizes the running device accepts, each with its latency.
        let rate = config.map_or(48_000.0, |config| config.sample_rate.as_f64());
        let range = running_info.and_then(|device| device.buffer_range);
        let buffers = BUFFER_CHOICES.into_iter().map(|frames| {
            let allowed =
                running.is_some() && range.is_none_or(|(min, max)| (min..=max).contains(&frames));
            let selected = config.is_some_and(|config| config.buffer_frames == frames);
            choice(
                t,
                ("audio-buffer", frames as usize).into(),
                frames.to_string(),
                format!("{:.1} ms", f64::from(frames) * 1_000.0 / rate),
                selected,
                allowed,
            )
            .when(allowed && !selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.change_running_device(|device| device.buffer_frames = frames, cx);
                }))
            })
            .into_any_element()
        });

        // Sample rates the running device plays.
        let rates = running_info
            .map(|device| device.sample_rates.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|hz| {
                let selected = config.is_some_and(|config| config.sample_rate.get() == hz);
                let project = hz == self.project.sample_rate.get();
                choice(
                    t,
                    ("audio-rate", hz as usize).into(),
                    format!("{}", f64::from(hz) / 1_000.0),
                    if project {
                        "kHz · project".to_owned()
                    } else {
                        "kHz".to_owned()
                    },
                    selected,
                    true,
                )
                .when(!selected, |chip| {
                    chip.on_click(cx.listener(move |this, _, _, cx| {
                        this.change_running_device(|device| device.sample_rate = Some(hz), cx);
                    }))
                })
                .into_any_element()
            });

        // Device name on the left, shortened if it must be; the numbers always fit.
        let (status_name, status_numbers) = match (running, config) {
            (Some(audio), Some(config)) => (
                audio.stream.device.name.clone(),
                format!(
                    "{} Hz · {} frames ({:.1} ms) · {} dropouts{}",
                    config.sample_rate.get(),
                    config.buffer_frames,
                    config.buffer_millis(),
                    audio.engine.telemetry().xruns(),
                    match justice_plugins::remote::late_blocks() {
                        0 => String::new(),
                        late => format!(" · {late} late plug-in blocks"),
                    },
                ),
            ),
            _ => (
                "No audio output: playback is silent.".to_owned(),
                String::new(),
            ),
        };

        let body = div()
            .id("audio-settings-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .pb(px(10.0))
            .overflow_y_scroll()
            .child(palette::group_heading(t, "Output device"))
            .children(device_rows)
            .child(palette::group_heading(t, "Buffer size (frames)"))
            .child(choice_row().children(buffers))
            .child(palette::group_heading(t, "Sample rate"))
            .child(choice_row().children(rates))
            .child(note(
                t,
                "Smaller buffers answer faster but need more CPU; raise it if you hear dropouts. \
                 Settings are kept per device."
                    .to_owned(),
            ));

        let panel = div()
            .id("audio-settings")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.close_audio_settings(window, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(620.0))
            .max_h(px(560.0))
            .mt(px(56.0))
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.45),
                offset: gpui::point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }])
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(48.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.0))
                            .text_color(t.text)
                            .child("Audio"),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(palette::close_button(t, "audio-close").on_click(
                        cx.listener(|this, _, window, cx| this.close_audio_settings(window, cx)),
                    )),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(30.0))
                    .px(px(16.0))
                    .border_t_1()
                    .border_color(t.border)
                    .bg(t.panel)
                    .text_size(px(11.0))
                    .font_family(theme::mono_font())
                    .text_color(if running.is_some() {
                        t.text_muted
                    } else {
                        t.record
                    })
                    .gap(px(12.0))
                    .child(div().flex_1().min_w(px(0.0)).truncate().child(status_name))
                    .child(div().flex_none().child(status_numbers)),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_audio_settings(window, cx)),
                )
                .child(panel),
        )
    }
}

/// A device row: a radio mark, the name and a quiet detail line.
fn device_row(
    t: &Theme,
    id: gpui::ElementId,
    name: SharedString,
    detail: SharedString,
    selected: bool,
) -> Stateful<Div> {
    let hover = widgets::mix_over(t.elevated, t.text, 0.06);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .mx(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(theme::RADIUS)
        .cursor_pointer()
        .when(selected, |row| {
            row.bg(widgets::mix_over(t.elevated, t.accent, 0.14))
        })
        .when(!selected, |row| row.hover(move |style| style.bg(hover)))
        .child(
            // Radio mark: a ring, filled when chosen.
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(12.0))
                .rounded(theme::RADIUS_LARGE)
                .border_1()
                .border_color(if selected { t.accent } else { t.text_muted })
                .when(selected, |ring| {
                    ring.child(div().size(px(6.0)).rounded(px(3.0)).bg(t.accent))
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(t.text)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_family(theme::mono_font())
                        .text_color(t.text_muted)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(detail),
                ),
        )
}

pub(crate) fn choice_row() -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .px(px(16.0))
        .py(px(4.0))
}

/// A segmented choice: a value and its unit or latency, accent-tinted when selected and
/// dimmed when the device does not support it.
pub(crate) fn choice(
    t: &Theme,
    id: gpui::ElementId,
    value: String,
    detail: String,
    selected: bool,
    allowed: bool,
) -> Stateful<Div> {
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .min_w(px(78.0))
        .px(px(8.0))
        .py(px(5.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(if selected { t.accent } else { t.border })
        .bg(if selected {
            widgets::mix_over(t.control, t.accent, 0.2)
        } else {
            t.control
        })
        .when(allowed && !selected, |chip| {
            chip.cursor_pointer().hover(move |style| style.bg(hover))
        })
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .font_family(theme::mono_font())
                .text_color(if !allowed {
                    t.text_disabled
                } else if selected {
                    t.accent
                } else {
                    t.text
                })
                .child(value),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(if allowed {
                    t.text_muted
                } else {
                    t.text_disabled
                })
                .child(detail),
        )
}

pub(crate) fn note(t: &Theme, text: String) -> Div {
    div()
        .px(px(16.0))
        .pt(px(10.0))
        .text_size(px(11.0))
        .text_color(t.text_muted)
        .child(text)
}
