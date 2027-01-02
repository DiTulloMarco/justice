//! What an audio track hears and records (recording_freeze.png part 4): a pair of the input
//! device's channels, one of them, or nothing, chosen in the Channel panel. A track that
//! never chose follows the input in Settings → Audio.

use crate::{app::Workspace, menu::MenuItem, region::WorkspaceHandle, theme::Theme, widgets};
use crate::{help::Help as _, menu::MenuAction, menu::MenuKind};
use gpui::{ClickEvent, Context, Div, SharedString, div, prelude::*, px};
use justice_audio::InputChannels;
use justice_core::{Coalesce, Edit, Track, TrackId, TrackInput};
use justice_i18n::{tr, tr_format};

/// The most channels listed: PipeWire's default device offers 64, which no one scrolls.
const LISTED: u16 = 32;

/// What the settings choose, as a track's input.
pub(crate) fn of_settings(channels: InputChannels) -> TrackInput {
    match channels {
        InputChannels::Mono(one) => TrackInput::Mono(one),
        InputChannels::Stereo(first) => TrackInput::Stereo(first),
    }
}

/// An input as its button says it: "In 1 + 2".
pub(crate) fn name(input: TrackInput) -> SharedString {
    match input {
        TrackInput::Off => tr("No input").into(),
        TrackInput::Mono(one) => tr_format!("In {channel}", channel = one + 1).into(),
        TrackInput::Stereo(first) => {
            tr_format!("In {left} + {right}", left = first + 1, right = first + 2).into()
        }
    }
}

/// An input as the list says it: "In 1 + 2 stereo".
fn listed(input: TrackInput) -> SharedString {
    match input {
        TrackInput::Off => tr("No input").into(),
        TrackInput::Mono(one) => tr_format!("In {channel} mono", channel = one + 1).into(),
        TrackInput::Stereo(first) => tr_format!(
            "In {left} + {right} stereo",
            left = first + 1,
            right = first + 2
        )
        .into(),
    }
}

/// What a device of `channels` channels offers: each pair, then its channels alone; last,
/// nothing. `now` is listed even if the device lacks it, so that the list shows the choice.
fn choices(channels: u16, now: TrackInput) -> Vec<TrackInput> {
    let channels = channels.min(LISTED);
    let mut all = Vec::new();
    for first in (0..channels).step_by(2) {
        if first + 1 < channels {
            all.push(TrackInput::Stereo(first));
        }
        all.extend((first..channels.min(first + 2)).map(TrackInput::Mono));
    }
    if now != TrackInput::Off && !all.contains(&now) {
        all.push(now);
    }
    all.push(TrackInput::Off);
    all
}

/// The Channel panel's row for it; `own` is what the settings choose, if an input is chosen.
pub(crate) fn row(t: &Theme, ws: &WorkspaceHandle, track: &Track, own: Option<TrackInput>) -> Div {
    let kind = MenuKind::TrackInput(track.id);
    let now = track.input.or(own).unwrap_or(TrackInput::Off);
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    let button = div()
        .id("channel-input")
        .flex()
        .flex_1()
        .min_w(px(0.0))
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(crate::theme::RADIUS_SMALL)
        .bg(t.control)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_color(t.text)
        .child(widgets::line(name(now)))
        .child(crate::icons::icon(
            crate::icons::Icon::ChevronDown,
            10.0,
            t.text_muted,
        ))
        .help(tr(
            "Input: what this track hears and records [Click] choose its channels",
        ))
        .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
            this.toggle_menu(kind, event, window, cx);
        }));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .text_size(crate::theme::FONT_TEXT)
        .child(
            div()
                .flex_none()
                .text_color(t.text_muted)
                .child(tr("Input")),
        )
        .child(button)
}

impl Workspace {
    /// What a track without an input of its own hears; none while no input is chosen.
    pub(crate) fn own_input(&self) -> Option<TrackInput> {
        let input = &self.audio_settings.input;
        input.device.as_ref().map(|_| of_settings(input.channels))
    }

    /// The inputs `track` can take, as a menu.
    pub(crate) fn track_input_menu(&self, track: TrackId) -> Vec<MenuItem> {
        let Some(now) = self.project.track(track).map(|track| track.input) else {
            return Vec::new();
        };
        let now = now.or(self.own_input()).unwrap_or(TrackInput::Off);
        let input = self
            .transport
            .audio()
            .and_then(|audio| audio.input.as_ref());
        choices(input.map_or(0, |input| input.device.channels), now)
            .into_iter()
            .map(|input| MenuItem {
                swatch: None,
                label: listed(input),
                hint: None,
                checked: input == now,
                separated: false,
                enabled: true,
                command: false,
                action: MenuAction::TrackInput(track, input),
            })
            .collect()
    }

    /// Chooses what `track` hears and records.
    pub(crate) fn set_track_input(
        &mut self,
        track: TrackId,
        input: TrackInput,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(before) = self.project.track(track).map(|track| track.input) else {
            return;
        };
        let after = Some(input);
        self.commit(
            Edit::SetTrackInput {
                track,
                before,
                after,
            },
            Coalesce::No,
            cx,
        );
        cx.notify();
    }

    /// From the periodic audio poll: opens the input again with more of its channels when a
    /// track's own input needs them. Not during a take, which it would cut; never with
    /// fewer, which would only interrupt what is heard.
    pub(crate) fn poll_track_inputs(&mut self) {
        if self.take.is_some() {
            return;
        }
        let needs = self.project.tracks.iter().filter_map(|track| track.input);
        let needed = needs.map(TrackInput::needs).max().unwrap_or(0);
        let settings = &self.audio_settings.input;
        if let Some(audio) = self.transport.audio_mut() {
            audio.want_channels(needed, settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TrackInput::{Mono, Off, Stereo};

    #[test]
    fn a_device_offers_its_pairs_its_channels_and_nothing() {
        let all = [
            Stereo(0),
            Mono(0),
            Mono(1),
            Stereo(2),
            Mono(2),
            Mono(3),
            Off,
        ];
        assert_eq!(choices(4, Stereo(0)), all);
        assert_eq!(choices(3, Off), [Stereo(0), Mono(0), Mono(1), Mono(2), Off]);
        assert_eq!(choices(1, Mono(0)), [Mono(0), Off]);
        // Chosen on a bigger device than the one here now: still shown.
        assert_eq!(choices(1, Stereo(4)), [Mono(0), Stereo(4), Off]);
        assert_eq!(choices(0, Off), [Off]);
    }

    #[test]
    fn inputs_count_from_one() {
        assert_eq!(name(Stereo(2)), "In 3 + 4");
        assert_eq!(listed(Mono(0)), "In 1 mono");
    }
}
