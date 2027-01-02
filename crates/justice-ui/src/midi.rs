//! MIDI keyboards and controllers: every connected source plays the selected track, as the
//! computer keyboard does, or the tracks that chose it. Notes go to the engine the moment they arrive (the input thread's
//! channel is awaited, not polled per frame). The sustain pedal (CC 64) holds released notes
//! until it is lifted. The pitch wheel, the mod wheel and every controller no parameter is
//! bound to go to the track's instrument, and into its clips while it records.
//!
//! MIDI Learn: right-click a knob, fader or selector, choose Learn MIDI, and move a control
//! on the keyboard: its controller then sets that parameter across its range. Bindings are
//! saved with the project and undoable.

use crate::app::Workspace;
use gpui::Context;
use justice_core::controls::Control;
use justice_core::{Coalesce, Edit, MidiMapping, Param, Track};
use justice_i18n::{msg, tr_format};
use justice_midi::{LiveMidi, MidiEventKind, MidiMessage};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Controller moves closer together than this, on one parameter, are one undo step.
const CC_GESTURE: Duration = Duration::from_millis(600);

/// Controller number of the sustain pedal.
const SUSTAIN: u8 = 64;

/// MIDI input state kept by the workspace.
#[derive(Default)]
pub(crate) struct Midi {
    /// Connected sources, by name.
    pub sources: Vec<String>,
    /// Why MIDI input couldn't start, when it couldn't.
    pub trouble: Option<String>,
    /// Notes held down, by source, channel and note: the tracks and pitch they sound on, and
    /// whether the key is up but the pedal holds the note.
    held: HashMap<(String, u8, u8), Held>,
    /// The sustain pedals that are down, by source and channel: the tracks each played when it
    /// went down.
    sustain: HashMap<(String, u8), Vec<usize>>,
    /// The wheels and knobs not at rest, by source and channel: the tracks each one moves, and
    /// where it is.
    wheels: HashMap<(String, u8, Control), (Vec<usize>, f32)>,
    /// The parameter waiting for a controller to be moved (MIDI Learn).
    pub learning: Option<Param>,
    /// Where the control last right-clicked is, as it was drawn: lit while it waits.
    pub pressed_control: Option<(Param, gpui::Bounds<gpui::Pixels>)>,
    /// The parameter a controller last set, and when: one gesture is one undo step.
    gesture: Option<(Param, Instant)>,
}

struct Held {
    tracks: Vec<usize>,
    pitch: u8,
    pedalled: bool,
}

/// The tracks that what `source` sends on `channel` plays: the selected one, and every armed
/// one with a keyboard or a channel of its own, so that two keyboards play two tracks at once.
fn players(
    tracks: &[Arc<Track>],
    selected: Option<usize>,
    source: &str,
    channel: u8,
) -> Vec<usize> {
    let plays = |(index, track): &(usize, &Arc<Track>)| {
        track.instrument.is_some()
            && track.midi_from.hears(source, channel)
            && (selected == Some(*index) || track.armed && !track.midi_from.is_any())
    };
    let playing = tracks.iter().enumerate().filter(plays);
    playing.map(|(index, _)| index).collect()
}

/// Where to light the control MIDI Learn waits for: the one right-clicked, when it is the
/// one learning.
fn waiting_place(
    learning: Option<Param>,
    pressed: Option<(Param, gpui::Bounds<gpui::Pixels>)>,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let (param, bounds) = pressed?;
    (learning == Some(param)).then_some(bounds)
}

/// An accent outline over the control MIDI Learn waits for. Drawn by the workspace, which
/// renders when learning starts or ends, so the cached panels underneath do not.
pub(crate) fn learn_outline(t: &crate::theme::Theme, midi: &Midi) -> Option<gpui::Div> {
    use gpui::{Styled, div, px};
    let bounds = waiting_place(midi.learning, midi.pressed_control)?;
    Some(
        div()
            .absolute()
            .left(bounds.origin.x - px(2.0))
            .top(bounds.origin.y - px(2.0))
            .w(bounds.size.width + px(4.0))
            .h(bounds.size.height + px(4.0))
            .rounded(crate::theme::RADIUS_SMALL)
            .border_2()
            .border_color(t.accent),
    )
}

impl Midi {
    /// The wheels and knobs not at rest: the track each moves, and where it is.
    pub(crate) fn wheels(&self) -> impl Iterator<Item = (usize, Control, f32)> + '_ {
        let all = self.wheels.iter();
        all.flat_map(|((.., control), (tracks, value))| {
            tracks.iter().map(|track| (*track, *control, *value))
        })
    }

    /// Pitches sounding on a track from MIDI, one bit each.
    pub(crate) fn pressed_on(&self, track: usize) -> u128 {
        self.held
            .values()
            .filter(|held| held.tracks.contains(&track))
            .fold(0, |bits, held| bits | 1 << held.pitch)
    }
}

impl Workspace {
    /// Opens the MIDI input and listens to it for the life of the window. Without a MIDI
    /// system Justice simply has no MIDI input.
    pub(crate) fn start_midi(&mut self, cx: &mut Context<'_, Self>) {
        let midi = match LiveMidi::start() {
            Ok(midi) => midi,
            Err(error) => {
                self.midi.trouble = Some(error.to_string());
                return;
            }
        };
        let messages = midi.messages;
        cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                if this
                    .update(cx, |this, cx| this.on_midi(message, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_midi(&mut self, message: MidiMessage, cx: &mut Context<'_, Self>) {
        match message {
            MidiMessage::Connected(name) => {
                // A track that chose a keyboard or a channel may be played by another one.
                let chosen = self.project.tracks.iter().any(|t| !t.midi_from.is_any());
                let text = if chosen {
                    tr_format!("MIDI: {name} connected.", name = name)
                } else {
                    tr_format!(
                        "MIDI: {name} connected. It plays the selected track.",
                        name = name
                    )
                };
                self.notify_user(text, cx);
                self.midi.sources.push(name);
            }
            MidiMessage::Disconnected(name) => {
                self.midi.sources.retain(|source| *source != name);
                self.release_midi_source(&name);
                self.notify_user(tr_format!("MIDI: {name} disconnected.", name = name), cx);
            }
            MidiMessage::Event { source, kind, at } => self.on_midi_event(source, kind, at, cx),
        }
        cx.notify();
    }

    /// Handles a message the input thread received at `at`; notes play a fixed time after it.
    fn on_midi_event(
        &mut self,
        source: String,
        kind: MidiEventKind,
        at: Instant,
        cx: &mut Context<'_, Self>,
    ) {
        match kind {
            MidiEventKind::NoteOn {
                channel,
                note,
                velocity,
            } => {
                // While the tap panel is open, a key taps the tempo instead of playing.
                if self.tap.is_open() {
                    if velocity > 0 {
                        self.tap(cx);
                    }
                    return;
                }
                let tracks = players(&self.project.tracks, self.selected_track, &source, channel);
                if tracks.is_empty() {
                    return;
                }
                // A key pressed again while the pedal holds it starts the note again.
                if let Some(old) = self.midi.held.remove(&(source.clone(), channel, note)) {
                    self.release(&old, at);
                }
                for &track in &tracks {
                    self.live_note_at(track, note, velocity, at);
                }
                self.midi.held.insert(
                    (source, channel, note),
                    Held {
                        tracks,
                        pitch: note,
                        pedalled: false,
                    },
                );
            }
            MidiEventKind::NoteOff { channel, note, .. } => {
                let key = (source.clone(), channel, note);
                let sustained = self
                    .midi
                    .held
                    .get(&key)
                    .is_some_and(|held| self.is_pedalled(&source, &held.tracks));
                if sustained {
                    if let Some(held) = self.midi.held.get_mut(&key) {
                        held.pedalled = true;
                    }
                } else if let Some(held) = self.midi.held.remove(&key) {
                    self.release(&held, at);
                }
            }
            MidiEventKind::ControlChange {
                channel,
                controller: SUSTAIN,
                value,
            } => {
                let pedal = (source.clone(), channel);
                if value >= 64 {
                    let tracks =
                        players(&self.project.tracks, self.selected_track, &source, channel);
                    self.midi.sustain.entry(pedal).or_insert(tracks);
                } else if self.midi.sustain.remove(&pedal).is_some() {
                    // Another channel's pedal may still hold some.
                    let lifted: Vec<_> = self
                        .midi
                        .held
                        .iter()
                        .filter(|((from, ..), held)| {
                            *from == source
                                && held.pedalled
                                && !self.is_pedalled(&source, &held.tracks)
                        })
                        .map(|(key, _)| key.clone())
                        .collect();
                    for key in lifted {
                        if let Some(held) = self.midi.held.remove(&key) {
                            self.release(&held, at);
                        }
                    }
                }
            }
            MidiEventKind::ControlChange {
                channel,
                controller,
                value,
            } => {
                if let Some(param) = self.midi.learning.take() {
                    self.bind_midi(param, channel, controller, cx);
                } else {
                    let bound =
                        |m: &MidiMapping| (m.channel, m.controller) == (channel, controller);
                    if self.project.midi_map.iter().any(bound) {
                        self.apply_controller(channel, controller, value, cx);
                    } else {
                        let value = f32::from(value.min(127)) / 127.0;
                        self.move_control((source, channel), Control::Cc(controller), value, at);
                    }
                }
            }
            MidiEventKind::PitchBend { channel, value } => {
                // One step further down than up, as MIDI has it.
                let most = if value < 0 { 8_192.0 } else { 8_191.0 };
                let value = f32::from(value) / most;
                self.move_control((source, channel), Control::PitchBend, value, at);
            }
        }
    }

    /// Whether a pedal of `source` that is down holds notes on `tracks`: one on a channel that
    /// plays any of them, now or when it went down.
    fn is_pedalled(&self, source: &str, tracks: &[usize]) -> bool {
        let pedals = self.midi.sustain.iter();
        pedals
            .filter(|((from, _), _)| from == source)
            .any(|((_, channel), then)| {
                let now = players(&self.project.tracks, self.selected_track, source, *channel);
                tracks
                    .iter()
                    .any(|track| then.contains(track) || now.contains(track))
            })
    }

    /// Lets go of a note on the tracks it sounds on.
    fn release(&mut self, held: &Held, at: Instant) {
        for &track in &held.tracks {
            self.live_note_at(track, held.pitch, 0, at);
        }
    }

    /// Moves a control of the instruments a keyboard plays on a channel, as its keys play
    /// them, and records it when a take runs.
    fn move_control(
        &mut self,
        (source, channel): (String, u8),
        control: Control,
        value: f32,
        at: Instant,
    ) {
        if !control.is_valid() {
            return;
        }
        let tracks = players(&self.project.tracks, self.selected_track, &source, channel);
        if tracks.is_empty() {
            return;
        }
        let key = (source, channel, control);
        // It plays other tracks since it moved last: those before let go.
        let (before, _) = self.midi.wheels.remove(&key).unwrap_or_default();
        for old in before.into_iter().filter(|old| !tracks.contains(old)) {
            self.send_control(old, control, control.rest(), at);
        }
        for &track in &tracks {
            self.send_control(track, control, value, at);
        }
        if value != control.rest() {
            self.midi.wheels.insert(key, (tracks, value));
        }
    }

    fn send_control(&mut self, track: usize, control: Control, value: f32, at: Instant) {
        self.record_control(track, control, value, at);
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.control(track, control, value);
        }
    }

    /// Waits for a controller to bind to `param`.
    pub(crate) fn learn_midi(&mut self, param: Param, cx: &mut Context<'_, Self>) {
        self.midi.learning = Some(param);
        let what = crate::names::param_name(param);
        let message = if self.midi.sources.is_empty() {
            tr_format!(
                "MIDI Learn: {what}. Connect a MIDI controller and move a knob or fader on it. Esc cancels.",
                what = what
            )
        } else {
            tr_format!(
                "MIDI Learn: move a knob or fader on your controller to bind it to {what}. Esc cancels.",
                what = what
            )
        };
        self.notify_device(message, cx);
    }

    /// Removes `param`'s binding.
    pub(crate) fn forget_midi(&mut self, param: Param, cx: &mut Context<'_, Self>) {
        let before = self.project.midi_map.clone();
        let after: Vec<_> = before
            .iter()
            .copied()
            .filter(|m| m.param != param)
            .collect();
        self.commit(
            Edit::SetMidiMap {
                label: msg("Forget MIDI"),
                before,
                after,
            },
            Coalesce::No,
            cx,
        );
    }

    /// Binds a controller to `param`, replacing what either was bound to.
    fn bind_midi(&mut self, param: Param, channel: u8, controller: u8, cx: &mut Context<'_, Self>) {
        let before = self.project.midi_map.clone();
        let mut after: Vec<_> = before
            .iter()
            .copied()
            .filter(|m| m.param != param && (m.channel, m.controller) != (channel, controller))
            .collect();
        after.push(MidiMapping {
            channel,
            controller,
            param,
        });
        self.commit(
            Edit::SetMidiMap {
                label: msg("Learn MIDI"),
                before,
                after,
            },
            Coalesce::No,
            cx,
        );
        let what = crate::names::param_name(param);
        self.notify_user(
            tr_format!(
                "{what} follows CC {controller} on channel {channel}.",
                what = what,
                controller = controller,
                channel = channel + 1
            ),
            cx,
        );
    }

    /// Sets the parameters a controller is bound to.
    fn apply_controller(
        &mut self,
        channel: u8,
        controller: u8,
        value: u8,
        cx: &mut Context<'_, Self>,
    ) {
        let targets: Vec<Param> = self
            .project
            .midi_map
            .iter()
            .filter(|m| (m.channel, m.controller) == (channel, controller))
            .map(|m| m.param)
            .collect();
        let now = Instant::now();
        for param in targets {
            let coalesce = match self.midi.gesture {
                Some((last, at)) if last == param && now - at < CC_GESTURE => {
                    Coalesce::WithPrevious
                }
                _ => Coalesce::No,
            };
            let spec = param.spec();
            let value = spec.from_normalized(f64::from(value) / 127.0);
            self.set_param(param, value, coalesce, cx);
            self.midi.gesture = Some((param, now));
        }
    }

    /// Releases every note a source holds: it went away mid-note.
    fn release_midi_source(&mut self, source: &str) {
        let gone: Vec<_> = self
            .midi
            .held
            .keys()
            .filter(|(from, ..)| from == source)
            .cloned()
            .collect();
        for key in gone {
            if let Some(held) = self.midi.held.remove(&key) {
                self.release(&held, Instant::now());
            }
        }
        self.midi.sustain.retain(|(from, _), _| from != source);
        let wheels: Vec<_> = self
            .midi
            .wheels
            .keys()
            .filter(|(from, ..)| from == source)
            .cloned()
            .collect();
        for key in wheels {
            let (tracks, _) = self.midi.wheels.remove(&key).unwrap_or_default();
            for track in tracks {
                self.send_control(track, key.2, key.2.rest(), Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{MidiFrom, TrackId, TrackKind};

    #[test]
    fn only_the_control_learning_is_lit() {
        let at = gpui::Bounds::new(
            gpui::point(gpui::px(10.0), gpui::px(20.0)),
            gpui::size(gpui::px(30.0), gpui::px(30.0)),
        );
        let knob = Param::MasterVolume;
        assert_eq!(waiting_place(Some(knob), Some((knob, at))), Some(at));
        // Learned or cancelled: nothing lit.
        assert_eq!(waiting_place(None, Some((knob, at))), None);
        // Learning another: not this one.
        assert_eq!(
            waiting_place(Some(Param::MasterLimiter), Some((knob, at))),
            None
        );
    }

    #[test]
    fn a_keyboard_plays_the_selected_track_and_armed_ones_of_its_own() {
        let track = |keyboard: Option<&str>, channel, armed| {
            let mut track = Track::new(TrackId::new(1), "T", TrackKind::Instrument);
            track.instrument = Some(justice_core::Instrument::default());
            track.midi_from = MidiFrom {
                keyboard: keyboard.map(str::to_owned),
                channel,
            };
            track.armed = armed;
            Arc::new(track)
        };
        let tracks = [
            track(None, None, true),
            track(Some("Keys"), None, true),
            track(Some("Pads"), Some(9), true),
            track(Some("Pads"), None, false),
        ];
        // As before for a track that chose nothing: only while it is selected, armed or not.
        assert_eq!(players(&tracks, Some(0), "Other", 0), [0]);
        assert_eq!(players(&tracks, None, "Other", 0), [0_usize; 0]);
        // Two keyboards, two tracks.
        assert_eq!(players(&tracks, Some(1), "Keys", 0), [1]);
        assert_eq!(players(&tracks, Some(1), "Pads", 9), [2]);
        assert_eq!(players(&tracks, Some(1), "Pads", 0), [0_usize; 0]);
        // One's own keyboard plays it unarmed once it is selected.
        assert_eq!(players(&tracks, Some(3), "Pads", 9), [2, 3]);
        assert_eq!(players(&tracks, Some(3), "Keys", 0), [1]);
    }
}
