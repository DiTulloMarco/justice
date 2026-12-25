//! The audio settings sheet (Ctrl+,): output device, buffer size and sample rate, and the
//! input to record from (none unless chosen).
//!
//! It drops from the top like the command palette and applies each choice at once:
//! the engine restarts on the new setup within a few milliseconds, and playback carries on
//! from where it was. Choices are saved per device ([`justice_audio::AudioSettings`]).

use crate::{
    app::Workspace,
    palette::{self, Dismiss},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Stateful, Window, div,
    prelude::*, px,
};
use justice_audio::{AudioDeviceInfo, AudioError, BUFFER_CHOICES, InputChannels, InputDeviceInfo};
use justice_i18n::{tr, tr_format, tr_plural};
use std::time::{Duration, Instant};

/// Open sheet state: the devices found when it opened.
pub(crate) struct AudioSheet {
    /// `None` while the devices are being listed, on a background thread.
    devices: Option<Result<Vec<AudioDeviceInfo>, String>>,
    /// The input devices, likewise.
    inputs: Option<Result<Vec<InputDeviceInfo>, String>>,
    /// The input's level shown, per channel, linear: the latest peak, falling smoothly.
    input_level: [f32; 2],
    /// When the meter last moved.
    input_level_at: Option<Instant>,
    /// The input device ids last seen, to notice one coming or going while open.
    input_ids: Option<Vec<String>>,
    /// Looking at the input ids on a background thread.
    input_ids_watch: DeviceWatch,
}

/// How fast the input meter falls when the signal drops, dB a second.
const INPUT_METER_FALL_DB: f32 = 24.0;

/// What to tell the user when the chosen input `name` did not open.
fn input_trouble(name: &str, error: &AudioError) -> String {
    match error {
        AudioError::DeviceNotFound(_) => {
            tr_format!(
                "Input {name} is not connected; the input is off. Playback carries on.",
                name = name
            )
        }
        AudioError::InputRate { .. } | AudioError::InputChannels { .. } => {
            tr_format!(
                "The input is off: {error}. Playback carries on.",
                error = error
            )
        }
        _ => {
            tr_format!(
                "Input {name} did not open, so the input is off: {error}. Playback carries on.",
                name = name,
                error = error
            )
        }
    }
}

/// What to tell the user when the output the settings choose did not open.
pub(crate) fn output_trouble(
    settings: &justice_audio::AudioSettings,
    error: &AudioError,
) -> String {
    match (error, settings.device.as_deref()) {
        (AudioError::DeviceNotFound(_), Some(id)) => tr_format!(
            "{device} is not connected: Justice stays silent until it is back, or until you \
             choose another output in Audio settings (Ctrl+,).",
            device = settings.name_of(id)
        ),
        _ => tr_format!(
            "No audio output, playback is silent: {error}",
            error = error
        ),
    }
}

/// How often to look for the chosen device while it is away.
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

    /// False, telling the user, when the chosen output is away: nothing would be heard, so
    /// playback and recording do not start.
    pub(crate) fn output_is_here(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(id) = self.chosen_device_away() else {
            return true;
        };
        let notice = tr_format!(
            "{device} is not available, so nothing would be heard. Connect it, or choose \
             another output in Audio settings (Ctrl+,).",
            device = self.audio_settings.name_of(id)
        );
        self.notify_device(notice, cx);
        false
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
                    Ok(name) => {
                        tr_format!("{name} is back; Justice plays on it again.", name = name)
                    }
                    Err(error) => output_trouble(&this.audio_settings, &error),
                };
                this.notify_device(notice, cx);
            }
        });
    }

    /// Lists the devices again for the open sheet, after one came or went.
    pub(crate) fn refresh_audio_devices(&mut self, cx: &mut Context<'_, Self>) {
        if self.audio_sheet.is_some() {
            self.list_devices(cx, |_, _, _| {});
            self.list_inputs(cx);
        }
    }

    /// The input's periodic housekeeping, from the top bar's poll: tells the user once why
    /// the chosen input is not open, closes one that went away, and feeds the sheet's meter.
    pub(crate) fn poll_audio_input(&mut self, cx: &mut Context<'_, Self>) {
        self.watch_input_list(cx);
        let Some(audio) = self.transport.audio_mut() else {
            return;
        };
        if let Some(input) = audio.close_lost_input() {
            audio.input_error = Some(AudioError::DeviceNotFound(input.device.id.clone()));
            audio.input_error_shown = true;
            let notice = tr_format!(
                "Input {device} was disconnected; the input is off until it is back. Playback \
                 carries on.",
                device = input.device.name
            );
            self.notify_device(notice, cx);
            return;
        }
        if !audio.input_error_shown
            && let Some(error) = audio.input_error.clone()
        {
            audio.input_error_shown = true;
            let id = self.audio_settings.input.device.clone().unwrap_or_default();
            let notice = input_trouble(self.audio_settings.name_of(&id), &error);
            self.notify_device(notice, cx);
            return;
        }
        if audio.input_unplugged() {
            self.watch_chosen_input(cx);
            return;
        }
        let peaks = audio
            .input
            .as_ref()
            .map_or([0.0; 2], |input| input.level().take_peaks());
        if let Some(sheet) = self.audio_sheet.as_mut() {
            let shown = sheet.input_level;
            let now = Instant::now();
            let elapsed = sheet
                .input_level_at
                .map_or(0.0, |at| now.duration_since(at).as_secs_f32());
            sheet.input_level_at = Some(now);
            let fall = 10_f32.powf(-INPUT_METER_FALL_DB * elapsed / 20.0);
            sheet.input_level = [0, 1].map(|c| peaks[c].max(shown[c] * fall));
            if sheet.input_level != shown {
                cx.notify();
            }
        }
    }

    /// While the sheet is open, asks every couple of seconds, on a background thread, for
    /// the input device ids, and lists the inputs again when one came or went.
    fn watch_input_list(&mut self, cx: &mut Context<'_, Self>) {
        let Some(sheet) = self.audio_sheet.as_mut() else {
            return;
        };
        let watch = &mut sheet.input_ids_watch;
        if watch.listing
            || watch
                .last
                .is_some_and(|last| last.elapsed() < DEVICE_WATCH_INTERVAL)
        {
            return;
        }
        watch.listing = true;
        let asking = cx
            .background_executor()
            .spawn(async { justice_audio::CpalBackend::new().input_ids().ok() });
        cx.spawn(async move |this, cx| {
            let ids = asking.await;
            this.update(cx, |this, cx| {
                let Some(sheet) = this.audio_sheet.as_mut() else {
                    return;
                };
                sheet.input_ids_watch.listing = false;
                sheet.input_ids_watch.last = Some(Instant::now());
                let Some(ids) = ids else {
                    return;
                };
                let changed = sheet.input_ids.as_ref().is_some_and(|seen| *seen != ids);
                sheet.input_ids = Some(ids);
                if changed {
                    this.list_inputs(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// While the chosen input is unplugged, asks every couple of seconds, on a background
    /// thread, whether it is back, and opens it again as soon as it is.
    fn watch_chosen_input(&mut self, cx: &mut Context<'_, Self>) {
        let Some(id) = self.audio_settings.input.device.clone() else {
            return;
        };
        let Some(audio) = self.transport.audio_mut() else {
            return;
        };
        let watch = &mut audio.input_watch;
        if watch.listing
            || watch
                .last
                .is_some_and(|last| last.elapsed() < DEVICE_WATCH_INTERVAL)
        {
            return;
        }
        watch.listing = true;
        let looked_for = id.clone();
        let asking = cx
            .background_executor()
            .spawn(async move { crate::audio::has_input(&looked_for).unwrap_or(false) });
        cx.spawn(async move |this, cx| {
            let back = asking.await;
            this.update(cx, |this, cx| {
                let settings = this.audio_settings.input.clone();
                let Some(audio) = this.transport.audio_mut() else {
                    return;
                };
                audio.input_watch.listing = false;
                audio.input_watch.last = Some(Instant::now());
                // Still the one wanted, and still away (not chosen again meanwhile).
                if !back
                    || settings.device.as_deref() != Some(id.as_str())
                    || !audio.input_unplugged()
                {
                    return;
                }
                let notice = match audio.open_input(&settings) {
                    Ok(()) => tr_format!(
                        "Input {device} is back; recording from it.",
                        device = this.audio_settings.name_of(&id)
                    ),
                    Err(error) => {
                        audio.input_error_shown = true;
                        input_trouble(this.audio_settings.name_of(&id), &error)
                    }
                };
                this.notify_device(notice, cx);
                this.refresh_audio_devices(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Lists the input devices for the open sheet on a background thread.
    fn list_inputs(&mut self, cx: &mut Context<'_, Self>) {
        let listing = cx
            .background_executor()
            .spawn(async { crate::audio::input_devices().map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let inputs = listing.await;
            this.update(cx, |this, cx| {
                if let Ok(inputs) = &inputs {
                    let mut changed = false;
                    for input in inputs {
                        changed |= this.audio_settings.remember_name(&input.id, &input.name);
                    }
                    if changed && this.audio_settings.input.device.is_some() {
                        this.audio_settings.save().ok();
                    }
                }
                if let Some(sheet) = this.audio_sheet.as_mut() {
                    sheet.inputs = Some(inputs);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Chooses the input (`None`: none), saves it and opens it, leaving the output alone.
    fn choose_input(
        &mut self,
        id: Option<String>,
        channels: InputChannels,
        cx: &mut Context<'_, Self>,
    ) {
        self.audio_settings.input.device = id;
        self.audio_settings.input.channels = channels;
        if let Err(error) = self.audio_settings.save() {
            self.notify_user(
                tr_format!("Audio settings not saved: {error}", error = error),
                cx,
            );
        }
        let settings = self.audio_settings.input.clone();
        let Some(audio) = self.transport.audio_mut() else {
            cx.notify();
            return;
        };
        if let Err(error) = audio.open_input(&settings) {
            audio.input_error_shown = true;
            let id = settings.device.unwrap_or_default();
            let notice = input_trouble(self.audio_settings.name_of(&id), &error);
            self.notify_device(notice, cx);
        }
        cx.notify();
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
        self.audio_sheet = Some(AudioSheet {
            devices: None,
            inputs: None,
            input_level: [0.0; 2],
            input_level_at: None,
            input_ids: None,
            input_ids_watch: DeviceWatch::default(),
        });
        window.focus(&self.palette_focus);
        cx.notify();
        self.list_devices(cx, |_, _, _| {});
        self.list_inputs(cx);
    }

    fn close_audio_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.audio_sheet = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// Saves the settings and restarts the engine on them.
    fn apply_audio_settings(&mut self, cx: &mut Context<'_, Self>) {
        if let Err(error) = self.audio_settings.save() {
            self.notify_user(
                tr_format!("Audio settings not saved: {error}", error = error),
                cx,
            );
        }
        if let Err(error) = self.restart_audio() {
            let notice = output_trouble(&self.audio_settings, &error);
            self.notify_device(notice, cx);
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
        let away = self.chosen_device_away();
        let default_name = devices.iter().find(|device| device.is_default).map_or_else(
            || tr("Follows the system output").to_owned(),
            |device| device.name.clone(),
        );
        // Output device: follow the system default, or a fixed device.
        let mut device_rows = vec![
            device_row(
                t,
                "audio-device-default".into(),
                tr("System default").into(),
                default_name.into(),
                self.audio_settings.device.is_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.choose_device(None, cx)))
            .into_any_element(),
        ];
        for (index, device) in devices.iter().enumerate() {
            let id = device.id.clone();
            let mut detail = if device.is_default {
                tr_format!("{device} · default", device = device.id)
            } else {
                device.id.clone()
            };
            if away == Some(device.id.as_str()) {
                detail = tr("Connected again · switching to it…").to_owned();
            }
            device_rows.push(
                device_row(
                    t,
                    ("audio-device", index).into(),
                    device.name.clone().into(),
                    detail.into(),
                    self.audio_settings.device.as_deref() == Some(device.id.as_str()),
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
                    tr("Not connected · silent until it is plugged in, or another is chosen")
                        .into(),
                    true,
                )
                .into_any_element(),
            );
        }
        if sheet.devices.is_none() {
            device_rows.push(note(t, tr("Looking for devices…").to_owned()).into_any_element());
        }
        if let Some(Err(error)) = &sheet.devices {
            device_rows.push(
                note(
                    t,
                    tr_format!("Could not list devices: {error}", error = error),
                )
                .into_any_element(),
            );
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
                tr_format!(
                    "{ms} ms",
                    ms = format!("{:.1}", f64::from(frames) * 1_000.0 / rate)
                ),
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
                        tr("kHz · project").to_owned()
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
            (Some(audio), Some(config)) => (audio.stream.device.name.clone(), {
                let (rate, frames, ms, dropouts) = (
                    config.sample_rate.get(),
                    config.buffer_frames,
                    format!("{:.1}", config.buffer_millis()),
                    audio.engine.telemetry().xruns(),
                );
                match justice_plugins::remote::late_blocks() {
                    0 => tr_format!(
                        "{rate} Hz · {frames} frames ({ms} ms) · {dropouts} dropouts",
                        rate = rate,
                        frames = frames,
                        ms = ms,
                        dropouts = dropouts
                    ),
                    late => tr_format!(
                        "{rate} Hz · {frames} frames ({ms} ms) · {dropouts} dropouts · \
                             {late} late plug-in blocks",
                        rate = rate,
                        frames = frames,
                        ms = ms,
                        dropouts = dropouts,
                        late = late
                    ),
                }
            }),
            _ => (
                tr("No audio output: playback is silent.").to_owned(),
                String::new(),
            ),
        };

        let input_rows = self.input_rows(t, sheet, cx);

        let body = div()
.flex()
.flex_col()
            .pb(px(10.0))
            .child(palette::group_heading(t, tr("Output device")))
            .children(device_rows)
            .child(palette::group_heading(t, tr("Buffer size (frames)")))
            .child(choice_row().children(buffers))
            .child(palette::group_heading(t, tr("Sample rate")))
            .child(choice_row().children(rates))
            .child(note(
                t,
                tr("Smaller buffers answer faster but need more CPU; raise it if you hear dropouts. \
                 Settings are kept per device.")
                    .to_owned(),
            ))
            .children(input_rows);

        let body = crate::widgets::scroller("audio-settings-body", body);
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
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr("Audio")),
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
                    .text_size(crate::theme::FONT_TEXT)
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
                // Nothing behind it takes clicks or scrolls.
                .occlude()
                .flex()
                // A column: the sheet shrinks to a small window.
                .flex_col()
                .items_center()
                .pb(px(16.0))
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

impl Workspace {
    /// The sheet's input section: the devices (none first), the chosen one's channels and
    /// its level.
    fn input_rows(&self, t: &Theme, sheet: &AudioSheet, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        let chosen = self.audio_settings.input.device.as_deref();
        let audio = self.transport.audio();
        let open = audio.and_then(|audio| audio.input.as_ref());
        let error = audio.and_then(|audio| audio.input_error.as_ref());
        let inputs: &[InputDeviceInfo] = match &sheet.inputs {
            Some(Ok(inputs)) => inputs,
            _ => &[],
        };
        let mut rows = vec![
            palette::group_heading(t, tr("Input device")).into_any_element(),
            device_row(
                t,
                "audio-input-none".into(),
                tr("None").into(),
                tr("Justice opens no input").into(),
                chosen.is_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.choose_input(None, InputChannels::default(), cx);
            }))
            .into_any_element(),
        ];
        for (index, input) in inputs.iter().enumerate() {
            let is_chosen = chosen == Some(input.id.as_str());
            let channels = u64::from(input.channels);
            let mut detail = if input.is_default {
                tr_plural!(
                    "{device} · {n} channel · default",
                    "{device} · {n} channels · default",
                    channels,
                    device = input.id
                )
            } else {
                tr_plural!(
                    "{device} · {n} channel",
                    "{device} · {n} channels",
                    channels,
                    device = input.id
                )
            };
            if is_chosen && let Some(error) = error {
                detail = match error {
                    AudioError::DeviceNotFound(_) => {
                        tr("Not connected · Justice opens it again when it is plugged in")
                            .to_owned()
                    }
                    _ => tr_format!("Off: {error}", error = error),
                };
            }
            let id = input.id.clone();
            let keep = self.audio_settings.input.channels;
            let count = input.channels;
            rows.push(
                device_row(
                    t,
                    ("audio-input", index).into(),
                    input.name.clone().into(),
                    detail.into(),
                    is_chosen,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The channels chosen stay when this device has them; else its first.
                    let channels = if keep.fits(count) {
                        keep
                    } else {
                        InputChannels::default()
                    };
                    this.choose_input(Some(id.clone()), channels, cx);
                }))
                .into_any_element(),
            );
        }
        if let (Some(Ok(_)), Some(chosen)) = (&sheet.inputs, chosen)
            && !inputs.iter().any(|input| input.id == chosen)
        {
            rows.push(
                device_row(
                    t,
                    "audio-input-missing".into(),
                    self.audio_settings.name_of(chosen).to_owned().into(),
                    tr("Not connected · Justice opens it again when it is plugged in").into(),
                    true,
                )
                .into_any_element(),
            );
        }
        match &sheet.inputs {
            None => rows.push(note(t, tr("Looking for inputs…").to_owned()).into_any_element()),
            Some(Err(error)) => rows.push(
                note(
                    t,
                    tr_format!("Could not list inputs: {error}", error = error),
                )
                .into_any_element(),
            ),
            Some(Ok(_)) => {}
        }

        // The chosen device's channels: each alone (mono) or in pairs (stereo).
        let count = inputs
            .iter()
            .find(|input| Some(input.id.as_str()) == chosen)
            .map(|input| input.channels)
            .or(open.map(|input| input.device.channels));
        if let (Some(id), Some(count)) = (chosen, count) {
            rows.push(palette::group_heading(t, tr("Input channels")).into_any_element());
            let current = self.audio_settings.input.channels;
            let chips = InputChannels::choices(count).into_iter().map(|channels| {
                let selected = channels == current;
                let id = id.to_owned();
                let key = match channels {
                    InputChannels::Mono(first) => usize::from(first),
                    InputChannels::Stereo(first) => 1_000 + usize::from(first),
                };
                choice(
                    t,
                    ("audio-input-channels", key).into(),
                    channels.label(),
                    if channels.width() == 1 {
                        "mono"
                    } else {
                        "stereo"
                    }
                    .to_owned(),
                    selected,
                    true,
                )
                .when(!selected, |chip| {
                    chip.on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_input(Some(id.clone()), channels, cx);
                    }))
                })
                .into_any_element()
            });
            rows.push(choice_row().children(chips).into_any_element());
        }
        if let (Some(input), Some(audio)) = (open, audio) {
            // What a take is moved back by: the sound's way out and back in.
            let id = input.device.id.clone();
            let offset = self.audio_settings.input.offset_ms(&id);
            let rate = f64::from(audio.stream.config.sample_rate.get());
            let measured = self.measured_round_trip();
            let round_trip = crate::recording::devices_round_trip(&crate::recording::Timing {
                rate,
                record_start: 0.0,
                input_lag: 0.0,
                output_delay: 0.0,
                measured,
                output_buffer: f64::from(audio.stream.config.buffer_frames),
                input_buffer: input.buffer_frames.map(f64::from),
                offset_ms: 0.0,
            });
            let measuring = self.is_measuring();
            rows.push(palette::group_heading(t, tr("Recording offset")).into_any_element());
            let steps = [-5.0_f32, -1.0, 0.0, 1.0, 5.0].into_iter().map(|step| {
                let (value, detail) = if step == 0.0 {
                    (
                        tr_format!("{ms} ms", ms = format!("{offset:+.0}")),
                        tr("reset").to_owned(),
                    )
                } else {
                    (format!("{step:+.0}"), tr("ms").to_owned())
                };
                let id = id.clone();
                choice(
                    t,
                    ("audio-record-offset", (step + 100.0) as usize).into(),
                    value,
                    detail,
                    step == 0.0,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let input = &mut this.audio_settings.input;
                    let ms = if step == 0.0 {
                        0.0
                    } else {
                        input.offset_ms(&id) + step
                    };
                    input.set_offset_ms(&id, ms);
                    if let Err(error) = this.audio_settings.save() {
                        this.notify_user(
                            tr_format!("Audio settings not saved: {error}", error = error),
                            cx,
                        );
                    }
                    cx.notify();
                }))
                .into_any_element()
            });
            rows.push(choice_row().children(steps).into_any_element());
            rows.push(
                choice_row()
                    .child(
                        choice(
                            t,
                            "audio-measure-latency".into(),
                            if measuring {
                                tr("Measuring…").to_owned()
                            } else {
                                tr("Measure latency").to_owned()
                            },
                            tr("plays 5 chirps").to_owned(),
                            measuring,
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.measure_latency(cx))),
                    )
                    .into_any_element(),
            );
            rows.push(
                note(t, {
                    let ms = format!("{:.1}", round_trip * 1_000.0);
                    if measured.is_some() {
                        tr_format!(
                            "Takes are moved back by the devices' round trip: {ms} ms \
                                 (measured by loopback). If takes still sound late, lower the \
                                 offset; early, raise it. Measure latency plays 5 short chirps \
                                 on the output (-12 dB).",
                            ms = ms
                        )
                    } else {
                        tr_format!(
                            "Takes are moved back by the devices' round trip: {ms} ms \
                                 (estimated: measure for accuracy). To measure, connect the \
                                 output to the input (a cable, or the microphone at a speaker) \
                                 and press Measure latency: it plays 5 short chirps on the \
                                 output (-12 dB), so mind your headphones.",
                            ms = ms
                        )
                    }
                })
                .into_any_element(),
            );
            rows.push(input_meter(t, input.channels.width(), sheet.input_level));
            rows.push(
                note(
                    t,
                    tr_format!(
                        "Recording from {device} at {rate} Hz, the output's rate.",
                        device = input.device.name,
                        rate = input.sample_rate
                    ),
                )
                .into_any_element(),
            );
        }
        rows
    }
}

/// The input's level: a bar per channel recorded, from −60 dB to 0 dB.
fn input_meter(t: &Theme, width: usize, level: [f32; 2]) -> AnyElement {
    let bar = |linear: f32| {
        let db = 20.0 * linear.max(1.0e-6).log10();
        let fill = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let color = if linear >= 1.0 {
            t.record
        } else if db > -6.0 {
            t.meter_warn
        } else {
            t.accent
        };
        div()
            .h(px(4.0))
            .w_full()
            .rounded(px(2.0))
            .bg(t.control)
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(fill))
                    .rounded(px(2.0))
                    .bg(color),
            )
    };
    let peak = level[..width].iter().copied().fold(0.0_f32, f32::max);
    let readout = if peak < 1.0e-6 {
        tr("−∞ dB").to_owned()
    } else {
        tr_format!("{db} dB", db = format!("{:.0}", 20.0 * peak.log10()))
    };
    div()
        .id("audio-input-meter")
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(16.0))
        .pt(px(8.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(3.0))
                .children(level[..width].iter().map(|&linear| bar(linear))),
        )
        .child(
            div()
                .flex_none()
                .min_w(px(52.0))
                .text_size(crate::theme::FONT_SMALL)
                .font_family(theme::mono_font())
                .text_color(t.text_muted)
                .child(readout),
        )
        .into_any_element()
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
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(name),
                )
                .child(
                    div()
                        .text_size(crate::theme::FONT_SMALL)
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
                .text_size(crate::theme::FONT_TEXT)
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
                .text_size(crate::theme::FONT_SMALL)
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
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_output_is_named_and_never_replaced() {
        let id = "alsa:not-a-device-of-this-computer";
        let mut settings = justice_audio::AudioSettings {
            device: Some(id.into()),
            ..Default::default()
        };
        settings.remember_name(id, "Desk interface");
        let missing = AudioError::DeviceNotFound(id.into());
        let notice = output_trouble(&settings, &missing);
        assert!(
            notice.contains("Desk interface is not connected"),
            "{notice}"
        );
        assert!(notice.contains("silent"), "{notice}");
        // Nothing opens in its place: an error, whatever outputs this computer has.
        let started =
            crate::audio::LiveAudio::start(&settings, justice_core::SampleRate::default());
        assert!(started.is_err());
    }
}
