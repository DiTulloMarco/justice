//! MIDI keyboards and controllers: every connected source plays the selected track, as the
//! computer keyboard does. Notes go to the engine the moment they arrive (the input thread's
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
use justice_core::{Coalesce, Edit, MidiMapping, Param};
use justice_i18n::{msg, tr_format};
use justice_midi::{LiveMidi, MidiEventKind, MidiMessage};
use std::collections::HashMap;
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
    /// Notes held down, by source, channel and note: the track and pitch they sound on, and
    /// whether the key is up but the pedal holds the note.
    held: HashMap<(String, u8, u8), Held>,
    /// Whether the sustain pedal is down, per source.
    sustain: HashMap<String, bool>,
    /// The wheels and knobs not at rest, by source: the track each one moves, and where it is.
    wheels: HashMap<(String, Control), (usize, f32)>,
    /// The parameter waiting for a controller to be moved (MIDI Learn).
    pub learning: Option<Param>,
    /// Where the control last right-clicked is, as it was drawn: lit while it waits.
    pub pressed_control: Option<(Param, gpui::Bounds<gpui::Pixels>)>,
    /// The parameter a controller last set, and when: one gesture is one undo step.
    gesture: Option<(Param, Instant)>,
}

struct Held {
    track: usize,
    pitch: u8,
    pedalled: bool,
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
        all.map(|((_, control), (track, value))| (*track, *control, *value))
    }

    /// Pitches sounding on a track from MIDI, one bit each.
    pub(crate) fn pressed_on(&self, track: usize) -> u128 {
        self.held
            .values()
            .filter(|held| held.track == track)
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
                self.notify_user(
                    tr_format!(
                        "MIDI: {name} connected. It plays the selected track.",
                        name = name
                    ),
                    cx,
                );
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
                let Some(track) = self.selected_track.filter(|&index| {
                    self.project
                        .tracks
                        .get(index)
                        .is_some_and(|track| track.instrument.is_some())
                }) else {
                    return;
                };
                // A key pressed again while the pedal holds it starts the note again.
                if let Some(old) = self.midi.held.remove(&(source.clone(), channel, note)) {
                    self.live_note_at(old.track, old.pitch, 0, at);
                }
                self.live_note_at(track, note, velocity, at);
                self.midi.held.insert(
                    (source, channel, note),
                    Held {
                        track,
                        pitch: note,
                        pedalled: false,
                    },
                );
            }
            MidiEventKind::NoteOff { channel, note, .. } => {
                let key = (source.clone(), channel, note);
                if self.midi.sustain.get(&source).copied().unwrap_or(false) {
                    if let Some(held) = self.midi.held.get_mut(&key) {
                        held.pedalled = true;
                    }
                } else if let Some(held) = self.midi.held.remove(&key) {
                    self.live_note_at(held.track, held.pitch, 0, at);
                }
            }
            MidiEventKind::ControlChange {
                controller: SUSTAIN,
                value,
                ..
            } => {
                let down = value >= 64;
                self.midi.sustain.insert(source.clone(), down);
                if !down {
                    let lifted: Vec<_> = self
                        .midi
                        .held
                        .iter()
                        .filter(|((from, ..), held)| *from == source && held.pedalled)
                        .map(|(key, _)| key.clone())
                        .collect();
                    for key in lifted {
                        if let Some(held) = self.midi.held.remove(&key) {
                            self.live_note_at(held.track, held.pitch, 0, at);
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
                        self.move_control(source, Control::Cc(controller), value, at);
                    }
                }
            }
            MidiEventKind::PitchBend { value, .. } => {
                // One step further down than up, as MIDI has it.
                let most = if value < 0 { 8_192.0 } else { 8_191.0 };
                let value = f32::from(value) / most;
                self.move_control(source, Control::PitchBend, value, at);
            }
        }
    }

    /// Moves a control of the selected track's instrument, as its keys play it, and records
    /// it when a take runs.
    fn move_control(&mut self, source: String, control: Control, value: f32, at: Instant) {
        let plays = |index: &usize| {
            let track = self.project.tracks.get(*index);
            track.is_some_and(|track| track.instrument.is_some())
        };
        let Some(track) = self.selected_track.filter(plays) else {
            return;
        };
        if !control.is_valid() {
            return;
        }
        let was = self.midi.wheels.remove(&(source.clone(), control));
        // Another track is selected since it moved last: that one lets go.
        if let Some((old, _)) = was.filter(|(old, _)| *old != track) {
            self.send_control(old, control, control.rest(), at);
        }
        if value != control.rest() {
            self.midi.wheels.insert((source, control), (track, value));
        }
        self.send_control(track, control, value, at);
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
                self.live_note(held.track, held.pitch, 0);
            }
        }
        self.midi.sustain.remove(source);
        let wheels: Vec<_> = self
            .midi
            .wheels
            .keys()
            .filter(|(from, _)| from == source)
            .cloned()
            .collect();
        for key in wheels {
            if let Some((track, _)) = self.midi.wheels.remove(&key) {
                self.send_control(track, key.1, key.1.rest(), Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
