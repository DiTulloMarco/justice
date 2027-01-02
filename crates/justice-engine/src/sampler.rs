//! The sampler: one sample, played at the pitch of each note.
//!
//! The note set as root plays the sample as recorded; each semitone above or below plays it
//! faster or slower. A note sounds until the sample ends or the note is released, with the
//! attack and release fades the settings give. Voices are allocated up front.
//!
//! Only notes in the key range play. In slice mode the keys from C4 up each play one slice
//! instead, at its own pitch (with the fine tuning), from its marker to the next: it fades
//! out over 2 ms just before the next marker, so it never plays into the next slice.

use crate::sample::SampleBuffer;
use justice_core::{MAX_SLICES, NoteId, SamplerSettings};
use justice_dsp::math::db_to_linear;
use std::sync::Arc;

/// Notes the sampler plays at once.
const VOICES: usize = 16;

/// The fade at the end of a slice, in seconds.
const SLICE_FADE: f32 = 0.002;

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    note_id: Option<NoteId>,
    pitch: u8,
    active: bool,
    released: bool,
    /// Read position in the sample, in frames.
    position: f64,
    rate: f64,
    /// The rate without the pitch wheel.
    straight: f64,
    gain: f32,
    /// Fade level, 0..=1.
    level: f32,
    age: u64,
    /// A slice's end, in frames of the sample: the voice fades out just before it.
    stop: Option<f64>,
}

/// A sampler with a fixed voice pool.
#[derive(Clone, Debug)]
pub struct Sampler {
    voices: Vec<Voice>,
    sample: Option<Arc<SampleBuffer>>,
    root: u8,
    tune: f32,
    gain: justice_dsp::smooth::Smoothed,
    attack_step: f32,
    release_step: f32,
    sample_rate: f32,
    /// What the pitch wheel multiplies every rate by.
    bend: f64,
    next_age: u64,
    /// Where notes start and stop, as fractions of the sample's length.
    start: f32,
    end: f32,
    /// The notes that play the sample (not in slice mode).
    keys: (u8, u8),
    /// Slice mode, and the slices' starts (the first `slice_count`).
    slice: bool,
    /// The key the first slice plays on.
    slice_key: u8,
    /// Boxed (built in `new`, off the audio thread), so the instrument stays small.
    slices: Box<[f32; MAX_SLICES]>,
    slice_count: usize,
}

impl Sampler {
    /// Builds a sampler; `sample` is its loaded file (`None`: silent until it loads).
    #[must_use]
    pub fn new(
        sample_rate: f32,
        settings: &SamplerSettings,
        sample: Option<Arc<SampleBuffer>>,
    ) -> Self {
        // Built here, off the audio thread.
        justice_dsp::interpolate::prepare();
        let mut sampler = Self {
            voices: vec![Voice::default(); VOICES],
            sample: None,
            root: 60,
            tune: 0.0,
            gain: {
                let mut gain = justice_dsp::smooth::Smoothed::new(sample_rate);
                gain.set(1.0);
                gain
            },
            attack_step: 1.0,
            release_step: 1.0,
            sample_rate,
            bend: 1.0,
            next_age: 1,
            start: 0.0,
            end: 1.0,
            keys: (0, 127),
            slice: false,
            slice_key: 0,
            slices: Box::new([0.0; MAX_SLICES]),
            slice_count: 0,
        };
        sampler.set_settings(settings, sample);
        sampler
    }

    /// Takes new settings without allocating. A new sample silences the voices.
    pub fn set_settings(&mut self, settings: &SamplerSettings, sample: Option<Arc<SampleBuffer>>) {
        let same = match (&self.sample, &sample) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.sample = sample;
            self.reset();
        }
        self.root = settings.root;
        self.tune = settings.tune;
        self.start = settings.start.clamp(0.0, 1.0);
        self.end = settings.end.clamp(self.start, 1.0);
        self.keys = (settings.low_key, settings.high_key.max(settings.low_key));
        self.slice = settings.slice;
        self.slice_key = settings.first_slice_key();
        self.slice_count = settings.slices.len().min(MAX_SLICES);
        self.slices[..self.slice_count].copy_from_slice(&settings.slices[..self.slice_count]);
        self.gain.set(db_to_linear(settings.gain_db));
        let step = |ms: f32| {
            let frames = ms / 1_000.0 * self.sample_rate;
            if frames < 1.0 { 1.0 } else { 1.0 / frames }
        };
        self.attack_step = step(settings.attack_ms);
        // At least a couple of milliseconds, so a release never clicks.
        self.release_step = step(settings.release_ms.max(2.0));
    }

    /// Bends every voice, sounding or to come, by `semitones`.
    pub(crate) fn set_bend(&mut self, semitones: f32) {
        self.bend = f64::from(2.0_f32.powf(semitones / 12.0));
        for voice in &mut self.voices {
            voice.rate = voice.straight * self.bend;
        }
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        let length = self.sample.as_deref().map_or(0, SampleBuffer::len);
        // Where the note plays from, its pitch in semitones from the sample's, and where a
        // slice ends.
        let (from, semitones, stop) = if self.slice {
            let Some(slice) = pitch
                .checked_sub(self.slice_key)
                .map(usize::from)
                .filter(|&slice| slice < self.slice_count)
            else {
                return;
            };
            let next = self
                .slices
                .get(slice + 1)
                .filter(|_| slice + 1 < self.slice_count)
                .copied()
                .unwrap_or(self.end);
            let stop = f64::from(next.max(self.slices[slice])) * length as f64;
            (self.slices[slice], self.tune, Some(stop))
        } else {
            if pitch < self.keys.0 || pitch > self.keys.1 {
                return;
            }
            let semitones = f32::from(pitch) - f32::from(self.root) + self.tune;
            (self.start, semitones, None)
        };
        let index = self
            .voices
            .iter()
            .position(|voice| !voice.active)
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, voice)| voice.age)
                    .map_or(0, |(index, _)| index)
            });
        let start = (f64::from(from) * length as f64).floor();
        let straight = f64::from(2.0_f32.powf(semitones / 12.0));
        self.voices[index] = Voice {
            note_id: Some(note_id),
            pitch,
            active: true,
            released: false,
            position: start,
            rate: straight * self.bend,
            straight,
            gain: (f32::from(velocity.min(127)) / 127.0).powf(1.5),
            level: if self.attack_step >= 1.0 { 1.0 } else { 0.0 },
            age: self.next_age,
            stop,
        };
        self.next_age += 1;
    }

    /// Releases a note: it fades out over the release time.
    pub fn note_off(&mut self, note_id: NoteId) {
        for voice in &mut self.voices {
            if voice.active && voice.note_id == Some(note_id) {
                voice.released = true;
            }
        }
    }

    /// Whether a note is still held.
    #[must_use]
    pub fn is_held(&self, note_id: NoteId) -> bool {
        self.voices
            .iter()
            .any(|voice| voice.active && !voice.released && voice.note_id == Some(note_id))
    }

    /// Releases every held note except those `keep` accepts.
    pub fn release_unless(&mut self, keep: impl Fn(NoteId, u8) -> bool) {
        for voice in &mut self.voices {
            if voice.active && !voice.note_id.is_some_and(|id| keep(id, voice.pitch)) {
                voice.released = true;
            }
        }
    }

    /// Releases every note.
    pub fn all_notes_off(&mut self) {
        for voice in &mut self.voices {
            voice.released = true;
        }
    }

    /// Number of notes sounding.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|voice| voice.active).count()
    }

    /// Adds the output to a mono buffer (a stereo sample's channels averaged). The buffer is
    /// not cleared.
    pub fn render_add(&mut self, output: &mut [f32]) {
        self.render_with(output.len(), |index, left, right| {
            output[index] += 0.5 * (left + right);
        });
    }

    /// Adds the output to a stereo pair: a stereo sample keeps its two channels, a mono one
    /// plays on both. The buffers are not cleared.
    pub fn render_stereo_add(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.render_with(left.len().min(right.len()), |index, l, r| {
            left[index] += l;
            right[index] += r;
        });
    }

    /// Runs the voices for `frames` frames, handing each voice's frame to `emit`.
    fn render_with(&mut self, frames: usize, mut emit: impl FnMut(usize, f32, f32)) {
        // The level glides across the block when turned (one ramp, shared by the voices).
        let from = self.gain.value();
        for _ in 0..frames {
            self.gain.tick();
        }
        let ramp = (self.gain.value() - from) / frames.max(1) as f32;
        let Some(sample) = self.sample.as_deref() else {
            return;
        };
        let last = sample.len().saturating_sub(1);
        // The end point: there a voice is released, so it fades out instead of clicking.
        let end = (f64::from(self.end) * sample.len() as f64) as usize;
        let fade = f64::from(SLICE_FADE * self.sample_rate);
        for voice in &mut self.voices {
            if !voice.active {
                continue;
            }
            for index in 0..frames {
                let base = voice.position as usize;
                if base >= last {
                    voice.active = false;
                    break;
                }
                // A slice fades out just before the next one; a whole sample is released at
                // its end point.
                let cut = if let Some(stop) = voice.stop {
                    let left = (stop - voice.position) / (fade * voice.rate).max(1.0);
                    if left <= 0.0 {
                        voice.active = false;
                        break;
                    }
                    left.min(1.0) as f32
                } else {
                    if base >= end {
                        voice.released = true;
                    }
                    1.0
                };
                if voice.released {
                    voice.level -= self.release_step;
                    if voice.level <= 0.0 {
                        voice.active = false;
                        break;
                    }
                } else if voice.level < 1.0 {
                    voice.level = (voice.level + self.attack_step).min(1.0);
                }
                // Band-limited: no dullness or aliasing far from the sample's own pitch.
                let right = sample.is_stereo().then_some(sample.right.as_slice());
                let (left, right) = justice_dsp::interpolate::frame(
                    &sample.left,
                    right,
                    voice.position,
                    voice.rate,
                );
                let gain = voice.gain * voice.level * cut * (from + ramp * (index + 1) as f32);
                emit(index, left * gain, right * gain);
                voice.position += voice.rate;
            }
        }
    }

    /// Where the newest sounding note is in the sample, as a fraction of its length.
    #[must_use]
    pub fn playhead(&self) -> Option<f32> {
        let length = self.sample.as_deref()?.len();
        self.voices
            .iter()
            .filter(|voice| voice.active)
            .max_by_key(|voice| voice.age)
            .map(|voice| (voice.position / length.max(1) as f64).min(1.0) as f32)
    }

    /// Silences every voice.
    pub fn reset(&mut self) {
        for voice in &mut self.voices {
            voice.active = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::FIRST_SLICE_KEY;

    fn ramp() -> Arc<SampleBuffer> {
        Arc::new(SampleBuffer::mono(
            (0..1_000).map(|i| i as f32 / 1_000.0).collect(),
        ))
    }

    #[test]
    fn a_stereo_sample_keeps_its_channels() {
        let settings = SamplerSettings::new("x.wav");
        let sample = SampleBuffer::stereo(vec![0.5; 400], vec![-0.25; 400]);
        let mut sampler = Sampler::new(48_000.0, &settings, Some(Arc::new(sample)));
        sampler.note_on(NoteId::new(1), 60, 127);
        let (mut left, mut right) = (vec![0.0; 200], vec![0.0; 200]);
        sampler.render_stereo_add(&mut left, &mut right);
        assert!((left[100] - 0.5).abs() < 1e-4, "{}", left[100]);
        assert!((right[100] + 0.25).abs() < 1e-4, "{}", right[100]);
    }

    #[test]
    fn the_root_plays_the_sample_as_is_and_an_octave_up_twice_as_fast() {
        let settings = SamplerSettings::new("x.wav");
        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        sampler.note_on(NoteId::new(1), 60, 127);
        let mut out = vec![0.0; 100];
        sampler.render_add(&mut out);
        assert!((out[50] - 0.05).abs() < 1e-4);

        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        sampler.note_on(NoteId::new(1), 72, 127);
        let mut out = vec![0.0; 100];
        sampler.render_add(&mut out);
        assert!((out[50] - 0.1).abs() < 1e-4);
    }

    #[test]
    fn a_released_note_fades_out_and_the_sample_end_stops_a_voice() {
        let settings = SamplerSettings {
            release_ms: 1.0,
            ..SamplerSettings::new("x.wav")
        };
        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        sampler.note_on(NoteId::new(1), 60, 127);
        sampler.note_off(NoteId::new(1));
        let mut out = vec![0.0; 2_000];
        sampler.render_add(&mut out);
        assert_eq!(sampler.active_voice_count(), 0);
        assert!(out[200..].iter().all(|s| *s == 0.0));

        sampler.note_on(NoteId::new(2), 60, 127);
        let mut out = vec![0.0; 2_000];
        sampler.render_add(&mut out);
        assert_eq!(sampler.active_voice_count(), 0);
        assert!(out[1_000..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn notes_play_from_the_start_point_and_fade_out_at_the_end_point() {
        let settings = SamplerSettings {
            start: 0.25,
            end: 0.5,
            release_ms: 2.0,
            ..SamplerSettings::new("x.wav")
        };
        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        sampler.note_on(NoteId::new(1), 60, 127);
        let mut out = vec![0.0; 1_000];
        sampler.render_add(&mut out);
        // The ramp's value is its position: the first frame read is a quarter in.
        assert!((out[0] - 0.25).abs() < 1e-4, "starts at {}", out[0]);
        // Held, yet it stops after the end point, within the 96-frame release.
        assert_eq!(sampler.active_voice_count(), 0);
        assert!(out[250 + 100..].iter().all(|s| *s == 0.0));
        assert!(out[249] > 0.4, "plays up to the end point");
    }

    #[test]
    fn slices_play_on_keys_from_the_first_at_their_own_pitch_and_stop_at_the_next_marker() {
        let settings = SamplerSettings {
            slice: true,
            slice_key: Some(FIRST_SLICE_KEY),
            slices: vec![0.0, 0.25, 0.5],
            end: 0.9,
            root: 72,
            ..SamplerSettings::new("x.wav")
        };
        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        // The next key is the second slice: from 0.25, as recorded (the root does not matter).
        sampler.note_on(NoteId::new(1), FIRST_SLICE_KEY + 1, 127);
        let mut out = vec![0.0; 1_000];
        sampler.render_add(&mut out);
        assert!((out[0] - 0.25).abs() < 1e-4, "starts at {}", out[0]);
        assert!(
            (out[100] - 0.35).abs() < 1e-3,
            "at its own pitch: {}",
            out[100]
        );
        // The playhead shows the newest note, while it sounds.
        assert_eq!(sampler.playhead(), None, "it ended at its marker");
        // It fades over the last 96 frames and never reads the next slice.
        assert!(out[150] > 0.3, "plays on: {}", out[150]);
        assert!(out[240] < out[150] * 0.2, "fading: {}", out[240]);
        assert!(out[250..].iter().all(|s| *s == 0.0), "stops at the marker");
        assert_eq!(sampler.active_voice_count(), 0);
        // The last slice ends at the end point; keys below the first or past the slices are silent.
        sampler.note_on(NoteId::new(2), FIRST_SLICE_KEY + 2, 127);
        sampler.note_on(NoteId::new(3), FIRST_SLICE_KEY - 1, 127);
        sampler.note_on(NoteId::new(4), FIRST_SLICE_KEY + 3, 127);
        assert_eq!(sampler.playhead(), Some(0.5));
        assert_eq!(sampler.active_voice_count(), 1);
        let mut out = vec![0.0; 1_000];
        sampler.render_add(&mut out);
        assert!(
            out[300] > 0.79,
            "plays on to the end point's fade: {}",
            out[300]
        );
        assert!(out[400..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn only_keys_in_the_range_play() {
        let settings = SamplerSettings {
            low_key: 60,
            high_key: 72,
            ..SamplerSettings::new("x.wav")
        };
        let mut sampler = Sampler::new(48_000.0, &settings, Some(ramp()));
        sampler.note_on(NoteId::new(1), 59, 127);
        sampler.note_on(NoteId::new(2), 73, 127);
        assert_eq!(sampler.active_voice_count(), 0);
        sampler.note_on(NoteId::new(3), 60, 127);
        sampler.note_on(NoteId::new(4), 72, 127);
        assert_eq!(sampler.active_voice_count(), 2);
    }

    #[test]
    fn the_root_note_plays_the_sample_exactly() {
        let mut seed = 7_u32;
        let noise: Vec<f32> = (0..2_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
            })
            .collect();
        let sample = Arc::new(SampleBuffer::mono(noise.clone()));
        let mut sampler = Sampler::new(48_000.0, &SamplerSettings::new("x.wav"), Some(sample));
        sampler.note_on(NoteId::new(1), 60, 127);
        let mut out = vec![0.0; 1_000];
        sampler.render_add(&mut out);
        assert_eq!(out, noise[..1_000], "not filtered or shifted");
    }
}
