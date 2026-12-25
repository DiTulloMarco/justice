//! The computer keyboard as a MIDI keyboard (M4), and auditioning notes from the piano roll.
//!
//! Toggled with Ctrl+M. Two keyboards, an octave apart: the bottom row plays white keys
//! from C with the black keys on the home row, the Q row plays white keys from the C above
//! with the black keys on the number row:
//!
//! ```text
//!    2 3   5 6 7   9 0            C# D#  F# G# A#  C# D#    (octave up)
//!   Q W E R T Y U I O P          C D E F G A B C D E
//!   A S   F G H   K L             C# D#  F# G# A#  C# D#
//!   \ Z X C V B N M , .          C D E F G A B C D E
//! ```
//!
//! The key left of Z is `\` on some layouts and `<` on others; both play C. Minus and
//! equals move an octave down and up, the brackets change velocity. Notes play the selected
//! track's instrument, whether or not the transport is running.
//!
//! Auto-repeat arrives as a key-up and a key-down a fraction of a millisecond apart. A
//! key-up only releases its note after [`RELEASE_GRACE`]: a key-down within it is a repeat,
//! and the note goes on sounding instead of restarting with a click.

use crate::app::Workspace;
use gpui::{Context, KeyDownEvent, KeyUpEvent, Window};
use justice_i18n::{tr, tr_format};
use std::{collections::HashMap, time::Duration};

/// How long a released key waits before its note stops, in case it was auto-repeat.
const RELEASE_GRACE: Duration = Duration::from_millis(20);

/// Highest first note of the keyboard's octave; the lowest is C-1 (MIDI 0).
const HIGHEST_BASE: u8 = 96;
/// Semitones from the lowest key to the highest (the E above the upper keyboard's C).
pub(crate) const SPAN: u8 = 28;
/// Velocity step for C and V.
const VELOCITY_STEP: u8 = 20;

/// Computer keyboard state.
pub(crate) struct ComputerKeys {
    pub enabled: bool,
    /// Pitch of the A key.
    pub base: u8,
    pub velocity: u8,
    /// Keys down and the note each started, so the right note stops even if the octave
    /// changed while the key was held.
    held: HashMap<String, Held>,
    /// Counts key-ups, so a release that waited knows whether its key came back.
    releases: u64,
}

struct Held {
    track: usize,
    pitch: u8,
    /// Set by a key-up: the note stops unless the key comes back first.
    releasing: Option<u64>,
}

impl Default for ComputerKeys {
    fn default() -> Self {
        Self {
            enabled: false,
            base: 60,
            velocity: 100,
            held: HashMap::new(),
            releases: 0,
        }
    }
}

impl ComputerKeys {
    /// Pitches held down on a track, one bit each.
    pub(crate) fn pressed_on(&self, track: usize) -> u128 {
        self.held
            .values()
            .filter(|held| held.track == track)
            .fold(0, |bits, held| bits | 1 << held.pitch)
    }
}

/// Semitones above the base for a key, if it plays a note.
#[must_use]
pub(crate) fn key_offset(key: &str) -> Option<u8> {
    Some(match key {
        // Lower keyboard: white keys from \ (or <, left of Z), each black key on the key
        // above and between its two white neighbours.
        "\\" | "<" => 0,
        "a" => 1,
        "z" => 2,
        "s" => 3,
        "x" => 4,
        "c" => 5,
        "f" => 6,
        "v" => 7,
        "g" => 8,
        "b" => 9,
        "h" => 10,
        "n" => 11,
        "m" => 12,
        "k" => 13,
        "," => 14,
        "l" => 15,
        "." => 16,
        // Upper keyboard, an octave up.
        "q" => 12,
        "2" => 13,
        "w" => 14,
        "3" => 15,
        "e" => 16,
        "r" => 17,
        "5" => 18,
        "t" => 19,
        "6" => 20,
        "y" => 21,
        "7" => 22,
        "u" => 23,
        "i" => 24,
        "9" => 25,
        "o" => 26,
        "0" => 27,
        "p" => 28,
        _ => return None,
    })
}

/// [`pitch_name`], written as the project's key writes it.
pub(crate) fn pitch_name_in(scale: Option<justice_core::scale::Scale>, pitch: u8) -> String {
    match scale {
        Some(scale) => format!("{}{}", scale.note_name(pitch), i32::from(pitch / 12) - 1),
        None => pitch_name(pitch),
    }
}

/// Name of a pitch, C4 being middle C (MIDI 60).
#[must_use]
pub(crate) fn pitch_name(pitch: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(pitch % 12)],
        i32::from(pitch / 12) - 1
    )
}

impl Workspace {
    /// Starts a live note on a track, through the engine.
    pub(crate) fn live_note(&mut self, track: usize, pitch: u8, velocity: u8) {
        self.live_note_at(track, pitch, velocity, std::time::Instant::now());
    }

    /// [`Workspace::live_note`] for a key that moved at `at` (a MIDI message's arrival).
    pub(crate) fn live_note_at(
        &mut self,
        track: usize,
        pitch: u8,
        velocity: u8,
        at: std::time::Instant,
    ) {
        self.record_key(track, pitch, velocity, at);
        if let Some(audio) = self.transport.audio_mut() {
            if velocity == 0 {
                audio.engine.note_off_at(track, pitch, at);
            } else {
                audio.engine.note_on_at(track, pitch, velocity, at);
            }
        }
    }

    /// Turns the computer keyboard on or off (M).
    pub(crate) fn toggle_computer_keys(&mut self, cx: &mut Context<'_, Self>) {
        self.keys.enabled = !self.keys.enabled;
        if !self.keys.enabled {
            self.release_computer_keys();
        }
        let message = if self.keys.enabled {
            tr_format!(
                "Computer keyboard on from {note}: \\ to . and Q to P the white keys, S to ; and 2 to 0 the black, − = octave, [ ] velocity. Ctrl+M turns it off.",
                note = pitch_name(self.keys.base)
            )
        } else {
            tr("Computer keyboard off.").to_owned()
        };
        self.notify_user(message, cx);
        cx.notify();
    }

    fn release_computer_keys(&mut self) {
        let held: Vec<_> = self
            .keys
            .held
            .drain()
            .map(|(_, held)| (held.track, held.pitch))
            .collect();
        for (track, pitch) in held {
            self.live_note(track, pitch, 0);
        }
    }

    pub(crate) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if self.tap_key(event, cx) {
            return;
        }
        // A held key's auto-repeat keeps its note, whatever modifier is pressed meanwhile
        // (Ctrl+T while a chord sounds): auto-repeat arrives as a key-up and a key-down, and
        // skipping the key-down here would let the key-up end the note. Repeats of a held
        // note key never reach shortcuts either, so holding T and then Ctrl does not add
        // a track per repeat.
        if let Some(held) = self.keys.held.get_mut(key) {
            cx.stop_propagation();
            held.releasing = None;
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if !self.keys.enabled
            || self.text_edit.is_some()
            || modifiers.control
            || modifiers.alt
            || modifiers.platform
            || self.palette.is_some()
            || self.audio_sheet.is_some()
        {
            return;
        }
        if let Some(offset) = key_offset(key) {
            cx.stop_propagation();
            if event.is_held {
                return;
            }
            let Some(track) = self.selected_track else {
                return;
            };
            let pitch = self.keys.base.saturating_add(offset).min(127);
            self.keys.held.insert(
                key.to_owned(),
                Held {
                    track,
                    pitch,
                    releasing: None,
                },
            );
            self.live_note(track, pitch, self.keys.velocity);
            cx.notify();
            return;
        }
        if event.is_held {
            return;
        }
        match key {
            "-" | "=" => {
                cx.stop_propagation();
                self.keys.base = if key == "-" {
                    self.keys.base.saturating_sub(12)
                } else {
                    (self.keys.base + 12).min(HIGHEST_BASE)
                };
                let base = self.keys.base;
                self.notify_user(
                    tr_format!("Keyboard from {note}", note = pitch_name(base)),
                    cx,
                );
            }
            "[" | "]" => {
                cx.stop_propagation();
                self.keys.velocity = if key == "[" {
                    self.keys.velocity.saturating_sub(VELOCITY_STEP).max(1)
                } else {
                    self.keys.velocity.saturating_add(VELOCITY_STEP).min(127)
                };
                let velocity = self.keys.velocity;
                self.notify_user(tr_format!("Velocity {velocity}", velocity = velocity), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn on_key_up(
        &mut self,
        event: &KeyUpEvent,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = event.keystroke.key.clone();
        let Some(held) = self.keys.held.get_mut(&key) else {
            return;
        };
        self.keys.releases += 1;
        let release = self.keys.releases;
        held.releasing = Some(release);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RELEASE_GRACE).await;
            this.update(cx, |this, cx| {
                if this
                    .keys
                    .held
                    .get(&key)
                    .is_some_and(|held| held.releasing == Some(release))
                    && let Some(held) = this.keys.held.remove(&key)
                {
                    this.live_note(held.track, held.pitch, 0);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Pitches sounding live on the piano roll's track, as a bit set: the computer keyboard's
    /// and the one the pointer holds.
    pub(crate) fn pressed_pitches(&self) -> u128 {
        self.piano_clip()
            .map_or(0, |(track, _)| self.pressed_pitches_on(track))
    }

    /// Pitches sounding live on a track, as a bit set: from the computer keyboard, MIDI
    /// keyboards and the pointer.
    pub(crate) fn pressed_pitches_on(&self, track: usize) -> u128 {
        let mut pressed = self.keys.pressed_on(track) | self.midi.pressed_on(track);
        if let Some((on, pitch)) = self.piano.audition
            && on == track
        {
            pressed |= 1 << pitch;
        }
        pressed
    }

    /// Plays one note of the piano roll's track while the pointer holds it: a key of the
    /// roll's keyboard, or a note being drawn or moved. `None` stops it. Silent during
    /// playback, where the song is what should be heard (the computer keyboard still plays:
    /// that is performing, not editing).
    pub(crate) fn audition(&mut self, pitch: Option<u8>) {
        let track = self.piano_clip().map(|(index, _)| index);
        self.audition_on(track, pitch);
    }

    /// Like [`Self::audition`], on a given track: a drum pad pressed in the device panel.
    pub(crate) fn audition_on(&mut self, track: Option<usize>, pitch: Option<u8>) {
        let next = track.zip(pitch).filter(|_| !self.transport.is_playing());
        if next == self.piano.audition {
            return;
        }
        if let Some((track, pitch)) = self.piano.audition.take() {
            self.live_note(track, pitch, 0);
        }
        if let Some((track, pitch)) = next {
            self.live_note(track, pitch, self.keys.velocity);
            self.piano.audition = Some((track, pitch));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bottom_row_plays_white_keys_and_the_home_row_black_keys() {
        let white: Vec<u8> = ["\\", "z", "x", "c", "v", "b", "n", "m", ",", "."]
            .iter()
            .filter_map(|key| key_offset(key))
            .collect();
        assert_eq!(white, [0, 2, 4, 5, 7, 9, 11, 12, 14, 16]);
        // Each black key on the key above and between its white neighbours (ISO: A sits
        // between < and Z).
        let black: Vec<Option<u8>> = ["a", "s", "d", "f", "g", "h", "j", "k", "l"]
            .iter()
            .map(|key| key_offset(key))
            .collect();
        assert_eq!(
            black,
            [
                Some(1),
                Some(3),
                None,
                Some(6),
                Some(8),
                Some(10),
                None,
                Some(13),
                Some(15)
            ],
            "D and J sit over E–F and B–C, where there is no black key"
        );
        assert_eq!(key_offset("<"), Some(0), "the ISO key left of Z");
        let upper: Vec<u8> = ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"]
            .iter()
            .filter_map(|key| key_offset(key))
            .collect();
        assert_eq!(
            upper,
            [12, 14, 16, 17, 19, 21, 23, 24, 26, 28],
            "an octave up"
        );
        let numbers: Vec<Option<u8>> = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"]
            .iter()
            .map(|key| key_offset(key))
            .collect();
        assert_eq!(
            numbers,
            [
                None,
                Some(13),
                Some(15),
                None,
                Some(18),
                Some(20),
                Some(22),
                None,
                Some(25),
                Some(27)
            ]
        );
        assert_eq!(
            [Some(SPAN), None],
            [key_offset("p"), key_offset("-")],
            "P is the top note; minus is the octave key"
        );
        assert_eq!(key_offset(";"), None);
    }

    #[test]
    fn pitches_are_named_with_middle_c_as_c4() {
        assert_eq!(pitch_name(60), "C4");
        assert_eq!(pitch_name(61), "C#4");
        assert_eq!(pitch_name(0), "C-1");
        assert_eq!(pitch_name(127), "G9");
    }
}
