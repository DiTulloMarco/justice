//! The piano: each note is a few dozen decaying partials, modelled on a struck string.
//!
//! - Partials are stretched (inharmonic) like a real string's, `n·f0·√(1 + B·n²)`, with the
//!   stiffness `B` growing towards the treble.
//! - Every partial sounds on two strings tuned a fraction of a cent apart; their beating
//!   gives the slow swell and two-stage decay of a unison.
//! - The hammer sets the spectrum: it strikes at 1/7 of the string (so the 7th partial is
//!   missing) and a harder blow, or a brighter tone, leaves more high partials.
//! - Low notes ring for many seconds, high ones briefly; high partials die first.
//! - A short burst of filtered noise is the hammer's thump.
//! - Releasing a key lowers the damper; the top keys have none and ring on.
//!
//! Each partial is a rotating phasor, multiplied every sample by its decaying rotation: one
//! complex multiply per partial per sample, no tables. Voices are allocated up front.

use justice_core::{NoteId, PianoSettings};
use justice_dsp::math::db_to_linear;
use std::f32::consts::PI;

/// Notes the piano plays at once.
const VOICES: usize = 24;
/// Partials per string at most.
const PARTIALS: usize = 18;
/// Strings per note.
const STRINGS: usize = 2;
/// Keys from this one up have no damper.
const NO_DAMPER: u8 = 89;
/// Below this a voice is silent and freed.
const SILENCE: f32 = 2.0e-5;

#[derive(Clone, Copy, Debug, Default)]
struct Phasor {
    re: f32,
    im: f32,
    /// The rotation, decay included.
    cr: f32,
    ci: f32,
}

#[derive(Clone, Debug)]
struct Voice {
    note_id: Option<NoteId>,
    pitch: u8,
    active: bool,
    released: bool,
    age: u64,
    phasors: [Phasor; PARTIALS * STRINGS],
    /// Each phasor's angle a sample and decay, to turn it faster or slower.
    turns: [(f32, f32); PARTIALS * STRINGS],
    count: usize,
    /// An upper bound of the partials' sum, and how fast the slowest of them decays.
    bound: f32,
    slowest: f32,
    /// Damper and attack level, and their per-sample factors.
    level: f32,
    damp: f32,
    attack: f32,
    /// Hammer noise.
    noise: f32,
    noise_decay: f32,
    noise_lp: f32,
    seed: u32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            note_id: None,
            pitch: 0,
            active: false,
            released: false,
            age: 0,
            phasors: [Phasor::default(); PARTIALS * STRINGS],
            turns: [(0.0, 0.0); PARTIALS * STRINGS],
            count: 0,
            bound: 0.0,
            slowest: 0.0,
            level: 0.0,
            damp: 1.0,
            attack: 0.0,
            noise: 0.0,
            noise_decay: 0.0,
            noise_lp: 0.0,
            seed: 1,
        }
    }
}

/// A piano with a fixed voice pool.
#[derive(Clone, Debug)]
pub struct Piano {
    voices: Vec<Voice>,
    sample_rate: f32,
    tone: f32,
    decay: f32,
    release_factor: f32,
    gain: justice_dsp::smooth::Smoothed,
    /// Semitones the pitch wheel bends it by.
    bend: f32,
    next_age: u64,
}

/// Per-sample factor that falls by 60 dB in `seconds`.
fn decay_factor(seconds: f32, sample_rate: f32) -> f32 {
    (-6.907_755 / (seconds.max(1.0e-3) * sample_rate)).exp()
}

impl Piano {
    /// Builds a piano.
    #[must_use]
    pub fn new(sample_rate: f32, settings: &PianoSettings) -> Self {
        let mut piano = Self {
            voices: vec![Voice::default(); VOICES],
            sample_rate,
            tone: 0.0,
            decay: 1.0,
            release_factor: 1.0,
            gain: {
                let mut gain = justice_dsp::smooth::Smoothed::new(sample_rate);
                gain.set(1.0);
                gain
            },
            bend: 0.0,
            next_age: 1,
        };
        piano.set_settings(settings);
        piano
    }

    /// Takes new settings without allocating. Tone and decay apply from the next note.
    pub fn set_settings(&mut self, settings: &PianoSettings) {
        self.tone = settings.tone.clamp(-1.0, 1.0);
        self.decay = settings.decay.clamp(0.05, 10.0);
        self.release_factor = decay_factor(settings.release_ms * 0.001, self.sample_rate);
        self.gain.set(db_to_linear(settings.gain_db));
    }

    /// Bends every string, sounding or to come, by `semitones`.
    pub(crate) fn set_bend(&mut self, semitones: f32) {
        self.bend = semitones;
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            bend_voice(voice, semitones);
        }
    }

    /// Starts a note.
    pub fn note_on(&mut self, note_id: NoteId, pitch: u8, velocity: u8) {
        // The same key struck again: the ringing string is cut short, quickly.
        let quick = decay_factor(0.03, self.sample_rate);
        for voice in &mut self.voices {
            if voice.active && voice.pitch == pitch {
                voice.released = true;
                voice.note_id = None;
                voice.damp = voice.damp.min(quick);
            }
        }
        let index = self
            .voices
            .iter()
            .position(|voice| !voice.active)
            .unwrap_or_else(|| {
                // The quietest-so-far: the oldest.
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, voice)| voice.age)
                    .map_or(0, |(index, _)| index)
            });
        let age = self.next_age;
        self.next_age += 1;
        let voice = &mut self.voices[index];
        strike(
            voice,
            self.sample_rate,
            self.tone,
            self.decay,
            pitch,
            velocity,
        );
        if self.bend != 0.0 {
            bend_voice(voice, self.bend);
        }
        voice.note_id = Some(note_id);
        voice.age = age;
    }

    /// Releases a note: the damper stops it, except on the top keys.
    pub fn note_off(&mut self, note_id: NoteId) {
        let release = self.release_factor;
        for voice in &mut self.voices {
            if voice.active && !voice.released && voice.note_id == Some(note_id) {
                release_voice(voice, release);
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
        let release = self.release_factor;
        for voice in &mut self.voices {
            if let Some(id) = voice.note_id
                && voice.active
                && !voice.released
                && !keep(id, voice.pitch)
            {
                release_voice(voice, release);
            }
        }
    }

    /// Releases every note.
    pub fn all_notes_off(&mut self) {
        self.release_unless(|_, _| false);
    }

    /// Number of voices sounding.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|voice| voice.active).count()
    }

    /// Adds the output to `output`.
    pub fn render_add(&mut self, output: &mut [f32]) {
        // The level glides across the block when turned (one ramp, shared by the voices).
        let from = self.gain.value();
        for _ in 0..output.len() {
            self.gain.tick();
        }
        let ramp = (self.gain.value() - from) / output.len().max(1) as f32;
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            let count = voice.count;
            for (index, sample) in output.iter_mut().enumerate() {
                let gain = from + ramp * (index + 1) as f32;
                let mut sum = 0.0;
                for p in &mut voice.phasors[..count] {
                    let re = p.re * p.cr - p.im * p.ci;
                    p.im = p.re * p.ci + p.im * p.cr;
                    p.re = re;
                    sum += p.im;
                }
                // The hammer: decaying noise, low-passed.
                if voice.noise > 1.0e-6 {
                    voice.seed = voice
                        .seed
                        .wrapping_mul(1_664_525)
                        .wrapping_add(1_013_904_223);
                    let white = (voice.seed >> 9) as f32 / (1 << 23) as f32 * 2.0 - 1.0;
                    voice.noise_lp += (white * voice.noise - voice.noise_lp) * 0.25;
                    voice.noise *= voice.noise_decay;
                    sum += voice.noise_lp;
                }
                voice.level = (voice.level * voice.damp).min(1.0);
                if voice.attack < 1.0 {
                    voice.attack = (voice.attack + 1.0 / (0.002 * self.sample_rate)).min(1.0);
                }
                *sample += sum * voice.level * voice.attack * gain;
            }
            voice.bound *= voice.slowest.powi(output.len() as i32);
            if voice.bound * voice.level < SILENCE && voice.noise < SILENCE {
                *voice = Voice {
                    seed: voice.seed,
                    ..Voice::default()
                };
            }
        }
    }

    /// Silences everything.
    pub fn reset(&mut self) {
        for voice in &mut self.voices {
            *voice = Voice::default();
        }
    }
}

fn bend_voice(voice: &mut Voice, semitones: f32) {
    let ratio = 2.0_f32.powf(semitones / 12.0);
    for (phasor, (angle, decay)) in voice.phasors.iter_mut().zip(voice.turns).take(voice.count) {
        let angle = angle * ratio;
        phasor.cr = decay * angle.cos();
        phasor.ci = decay * angle.sin();
    }
}

fn release_voice(voice: &mut Voice, factor: f32) {
    voice.released = true;
    if voice.pitch < NO_DAMPER {
        voice.damp = factor;
    }
}

/// Sets up `voice` for a key struck at `velocity`.
fn strike(voice: &mut Voice, sample_rate: f32, tone: f32, decay: f32, pitch: u8, velocity: u8) {
    let p = f32::from(pitch);
    let f0 = 440.0 * 2.0_f32.powf((p - 69.0) / 12.0);
    let v = f32::from(velocity.clamp(1, 127)) / 127.0;
    // String stiffness, larger in the treble.
    let stiffness = 1.5e-4 * 2.0_f32.powf((p - 60.0) / 15.0);
    // How long the fundamental rings: long in the bass, short in the treble.
    let ring = (20.0 * 2.0_f32.powf(-(p - 21.0) / 17.0) + 0.5) * decay;
    // Harder blows and a brighter tone leave more high partials.
    let slope = (1.55 - 0.75 * v - 0.4 * tone).clamp(0.45, 2.4);
    let corner = f0 * (3.0 + 14.0 * v * v) * 2.0_f32.powf(tone * 1.2);
    // The unison's detune, a fraction of a cent, different on every key.
    let cents = 0.12 + 0.18 * f32::from((pitch.wrapping_mul(37)) % 11) / 10.0;

    let nyquist = sample_rate * 0.45;
    let mut amps = [0.0_f32; PARTIALS];
    let mut freqs = [0.0_f32; PARTIALS];
    let mut times = [0.0_f32; PARTIALS];
    let mut partials = 0;
    for n in 1..=PARTIALS {
        let nf = n as f32;
        let freq = nf * f0 * (1.0 + stiffness * nf * nf).sqrt();
        if freq >= nyquist {
            break;
        }
        // Struck at 1/7 of its length; a soft corner rolls off the top.
        let strike_point = (PI * nf / 7.0).sin().abs();
        let rolloff = 1.0 / (1.0 + (freq / corner).powi(2));
        amps[partials] = strike_point.max(0.02) / nf.powf(slope) * rolloff;
        freqs[partials] = freq;
        times[partials] = ring / (1.0 + 0.22 * (nf - 1.0) + freq / 6_000.0);
        partials += 1;
    }
    let norm: f32 = amps[..partials]
        .iter()
        .map(|a| a * a)
        .sum::<f32>()
        .sqrt()
        .max(1.0e-6);
    // Loudness follows velocity; treble notes are a little quieter.
    let loud = 0.32 * v.powf(1.6) / norm / (1.0 + (p - 60.0).max(0.0) / 60.0);

    let mut count = 0;
    let mut bound = 0.0;
    let mut slowest = 0.0_f32;
    for i in 0..partials {
        for string in 0..STRINGS {
            let detune = if string == 0 { -cents } else { cents } * 0.5;
            let freq = freqs[i] * 2.0_f32.powf(detune / 1_200.0);
            // The second string decays a little faster: the unison's two-stage decay.
            let time = times[i] * if string == 0 { 1.0 } else { 0.6 };
            let r = decay_factor(time, sample_rate);
            let w = 2.0 * PI * freq / sample_rate;
            let amp = amps[i] * loud / STRINGS as f32;
            voice.phasors[count] = Phasor {
                re: amp,
                im: 0.0,
                cr: r * w.cos(),
                ci: r * w.sin(),
            };
            voice.turns[count] = (w, r);
            bound += amp;
            slowest = slowest.max(r);
            count += 1;
        }
    }
    voice.count = count;
    voice.bound = bound;
    voice.slowest = slowest;
    voice.pitch = pitch;
    voice.active = true;
    voice.released = false;
    voice.level = 1.0;
    voice.damp = 1.0;
    voice.attack = 0.0;
    voice.noise = 0.05 * v * v;
    voice.noise_decay = decay_factor(0.012, sample_rate);
    voice.noise_lp = 0.0;
    voice.seed = u32::from(pitch).wrapping_mul(2_654_435_761) ^ u32::from(velocity);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(pitch: u8, velocity: u8, frames: usize, release_at: Option<usize>) -> Vec<f32> {
        let mut piano = Piano::new(48_000.0, &PianoSettings::default());
        piano.note_on(NoteId::new(1), pitch, velocity);
        let mut out = vec![0.0; frames];
        for (index, chunk) in out.chunks_mut(64).enumerate() {
            if release_at.is_some_and(|at| at / 64 == index) {
                piano.note_off(NoteId::new(1));
            }
            piano.render_add(chunk);
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_note_sounds_at_its_pitch_and_decays() {
        let out = play(69, 100, 96_000, None);
        assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0));
        // Pitch: strong at 440 Hz, not a semitone either side, nor an octave below.
        let power = |hz: f32| {
            let w = 2.0 * PI * hz / 48_000.0;
            let (mut s1, mut s2) = (0.0_f32, 0.0_f32);
            for x in &out[4_800..28_800] {
                let s0 = x + 2.0 * w.cos() * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2
        };
        let at = power(440.0);
        for other in [220.0, 415.3, 466.2] {
            assert!(at > power(other) * 20.0, "{other}");
        }
        assert!(rms(&out[90_000..]) < rms(&out[0..6_000]) * 0.6);
    }

    #[test]
    fn harder_notes_are_louder_and_low_notes_ring_longer() {
        let soft = play(60, 40, 24_000, None);
        let hard = play(60, 120, 24_000, None);
        assert!(rms(&hard) > rms(&soft) * 2.0);
        let low = play(36, 100, 96_000, None);
        let high = play(96, 100, 96_000, None);
        let tail = |s: &[f32]| rms(&s[72_000..]) / rms(&s[..4_800]);
        assert!(tail(&low) > tail(&high) * 3.0);
    }

    #[test]
    fn releasing_a_key_stops_the_note_and_frees_the_voice() {
        let mut piano = Piano::new(48_000.0, &PianoSettings::default());
        piano.note_on(NoteId::new(1), 60, 100);
        let mut buffer = [0.0; 64];
        for _ in 0..100 {
            piano.render_add(&mut buffer);
        }
        piano.note_off(NoteId::new(1));
        assert!(!piano.is_held(NoteId::new(1)));
        for _ in 0..1_500 {
            buffer.fill(0.0);
            piano.render_add(&mut buffer);
        }
        assert_eq!(piano.active_voice_count(), 0);
        assert!(buffer.iter().all(|s| *s == 0.0));
    }
}
