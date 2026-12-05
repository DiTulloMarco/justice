//! MIDI events used by the input layer and the engine.

use thiserror::Error;

/// A timestamped MIDI event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiEvent {
    /// Timestamp in audio frames, relative to the stream start.
    pub frame: u64,
    /// Event payload.
    pub kind: MidiEventKind,
}

/// A MIDI channel message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiEventKind {
    /// Note on.
    NoteOn {
        /// MIDI channel, 0..=15.
        channel: u8,
        /// MIDI note, 0..=127.
        note: u8,
        /// Velocity, 1..=127.
        velocity: u8,
    },
    /// Note off.
    NoteOff {
        /// MIDI channel, 0..=15.
        channel: u8,
        /// MIDI note, 0..=127.
        note: u8,
        /// Release velocity, 0..=127.
        velocity: u8,
    },
    /// Control change.
    ControlChange {
        /// MIDI channel, 0..=15.
        channel: u8,
        /// Controller number, 0..=127.
        controller: u8,
        /// Controller value, 0..=127.
        value: u8,
    },
    /// Pitch bend, -8192..=8191 with 0 at center.
    PitchBend {
        /// MIDI channel, 0..=15.
        channel: u8,
        /// Bend value.
        value: i16,
    },
}

impl MidiEvent {
    /// Validates the event and its channel/note ranges.
    pub fn validate(&self) -> Result<(), MidiError> {
        match self.kind {
            MidiEventKind::NoteOn {
                channel,
                note,
                velocity,
            } => {
                validate_channel(channel)?;
                validate_data(note)?;
                if velocity == 0 || velocity > 127 {
                    return Err(MidiError::DataOutOfRange(velocity));
                }
            }
            MidiEventKind::NoteOff {
                channel,
                note,
                velocity,
            } => {
                validate_channel(channel)?;
                validate_data(note)?;
                validate_data(velocity)?;
            }
            MidiEventKind::ControlChange {
                channel,
                controller,
                value,
            } => {
                validate_channel(channel)?;
                validate_data(controller)?;
                validate_data(value)?;
            }
            MidiEventKind::PitchBend { channel, value } => {
                validate_channel(channel)?;
                if !(-8_192..=8_191).contains(&value) {
                    return Err(MidiError::PitchBendOutOfRange(value));
                }
            }
        }
        Ok(())
    }
}

fn validate_channel(channel: u8) -> Result<(), MidiError> {
    if channel > 15 {
        Err(MidiError::ChannelOutOfRange(channel))
    } else {
        Ok(())
    }
}

fn validate_data(value: u8) -> Result<(), MidiError> {
    if value > 127 {
        Err(MidiError::DataOutOfRange(value))
    } else {
        Ok(())
    }
}

/// Errors produced by MIDI validation.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MidiError {
    /// Channel is outside 0..=15.
    #[error("MIDI channel {0} is outside 0..=15")]
    ChannelOutOfRange(u8),
    /// A data byte is outside 0..=127.
    #[error("MIDI data byte {0} is outside 0..=127")]
    DataOutOfRange(u8),
    /// Pitch bend is outside -8192..=8191.
    #[error("pitch bend {0} is outside -8192..=8191")]
    PitchBendOutOfRange(i16),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_events_pass() {
        let events = [
            MidiEvent {
                frame: 0,
                kind: MidiEventKind::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100,
                },
            },
            MidiEvent {
                frame: 10,
                kind: MidiEventKind::NoteOff {
                    channel: 15,
                    note: 127,
                    velocity: 0,
                },
            },
            MidiEvent {
                frame: 20,
                kind: MidiEventKind::ControlChange {
                    channel: 1,
                    controller: 7,
                    value: 127,
                },
            },
            MidiEvent {
                frame: 30,
                kind: MidiEventKind::PitchBend {
                    channel: 2,
                    value: -8_192,
                },
            },
        ];
        for event in events {
            event.validate().expect("valid event");
        }
    }

    #[test]
    fn invalid_events_are_rejected() {
        let event = MidiEvent {
            frame: 0,
            kind: MidiEventKind::NoteOn {
                channel: 16,
                note: 60,
                velocity: 100,
            },
        };
        assert_eq!(event.validate(), Err(MidiError::ChannelOutOfRange(16)));

        let event = MidiEvent {
            frame: 0,
            kind: MidiEventKind::NoteOn {
                channel: 0,
                note: 60,
                velocity: 0,
            },
        };
        assert_eq!(event.validate(), Err(MidiError::DataOutOfRange(0)));

        let event = MidiEvent {
            frame: 0,
            kind: MidiEventKind::PitchBend {
                channel: 0,
                value: 9_000,
            },
        };
        assert_eq!(event.validate(), Err(MidiError::PitchBendOutOfRange(9_000)));
    }
}
