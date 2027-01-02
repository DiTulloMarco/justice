//! Monitoring: hearing the audio input through an audio track, and arming tracks for
//! recording. A track's monitor setting is an edit; its arm is saved with the project but
//! is not one, so undo never disarms a track mid-take.

use crate::app::{Scope, Workspace};
use crate::help::Help as _;
use crate::region::WorkspaceHandle;
use crate::theme::Theme;
use crate::widgets;
use gpui::{Context, Div, div, prelude::*, px};
use justice_core::{Coalesce, Edit, Monitor, Track, TrackId, TrackKind};
use justice_i18n::{tr, tr_format};
use std::sync::atomic::{AtomicBool, Ordering};

/// The feedback warning was shown in this run.
static FEEDBACK_WARNED: AtomicBool = AtomicBool::new(false);

/// Words in a device's id or name that mark it as plugged in, not built into the computer:
/// with one of those, the microphone does not hear the speakers.
const EXTERNAL: [&str; 6] = [
    "usb",
    "bluez",
    "bluetooth",
    "hdmi",
    "displayport",
    "headset",
];

/// Whether a device looks built into the computer (onboard audio, or the system default,
/// which usually is).
fn built_in(id: &str, name: &str) -> bool {
    let text = format!("{id} {name}").to_lowercase();
    !EXTERNAL.iter().any(|word| text.contains(word))
}

impl Workspace {
    /// Arms or disarms a track: saved, not undoable.
    pub(crate) fn set_track_armed(&mut self, id: TrackId, armed: bool, cx: &mut Context<'_, Self>) {
        if armed
            && let Some(track) = self
                .project
                .track(id)
                .filter(|track| track.frozen.is_some())
        {
            let name = track.name.clone();
            self.say_frozen(&name, cx);
            return;
        }
        let position = self.transport.position();
        let Some(track) = std::sync::Arc::make_mut(&mut self.project).track_mut(id) else {
            return;
        };
        track.armed = armed;
        let hears = track.monitors();
        let plays = track.kind == TrackKind::Instrument;
        self.history.mark_unsaved();
        self.after_project_change(position, Scope::ALL);
        if hears {
            self.warn_feedback(cx);
        }
        // The keyboards play the selected track: an armed instrument is the one to play.
        if plays
            && armed
            && let Some(index) = self.project.tracks.iter().position(|track| track.id == id)
        {
            self.select_to_play(index, cx);
        }
        if armed {
            // Delete right after an arm click must take neither the last take, still
            // selected, nor a track.
            self.clips.selection = std::sync::Arc::default();
            self.selected_to_play = true;
        }
        cx.notify();
    }

    /// Steps a track's monitoring on: off, auto, on.
    pub(crate) fn cycle_monitor(&mut self, track: &Track, cx: &mut Context<'_, Self>) {
        let after = track.monitor.next();
        self.commit(
            Edit::SetTrackMonitor {
                track: track.id,
                before: track.monitor,
                after,
            },
            Coalesce::No,
            cx,
        );
        if after.hears(track.armed) {
            self.warn_feedback(cx);
        }
    }

    /// Once a run: when a track starts hearing a built-in microphone through built-in
    /// speakers, says to use headphones. It does not stop it.
    fn warn_feedback(&mut self, cx: &mut Context<'_, Self>) {
        let Some(audio) = self.transport.audio() else {
            return;
        };
        let Some(input) = audio.input.as_ref() else {
            return;
        };
        let output = &audio.stream.device;
        if built_in(&input.device.id, &input.device.name)
            && built_in(&output.id, &output.name)
            && !FEEDBACK_WARNED.swap(true, Ordering::Relaxed)
        {
            self.notify_device(
                tr_format!(
                    "Use headphones: {input} hears {output}, and monitoring can howl.",
                    input = input.device.name,
                    output = output.name
                ),
                cx,
            );
        }
    }
}

/// What the monitor button is set to, and what a click makes it.
fn monitor_text(monitor: Monitor) -> &'static str {
    match monitor {
        Monitor::Off => tr(
            "Input monitoring, off: you do not hear your microphone or instrument through the track [Click] automatic",
        ),
        Monitor::Auto => tr(
            "Input monitoring, automatic: you hear your microphone or instrument through the track while it is armed (●) [Click] always",
        ),
        Monitor::On => tr(
            "Input monitoring, always on: you hear your microphone or instrument through the track, armed or not [Click] off",
        ),
    }
}

/// The arm button (●) of a track that records.
pub(crate) fn arm_chip(
    id: impl Into<gpui::ElementId>,
    track: &Track,
    t: &Theme,
    ws: &WorkspaceHandle,
) -> gpui::Stateful<gpui::Div> {
    let track_id = track.id;
    let armed = track.armed;
    widgets::chip(id, t, "●", armed, t.recording)
        .help(tr("Arm: Record (Ctrl+R) records on this track"))
        .cursor_pointer()
        .on_click(ws.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.set_track_armed(track_id, !armed, cx);
        }))
}

/// Whether a track's header shows the monitor button: while it is armed, and while the
/// monitor is always on, which is heard armed or not and must not go unseen.
fn shows_monitor(track: &Track) -> bool {
    track.kind == TrackKind::Audio && (track.armed || track.monitor == Monitor::On)
}

/// A track header's buttons in one row: mute, solo and arm (●), at the same place on every
/// track, and before them an audio track's monitor when it shows.
pub(crate) fn header_chips(index: usize, track: &Track, t: &Theme, ws: &WorkspaceHandle) -> Div {
    let mute_solo = crate::dock::mute_solo(index, track, t, ws);
    if matches!(track.kind, TrackKind::Bus | TrackKind::Group) {
        return mute_solo;
    }
    let armed = track.armed;
    let monitored = track.clone();
    let arm = arm_chip(("arm", index), track, t, ws);
    div()
        .flex()
        .gap(px(3.0))
        .when(shows_monitor(track), |row| {
            row.child(
                monitor_button(index, track.monitor, armed, t)
                    .help(monitor_text(track.monitor))
                    .cursor_pointer()
                    .on_click(ws.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.cycle_monitor(&monitored, cx);
                    })),
            )
        })
        .child(mute_solo)
        .child(arm)
}

/// The monitor's square button, a headphones icon: outlined while off, softly lit with a
/// "a" between the ear cups on auto (fully lit while the track is armed), lit while on.
fn monitor_button(index: usize, monitor: Monitor, armed: bool, t: &Theme) -> gpui::Stateful<Div> {
    let soft = widgets::mix_over(t.control, t.accent, 0.4);
    let (fill, ink, outline) = match monitor {
        Monitor::Off => (gpui::Rgba { a: 0.0, ..t.panel }, t.text_muted, t.text_muted),
        Monitor::Auto if armed => (t.accent, t.on_accent, t.accent),
        Monitor::Auto => (soft, t.text, soft),
        Monitor::On => (t.accent, t.on_accent, t.accent),
    };
    div()
        .id(("monitor", index))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(crate::theme::RADIUS)
        .bg(fill)
        .border_1()
        .border_color(outline)
        .child(crate::icons::icon(
            if monitor == Monitor::Auto {
                crate::icons::Icon::HeadphonesAuto
            } else {
                crate::icons::Icon::Headphones
            },
            14.0,
            ink,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monitor_button_shows_while_armed_or_always_on() {
        let mut track = Track::new(TrackId::new(1), "Voice", TrackKind::Audio);
        track.monitor = Monitor::Auto;
        assert!(!shows_monitor(&track));
        track.armed = true;
        assert!(shows_monitor(&track));
        track.armed = false;
        track.monitor = Monitor::On;
        assert!(shows_monitor(&track), "heard, so seen");
        track.kind = TrackKind::Instrument;
        track.armed = true;
        assert!(!shows_monitor(&track));
    }

    #[test]
    fn built_in_devices_are_told_from_plugged_in_ones() {
        assert!(built_in(
            "pipewire:alsa_input.pci-0000_00_1f.3.analog-stereo",
            "Built-in Audio Analog Stereo"
        ));
        assert!(built_in("pipewire:input_default", "System input"));
        assert!(!built_in(
            "pipewire:alsa_input.usb-Focusrite_Scarlett_2i2-00.analog-stereo",
            "Scarlett 2i2"
        ));
        assert!(!built_in("pipewire:bluez_output.AA_BB", "WH-1000XM4"));
    }
}
