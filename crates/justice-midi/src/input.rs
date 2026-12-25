//! MIDI input abstraction.
//!
//! The concrete `midir` backend will be added with the MIDI editing milestone. The abstraction
//! exists now so the UI and the engine do not depend on a platform MIDI API.

use justice_i18n::tr_format;
use thiserror::Error;

/// Information about a MIDI input device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiDeviceInfo {
    /// Stable identifier.
    pub id: String,
    /// Human-readable name.
    pub name: String,
}

/// Errors produced by a MIDI input backend.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MidiInputError {
    /// The backend is unavailable.
    #[error("{}", tr_format!("MIDI backend unavailable: {error}", error = .0))]
    Unavailable(String),
    /// The device could not be opened.
    #[error("{}", tr_format!("could not open MIDI device {device}: {reason}", device = device, reason = reason))]
    OpenFailed {
        /// Device identifier.
        device: String,
        /// Reason reported by the backend.
        reason: String,
    },
}

/// A MIDI input backend.
pub trait MidiInput {
    /// Lists available input devices.
    fn devices(&self) -> Result<Vec<MidiDeviceInfo>, MidiInputError>;

    /// Opens a device and delivers timestamped events to the callback.
    fn open<F>(&mut self, device: &str, callback: F) -> Result<(), MidiInputError>
    where
        F: FnMut(super::MidiEvent) + Send + 'static;
}

/// A MIDI input with no devices, used in tests and headless builds.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullMidiInput;

impl MidiInput for NullMidiInput {
    fn devices(&self) -> Result<Vec<MidiDeviceInfo>, MidiInputError> {
        Ok(Vec::new())
    }

    fn open<F>(&mut self, device: &str, _callback: F) -> Result<(), MidiInputError>
    where
        F: FnMut(super::MidiEvent) + Send + 'static,
    {
        Err(MidiInputError::Unavailable(format!(
            "no MIDI backend configured (requested {device})"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_input_has_no_devices() {
        let input = NullMidiInput;
        assert!(input.devices().expect("devices").is_empty());
    }
}
