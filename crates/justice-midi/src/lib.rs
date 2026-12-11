//! MIDI input, device discovery and MIDI Learn.

pub mod event;
pub mod input;
pub mod live;

pub use event::{MidiError, MidiEvent, MidiEventKind};
pub use input::{MidiDeviceInfo, MidiInput, MidiInputError, NullMidiInput};
pub use live::{LiveMidi, MidiMessage, sources};
