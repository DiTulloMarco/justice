//! The computer keyboard as a MIDI keyboard (M4), and auditioning notes from the piano roll.
//!
//! Toggled with Ctrl+M. The bottom row plays the white keys from C, the home row above it
//! the black keys between them:
//!
//! ```text
//!    S D   G H J   L ;        C#  D#    F#  G#  A#    C#  D#
//!   \ Z X C V B N M , .      C  D  E  F  G  A  B  C  D  E
//! ```
//!
//! The key left of Z is `\` on some layouts and `<` on others; both play C. Minus and
//! equals move an octave down and up, the brackets change velocity. Notes play the selected
//! track's instrument, whether or not the transport is running.

use crate::app::Workspace;
use gpui::{Context, KeyDownEvent, KeyUpEvent, Window};
use std::collections::HashMap;

/// Highest first note of the keyboard's octave; the lowest is C-1 (MIDI 0).
const HIGHEST_BASE: u8 = 108;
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
    held: HashMap<String, (usize, u8)>,
}

impl Default for ComputerKeys {
    fn default() -> Self {
        Self {
            enabled: false,
            base: 60,
            velocity: 100,
            held: HashMap::new(),
        }
    }
}

/// Semitones above the base for a key, if it plays a note.
#[must_use]
pub(crate) fn key_offset(key: &str) -> Option<u8> {
    Some(match key {
        "\\" | "<" => 0,
        "s" => 1,
        "z" => 2,
        "d" => 3,
        "x" => 4,
        "c" => 5,
        "g" => 6,
        "v" => 7,
        "h" => 8,
        "b" => 9,
        "j" => 10,
        "n" => 11,
        "m" => 12,
        "l" => 13,
        "," => 14,
        ";" => 15,
        "." => 16,
        _ => return None,
    })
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
    fn live_note(&mut self, track: usize, pitch: u8, velocity: u8) {
        if let Some(audio) = self.transport.audio_mut() {
            if velocity == 0 {
                audio.engine.note_off(track, pitch);
            } else {
                audio.engine.note_on(track, pitch, velocity);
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
            format!(
                "Computer keyboard on: \\ Z X C… play from {}, S D G H J the black keys, − = octave, [ ] velocity. Ctrl+M turns it off.",
                pitch_name(self.keys.base)
            )
        } else {
            "Computer keyboard off.".to_owned()
        };
        self.notify_user(message, cx);
        cx.notify();
    }

    fn release_computer_keys(&mut self) {
        let held: Vec<_> = self.keys.held.drain().map(|(_, note)| note).collect();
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
        let modifiers = event.keystroke.modifiers;
        if !self.keys.enabled
            || modifiers.control
            || modifiers.alt
            || modifiers.platform
            || self.palette.is_some()
            || self.audio_sheet.is_some()
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        if let Some(offset) = key_offset(key) {
            cx.stop_propagation();
            if event.is_held || self.keys.held.contains_key(key) {
                return;
            }
            let Some(track) = self.selected_track else {
                return;
            };
            let pitch = self.keys.base.saturating_add(offset).min(127);
            self.keys.held.insert(key.to_owned(), (track, pitch));
            self.live_note(track, pitch, self.keys.velocity);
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
                self.notify_user(format!("Keyboard from {}", pitch_name(base)), cx);
            }
            "[" | "]" => {
                cx.stop_propagation();
                self.keys.velocity = if key == "[" {
                    self.keys.velocity.saturating_sub(VELOCITY_STEP).max(1)
                } else {
                    self.keys.velocity.saturating_add(VELOCITY_STEP).min(127)
                };
                let velocity = self.keys.velocity;
                self.notify_user(format!("Velocity {velocity}"), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn on_key_up(
        &mut self,
        event: &KeyUpEvent,
        _: &mut Window,
        _: &mut Context<'_, Self>,
    ) {
        if let Some((track, pitch)) = self.keys.held.remove(event.keystroke.key.as_str()) {
            self.live_note(track, pitch, 0);
        }
    }

    /// Plays one note of the piano roll's track while the pointer holds it: a key of the
    /// roll's keyboard, or a note being drawn or moved. `None` stops it.
    pub(crate) fn audition(&mut self, pitch: Option<u8>) {
        let track = self.piano_clip().map(|(index, _)| index);
        let next = track.zip(pitch);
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
        let black: Vec<Option<u8>> = ["s", "d", "f", "g", "h", "j", "k", "l", ";"]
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
            "F and K sit over E–F and B–C, where there is no black key"
        );
        assert_eq!(key_offset("<"), Some(0), "the ISO key left of Z");
        assert_eq!(key_offset("a"), None);
    }

    #[test]
    fn pitches_are_named_with_middle_c_as_c4() {
        assert_eq!(pitch_name(60), "C4");
        assert_eq!(pitch_name(61), "C#4");
        assert_eq!(pitch_name(0), "C-1");
        assert_eq!(pitch_name(127), "G9");
    }
}
