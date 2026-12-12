//! Third-party plugins, as the engine sees them: something that turns note events and a
//! stereo block into a stereo block.
//!
//! The engine knows no plugin format. A host (`justice-plugins`) builds a
//! [`PluginProcessor`] for each plugin device off the audio thread and hands it over in a
//! [`PluginSlot`]; the engine finds slots by [`DeviceKey`] when a project is swapped in. A slot
//! outlives program swaps, so a plugin keeps its voices and tails through edits.

use justice_core::{EffectId, NoteId, TrackId};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// A note event for a plugin, at a frame inside the block being processed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginEvent {
    /// A key goes down.
    NoteOn {
        /// Frame in the block.
        frame: u32,
        /// MIDI pitch.
        pitch: u8,
        /// MIDI velocity, 1..=127.
        velocity: u8,
    },
    /// A key comes up.
    NoteOff {
        /// Frame in the block.
        frame: u32,
        /// MIDI pitch.
        pitch: u8,
    },
    /// Every sounding note stops at once (transport jumps, stopping, a new program).
    AllNotesOff,
}

/// A running plugin, driven from the audio thread.
pub trait PluginProcessor: Send {
    /// Processes a block in place: `io` holds the input on entry (silence for an
    /// instrument) and the output on return. Blocks are at most
    /// [`crate::INTERNAL_BLOCK_FRAMES`] frames.
    fn process(&mut self, events: &[PluginEvent], io: [&mut [f32]; 2]);

    /// Stops the plugin for good, from the host's side with the slot locked: it is silent
    /// from then on.
    fn retire(&mut self) {}
}

/// Which device a plugin is: a track's instrument (`None`) or one of its effects.
pub type DeviceKey = (TrackId, Option<EffectId>);

/// A plugin shared between its host (on the UI thread) and the engine.
///
/// The audio thread only ever `try_lock`s it: when the host holds the lock (while
/// starting or retiring the plugin), the block is silent instead of waiting.
#[derive(Clone)]
pub struct PluginSlot(Arc<Mutex<Box<dyn PluginProcessor>>>, Arc<AtomicU32>);

impl PluginSlot {
    /// Wraps a processor.
    #[must_use]
    pub fn new(processor: Box<dyn PluginProcessor>) -> Self {
        Self(Arc::new(Mutex::new(processor)), Arc::new(AtomicU32::new(0)))
    }

    /// How many frames late the plugin's output is, as its host last read it. The engine
    /// delays the other tracks to match.
    #[must_use]
    pub fn latency(&self) -> u32 {
        self.1.load(Ordering::Relaxed)
    }

    /// Records the plugin's latency (its host, when the plugin reports one or a new one).
    pub fn set_latency(&self, frames: u32) {
        self.1.store(frames, Ordering::Relaxed);
    }

    /// A slot that outputs silence: for a plugin that is not installed.
    #[must_use]
    pub fn silent() -> Self {
        Self::new(Box::new(Silent))
    }

    /// Identity, to tell whether two programs share a plugin.
    #[must_use]
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0).cast::<u8>() as usize
    }

    /// Whether the engine still holds this slot (any copy besides the caller's).
    #[must_use]
    pub fn is_shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    /// Runs the plugin over a block; silence if it is busy or has panicked.
    pub fn process(&self, events: &[PluginEvent], io: [&mut [f32]; 2]) {
        match self.0.try_lock() {
            Ok(mut processor) => processor.process(events, io),
            Err(_) => {
                for channel in io {
                    channel.fill(0.0);
                }
            }
        }
    }

    /// Locks the processor from the host's side (blocking).
    pub fn with<R>(&self, f: impl FnOnce(&mut dyn PluginProcessor) -> R) -> Option<R> {
        self.0
            .lock()
            .ok()
            .map(|mut processor| f(processor.as_mut()))
    }
}

impl fmt::Debug for PluginSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PluginSlot({:#x})", self.id())
    }
}

/// Every plugin of a project, by device.
pub type PluginSlots = HashMap<DeviceKey, PluginSlot>;

struct Silent;

impl PluginProcessor for Silent {
    fn process(&mut self, _events: &[PluginEvent], io: [&mut [f32]; 2]) {
        for channel in io {
            channel.fill(0.0);
        }
    }
}

/// Most notes held at once; more are dropped.
const MAX_HELD: usize = 256;
/// Most events queued between two blocks; more are dropped.
const MAX_EVENTS: usize = 1_024;

/// A plugin as a track's instrument: the engine's note calls, queued as events for the
/// next block.
#[derive(Clone, Debug)]
pub struct PluginInstrument {
    slot: PluginSlot,
    events: Vec<PluginEvent>,
    held: Vec<(NoteId, u8)>,
}

impl PluginInstrument {
    /// Plays the plugin in `slot` (allocates: call off the audio thread).
    #[must_use]
    pub fn new(slot: PluginSlot) -> Self {
        Self {
            slot,
            events: Vec::with_capacity(MAX_EVENTS),
            held: Vec::with_capacity(MAX_HELD),
        }
    }

    /// The slot played.
    #[must_use]
    pub fn slot(&self) -> &PluginSlot {
        &self.slot
    }

    fn push(&mut self, event: PluginEvent) {
        if self.events.len() < MAX_EVENTS {
            self.events.push(event);
        }
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        if self.held.len() < MAX_HELD {
            self.held.push((note_id, pitch));
        }
        self.push(PluginEvent::NoteOn {
            frame: 0,
            pitch,
            velocity: velocity.clamp(1, 127),
        });
    }

    /// Releases a note.
    pub fn note_off(&mut self, note_id: NoteId) {
        if let Some(index) = self.held.iter().position(|(id, _)| *id == note_id) {
            let (_, pitch) = self.held.swap_remove(index);
            // Another note on the same key keeps it down.
            if !self.held.iter().any(|(_, other)| *other == pitch) {
                self.push(PluginEvent::NoteOff { frame: 0, pitch });
            }
        }
    }

    /// Whether a note is held.
    #[must_use]
    pub fn is_held(&self, note_id: NoteId) -> bool {
        self.held.iter().any(|(id, _)| *id == note_id)
    }

    /// Releases every held note except those `keep` accepts.
    pub fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        let mut index = 0;
        while index < self.held.len() {
            let (id, pitch) = self.held[index];
            if keep(id, pitch) {
                index += 1;
            } else {
                self.note_off(id);
            }
        }
    }

    /// Releases every note.
    pub fn all_notes_off(&mut self) {
        while let Some(&(id, _)) = self.held.last() {
            self.note_off(id);
        }
    }

    /// Notes held.
    #[must_use]
    pub fn held_count(&self) -> usize {
        self.held.len()
    }

    /// Renders a block into `left` and `right` (overwriting them) and sends the queued
    /// events with it.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.fill(0.0);
        right.fill(0.0);
        self.slot.process(&self.events, [left, right]);
        self.events.clear();
    }

    /// Silences everything.
    pub fn reset(&mut self) {
        self.held.clear();
        self.events.clear();
        self.push(PluginEvent::AllNotesOff);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A test plugin: a sine per held key, amplitude `velocity / 127 * 0.2`, plus the input
    /// scaled by `through` (0 for an instrument).
    pub(crate) struct SinePlugin {
        pub(crate) sample_rate: f32,
        pub(crate) through: f32,
        keys: Vec<(u8, f32, f32)>,
    }

    impl SinePlugin {
        pub(crate) fn new(sample_rate: f32, through: f32) -> Self {
            Self {
                sample_rate,
                through,
                keys: Vec::with_capacity(32),
            }
        }
    }

    impl PluginProcessor for SinePlugin {
        fn process(&mut self, events: &[PluginEvent], io: [&mut [f32]; 2]) {
            for event in events {
                match *event {
                    PluginEvent::NoteOn {
                        pitch, velocity, ..
                    } => self
                        .keys
                        .push((pitch, 0.0, f32::from(velocity) / 127.0 * 0.2)),
                    PluginEvent::NoteOff { pitch, .. } => self.keys.retain(|k| k.0 != pitch),
                    PluginEvent::AllNotesOff => self.keys.clear(),
                }
            }
            let [left, right] = io;
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let mut sum = 0.0;
                for (pitch, phase, level) in &mut self.keys {
                    let hz = 440.0 * 2.0_f32.powf((f32::from(*pitch) - 69.0) / 12.0);
                    sum += phase.sin() * *level;
                    *phase = (*phase + std::f32::consts::TAU * hz / self.sample_rate)
                        % std::f32::consts::TAU;
                }
                *l = *l * self.through + sum;
                *r = *r * self.through + sum;
            }
        }
    }

    #[test]
    fn a_busy_slot_is_silent_and_a_free_one_plays() {
        let slot = PluginSlot::new(Box::new(SinePlugin::new(48_000.0, 0.0)));
        let mut instrument = PluginInstrument::new(slot.clone());
        instrument.note_on(NoteId::new(1), 69, 127);
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 64]);
        instrument.render(&mut l, &mut r);
        assert!(l.iter().any(|s| s.abs() > 0.01));

        let guard = slot.0.lock().expect("lock");
        let (mut l, mut r) = (vec![1.0; 64], vec![1.0; 64]);
        slot.process(&[], [&mut l, &mut r]);
        assert!(l.iter().chain(&r).all(|s| *s == 0.0));
        drop(guard);
    }

    #[test]
    fn a_key_held_twice_is_released_by_its_last_note() {
        let mut instrument = PluginInstrument::new(PluginSlot::silent());
        instrument.note_on(NoteId::new(1), 60, 100);
        instrument.note_on(NoteId::new(2), 60, 100);
        instrument.note_off(NoteId::new(1));
        assert!(!instrument.events.contains(&PluginEvent::NoteOff {
            frame: 0,
            pitch: 60
        }));
        instrument.note_off(NoteId::new(2));
        assert!(instrument.events.contains(&PluginEvent::NoteOff {
            frame: 0,
            pitch: 60
        }));
        assert_eq!(instrument.held_count(), 0);
    }
}
