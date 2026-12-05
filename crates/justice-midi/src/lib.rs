//! MIDI input, device discovery and MIDI Learn.

pub mod event;
pub mod input;

pub use event::{MidiError, MidiEvent, MidiEventKind};
pub use input::{MidiDeviceInfo, MidiInput, MidiInputError, NullMidiInput};
