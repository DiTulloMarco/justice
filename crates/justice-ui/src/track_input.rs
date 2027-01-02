//! What an audio track hears and records (recording_freeze.png part 4): a pair of the input
//! device's channels, one of them, or nothing, chosen in the Channel panel. A track that
//! never chose follows the input in Settings → Audio. And the keyboard and the MIDI channel
//! an instrument track is played from.

use crate::{app::Workspace, menu::MenuItem, region::WorkspaceHandle, theme::Theme, widgets};
use crate::{help::Help as _, menu::MenuAction, menu::MenuKind};
use gpui::{ClickEvent, Context, Div, SharedString, div, prelude::*, px};
use justice_audio::InputChannels;
use justice_core::{Coalesce, Edit, MidiFrom, Track, TrackId, TrackInput};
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

/// The width of the names before the panel's choices, so that the choices line up.
const LABEL: f32 = 72.0;

/// A row of the Channel panel: what is chosen, and its choices in a menu.
fn choice(
    t: &Theme,
    ws: &WorkspaceHandle,
    (id, label): (&'static str, &'static str),
    now: SharedString,
    help: &'static str,
    kind: MenuKind,
) -> Div {
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    let button = div()
        .id(id)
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
        .child(widgets::line(now))
        .child(crate::icons::icon(
            crate::icons::Icon::ChevronDown,
            10.0,
            t.text_muted,
        ))
        .help(help)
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
                .flex()
                .flex_none()
                .w(px(LABEL))
                .text_color(t.text_muted)
                .child(widgets::line(label)),
        )
        .child(button)
}

/// The Channel panel's row for an audio track; `own` is what the settings choose, if an input
/// is chosen.
pub(crate) fn row(t: &Theme, ws: &WorkspaceHandle, track: &Track, own: Option<TrackInput>) -> Div {
    let now = track.input.or(own).unwrap_or(TrackInput::Off);
    choice(
        t,
        ws,
        ("channel-input", tr("Input")),
        name(now),
        tr("Input: what this track hears and records [Click] choose its channels"),
        MenuKind::TrackInput(track.id),
    )
}

/// The Channel panel's rows for an instrument track: the keyboard and the channel it is
/// played from.
pub(crate) fn midi_rows(t: &Theme, ws: &WorkspaceHandle, track: &Track) -> Div {
    let MidiFrom { keyboard, channel } = &track.midi_from;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(6.0))
        .child(choice(
            t,
            ws,
            ("channel-keyboard", tr("MIDI from")),
            keyboard
                .clone()
                .map_or_else(|| tr("All keyboards").into(), SharedString::from),
            tr(
                "MIDI from: the keyboard that plays this track while it is selected, or armed (●) \
                 [Click] choose one",
            ),
            MenuKind::TrackKeyboard(track.id),
        ))
        .child(choice(
            t,
            ws,
            ("channel-midi-channel", tr("Channel")),
            channel_name(*channel),
            tr("Channel: the MIDI channel that plays this track [Click] choose one"),
            MenuKind::TrackMidiChannel(track.id),
        ))
}

/// A MIDI channel as it is said, from 1.
fn channel_name(channel: Option<u8>) -> SharedString {
    channel.map_or_else(
        || tr("All").into(),
        |channel| (channel + 1).to_string().into(),
    )
}

/// The keyboards to choose from: those connected, and the one chosen though it is not.
fn keyboards(connected: &[String], chosen: Option<&String>) -> Vec<String> {
    let mut all = connected.to_vec();
    all.extend(chosen.filter(|name| !connected.contains(name)).cloned());
    all
}

/// A choice in a menu.
fn item(label: SharedString, checked: bool, action: MenuAction) -> MenuItem {
    MenuItem {
        swatch: None,
        label,
        hint: None,
        checked,
        separated: false,
        enabled: true,
        command: false,
        action,
    }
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
            .map(|input| {
                let action = MenuAction::TrackInput(track, input);
                item(listed(input), input == now, action)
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

    /// The keyboards that can play `track`, as a menu.
    pub(crate) fn track_keyboard_menu(&self, track: TrackId) -> Vec<MenuItem> {
        let Some(from) = self.project.track(track).map(|track| &track.midi_from) else {
            return Vec::new();
        };
        let chosen = from.keyboard.as_ref();
        let any = MenuAction::TrackKeyboard(track, None);
        let connected = &self.midi.sources;
        let named = keyboards(connected, chosen)
            .into_iter()
            .enumerate()
            .map(|(place, name)| {
                let action = MenuAction::TrackKeyboard(track, Some(place));
                let label = if connected.contains(&name) {
                    name.clone().into()
                } else {
                    tr_format!("{name} (not connected)", name = name).into()
                };
                item(label, chosen == Some(&name), action)
            });
        std::iter::once(item(tr("All keyboards").into(), chosen.is_none(), any))
            .chain(named)
            .collect()
    }

    /// The MIDI channels that can play `track`, as a menu.
    pub(crate) fn track_midi_channel_menu(&self, track: TrackId) -> Vec<MenuItem> {
        let Some(from) = self.project.track(track).map(|track| &track.midi_from) else {
            return Vec::new();
        };
        std::iter::once(None)
            .chain((0..16).map(Some))
            .map(|channel| {
                let action = MenuAction::TrackMidiChannel(track, channel);
                item(channel_name(channel), from.channel == channel, action)
            })
            .collect()
    }

    /// Chooses the keyboard `track` is played from, by its place in the list.
    pub(crate) fn set_track_keyboard(
        &mut self,
        track: TrackId,
        place: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let chosen = self.project.track(track).map(|track| &track.midi_from);
        let chosen = chosen.and_then(|from| from.keyboard.as_ref());
        let mut all = keyboards(&self.midi.sources, chosen);
        let keyboard = place.and_then(|place| (place < all.len()).then(|| all.swap_remove(place)));
        self.change_track_midi(track, |from| from.keyboard = keyboard, cx);
    }

    /// Changes where `track` is played from.
    pub(crate) fn change_track_midi(
        &mut self,
        track: TrackId,
        change: impl FnOnce(&mut MidiFrom),
        cx: &mut Context<'_, Self>,
    ) {
        let Some(before) = self.project.track(track).map(|track| &track.midi_from) else {
            return;
        };
        let before = before.clone();
        let mut after = before.clone();
        change(&mut after);
        let edit = Edit::SetTrackMidi {
            track,
            before,
            after,
        };
        self.commit(edit, Coalesce::No, cx);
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
    fn a_keyboard_that_went_away_stays_in_the_list() {
        let here = ["Keys".to_owned(), "Pads".to_owned()];
        assert_eq!(keyboards(&here, None), here);
        assert_eq!(keyboards(&here, Some(&here[1])), here);
        let gone = "Old".to_owned();
        assert_eq!(keyboards(&here, Some(&gone)), ["Keys", "Pads", "Old"]);
        assert_eq!(channel_name(Some(9)), "10");
    }

    #[test]
    fn inputs_count_from_one() {
        assert_eq!(name(Stereo(2)), "In 3 + 4");
        assert_eq!(listed(Mono(0)), "In 1 mono");
    }
}
