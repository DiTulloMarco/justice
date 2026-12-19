//! Third-party plugins, as the engine sees them: something that turns note events and a
//! stereo block into a stereo block.
//!
//! The engine knows no plugin format. A host (`justice-plugins`) builds a
//! [`PluginProcessor`] for each plugin device off the audio thread and hands it over in a
//! [`PluginSlot`]; the engine finds slots by [`DeviceKey`] when a project is swapped in. A slot
//! outlives program swaps, so a plugin keeps its voices and tails through edits.

use crate::INTERNAL_BLOCK_FRAMES;
use justice_core::{EffectId, NoteId, TrackId};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// A note or parameter event for a plugin, at a frame inside the block being processed.
#[derive(Clone, Copy, Debug, PartialEq)]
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
    /// A parameter changes (automation).
    Param {
        /// Frame in the block.
        frame: u32,
        /// The plugin's id for the parameter.
        id: u32,
        /// The new value, normalized (0..=1); the host scales it to the parameter's range.
        value: f64,
    },
}

/// What [`PluginProcessor::start`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The block is on its way: collect it with `finish`.
    Started,
    /// The plugin is still on an earlier, late block: this one is silent, and its events
    /// were not taken (send them again with the next).
    Busy,
    /// The processor runs blocks only whole, with `process`.
    Unsupported,
}

/// A running plugin, driven from the audio thread.
pub trait PluginProcessor: Send {
    /// Processes a block in place: `io` holds the input on entry (silence for an
    /// instrument) and the output on return. Blocks are at most
    /// [`crate::INTERNAL_BLOCK_FRAMES`] frames.
    fn process(&mut self, events: &[PluginEvent], io: [&mut [f32]; 2]);

    /// Starts an instrument's block of `frames` frames without waiting for it, so several
    /// plugins work at once; [`PluginProcessor::finish`] collects it after
    /// [`Start::Started`].
    fn start(&mut self, _events: &[PluginEvent], _frames: usize) -> Start {
        Start::Unsupported
    }

    /// The output of the block [`PluginProcessor::start`] began, waiting for it.
    fn finish(&mut self, io: [&mut [f32]; 2]) {
        for channel in io {
            channel.fill(0.0);
        }
    }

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

    /// Starts an instrument's block (see [`PluginProcessor::start`]). Busy too when the
    /// host holds the plugin.
    pub fn start(&self, events: &[PluginEvent], frames: usize) -> Start {
        match self.0.try_lock() {
            Ok(mut processor) => processor.start(events, frames),
            Err(_) => Start::Busy,
        }
    }

    /// Collects the block [`PluginSlot::start`] began; silence if the plugin is busy.
    pub fn finish(&self, io: [&mut [f32]; 2]) {
        match self.0.try_lock() {
            Ok(mut processor) => processor.finish(io),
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
///
/// The plugin runs one whole engine block ([`INTERNAL_BLOCK_FRAMES`]) at a time, one block
/// behind: the notes of a block, each at its frame in it, play in the next one. So it is
/// asked once a block however many notes split the block (each note of any track splits
/// it), every plugin instrument of the mix can run at once ([`PluginInstrument::prepare`]),
/// and every note is exactly one block late, which the delay compensation makes up
/// ([`INSTRUMENT_LATENCY`]).
#[derive(Clone, Debug)]
pub struct PluginInstrument {
    slot: PluginSlot,
    /// Notes for the next block.
    events: Vec<PluginEvent>,
    /// The notes the current block plays.
    sending: Vec<PluginEvent>,
    held: Vec<(NoteId, u8)>,
    /// The current block's notes were taken ([`PluginInstrument::prepare`]).
    prepared: bool,
    /// Frames of the current block played so far.
    cursor: usize,
    /// The current block's output.
    out: Box<[[f32; INTERNAL_BLOCK_FRAMES]; 2]>,
    /// What starting the current block did.
    started: Start,
}

/// How late a plugin instrument plays, on top of the plugin's own latency.
pub const INSTRUMENT_LATENCY: u32 = INTERNAL_BLOCK_FRAMES as u32;

impl PluginInstrument {
    /// Plays the plugin in `slot` (allocates: call off the audio thread).
    #[must_use]
    pub fn new(slot: PluginSlot) -> Self {
        Self {
            slot,
            events: Vec::with_capacity(MAX_EVENTS),
            sending: Vec::with_capacity(MAX_EVENTS),
            held: Vec::with_capacity(MAX_HELD),
            prepared: false,
            cursor: 0,
            out: Box::new([[0.0; INTERNAL_BLOCK_FRAMES]; 2]),
            started: Start::Unsupported,
        }
    }

    /// The slot played.
    #[must_use]
    pub fn slot(&self) -> &PluginSlot {
        &self.slot
    }

    fn push(&mut self, event: PluginEvent) {
        // Between two blocks: the coming block takes the notes queued so far first, so
        // this one plays in the block after it, like every note queued during a block.
        self.prepare();
        if self.events.len() < MAX_EVENTS {
            self.events.push(event);
        }
    }

    /// Where in the next block a note queued now plays.
    fn frame(&self) -> u32 {
        self.cursor as u32
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        if self.held.len() < MAX_HELD {
            self.held.push((note_id, pitch));
        }
        self.push(PluginEvent::NoteOn {
            frame: self.frame(),
            pitch,
            velocity: velocity.clamp(1, 127),
        });
    }

    /// Sets a parameter (normalized), at the frame a note queued now would play.
    pub fn param(&mut self, id: u32, value: f64) {
        let frame = self.frame();
        self.push(PluginEvent::Param { frame, id, value });
    }

    /// Releases a note.
    pub fn note_off(&mut self, note_id: NoteId) {
        if let Some(index) = self.held.iter().position(|(id, _)| *id == note_id) {
            let (_, pitch) = self.held.swap_remove(index);
            // Another note on the same key keeps it down.
            if !self.held.iter().any(|(_, other)| *other == pitch) {
                let frame = self.frame();
                self.push(PluginEvent::NoteOff { frame, pitch });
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

    /// At the start of a block, sends the plugin the notes of the last one without
    /// waiting for its answer, so it works while the rest of the block is rendered.
    /// Called again by the first note queued in a block, and by the first render.
    pub fn prepare(&mut self) {
        if self.cursor == 0 && !self.prepared {
            self.prepared = true;
            std::mem::swap(&mut self.events, &mut self.sending);
            self.events.clear();
            self.started = self.slot.start(&self.sending, INTERNAL_BLOCK_FRAMES);
            if self.started == Start::Busy {
                // Nothing was sent: these notes go with the next block instead of being
                // lost (a lost note-on is a note never heard, a lost note-off one that
                // never stops).
                // They play at the start of it, so the plugin still gets them in order.
                let queued = self.events.len();
                // Never past the room the queue was built with (no allocating here).
                let room = MAX_EVENTS.saturating_sub(queued);
                self.events
                    .extend(self.sending.drain(..).take(room).map(|event| match event {
                        PluginEvent::NoteOn {
                            pitch, velocity, ..
                        } => PluginEvent::NoteOn {
                            frame: 0,
                            pitch,
                            velocity,
                        },
                        PluginEvent::NoteOff { pitch, .. } => {
                            PluginEvent::NoteOff { frame: 0, pitch }
                        }
                        PluginEvent::AllNotesOff => PluginEvent::AllNotesOff,
                        PluginEvent::Param { id, value, .. } => PluginEvent::Param {
                            frame: 0,
                            id,
                            value,
                        },
                    }));
                self.sending.clear();
                self.events.rotate_left(queued);
            }
        }
    }

    /// Writes the next `left.len()` frames (overwriting both buffers).
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let mut done = 0;
        let frames = left.len().min(right.len());
        while done < frames {
            if self.cursor == 0 {
                self.prepare();
                let [out_l, out_r] = &mut *self.out;
                match std::mem::replace(&mut self.started, Start::Unsupported) {
                    Start::Started => self.slot.finish([&mut out_l[..], &mut out_r[..]]),
                    Start::Busy => {
                        out_l.fill(0.0);
                        out_r.fill(0.0);
                    }
                    Start::Unsupported => {
                        out_l.fill(0.0);
                        out_r.fill(0.0);
                        self.slot
                            .process(&self.sending, [&mut out_l[..], &mut out_r[..]]);
                    }
                }
                self.sending.clear();
            }
            let take = (frames - done).min(INTERNAL_BLOCK_FRAMES - self.cursor);
            let range = self.cursor..self.cursor + take;
            left[done..done + take].copy_from_slice(&self.out[0][range.clone()]);
            right[done..done + take].copy_from_slice(&self.out[1][range]);
            done += take;
            self.cursor = (self.cursor + take) % INTERNAL_BLOCK_FRAMES;
            if self.cursor == 0 {
                self.prepared = false;
            }
        }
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
                    PluginEvent::Param { .. } => {}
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
        // The note plays a block later.
        let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
        instrument.render(&mut l, &mut r);
        assert!(l[..64].iter().all(|s| *s == 0.0));
        assert!(l[64..].iter().any(|s| s.abs() > 0.01));

        let guard = slot.0.lock().expect("lock");
        let (mut l, mut r) = (vec![1.0; 64], vec![1.0; 64]);
        slot.process(&[], [&mut l, &mut r]);
        assert!(l.iter().chain(&r).all(|s| *s == 0.0));
        drop(guard);
    }

    #[test]
    fn a_note_sent_while_the_plugin_is_busy_plays_once_it_is_free() {
        let slot = PluginSlot::new(Box::new(SinePlugin::new(48_000.0, 0.0)));
        let mut instrument = PluginInstrument::new(slot.clone());
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 64]);
        instrument.render(&mut l, &mut r);
        instrument.note_on(NoteId::new(1), 69, 127);
        // The host holds the plugin for the next blocks: they are silent, the note waits.
        let guard = slot.0.lock().expect("lock");
        for _ in 0..3 {
            instrument.render(&mut l, &mut r);
            assert!(l.iter().all(|s| *s == 0.0));
        }
        drop(guard);
        instrument.render(&mut l, &mut r);
        assert!(l.iter().any(|s| s.abs() > 0.01), "the note was kept");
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
        // Queued between blocks: they play at the start of the block after the next.
        assert!(instrument.sending.is_empty());
        assert_eq!(instrument.held_count(), 0);
    }
}
