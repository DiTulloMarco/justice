//! The drum machine: one voice per pad, each a synthesized sound or a sample.
//!
//! Hits are one-shots: a note-on starts the pad again from the top and note-offs are
//! ignored, so a pattern's note lengths do not matter. A closed hat chokes an open hat, as
//! on a real hi-hat. Nothing allocates on the audio thread: the pad list keeps room for
//! [`MAX_DRUM_PADS`] from the start.

use crate::sample::SampleBuffer;
use justice_core::{DrumPad, DrumSettings, DrumSound, MAX_DRUM_PADS, NoteId};
use justice_dsp::{
    filter::{FilterMode, StateVariableFilter},
    math::db_to_linear,
};
use std::f32::consts::TAU;
use std::sync::Arc;

/// Frequencies of the six square waves of a hi-hat's metallic tone (after the TR-808).
const HAT_PARTIALS: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

/// Below this (-60 dB) the voice is silent and stops.
const SILENCE: f32 = 1.0e-3;

#[derive(Clone, Debug)]
struct PadVoice {
    pitch: u8,
    sound: DrumSound,
    /// The pad's level, gliding when turned.
    gain: justice_dsp::smooth::Smoothed,
    ratio: f32,
    decay: f32,
    sample: Option<Arc<SampleBuffer>>,
    active: bool,
    /// Seconds since the hit.
    time: f32,
    velocity_gain: f32,
    phase: f32,
    partials: [f32; 6],
    /// Read position in the sample, in frames.
    position: f64,
    noise: u32,
    filter: StateVariableFilter,
    /// 1 while playing; falls fast once choked.
    choke: f32,
    choked: bool,
}

impl PadVoice {
    fn new(sample_rate: f32) -> Self {
        Self {
            pitch: 0,
            sound: DrumSound::Kick,
            gain: {
                let mut gain = justice_dsp::smooth::Smoothed::new(sample_rate);
                gain.set(1.0);
                gain
            },
            ratio: 1.0,
            decay: 1.0,
            sample: None,
            active: false,
            time: 0.0,
            velocity_gain: 0.0,
            phase: 0.0,
            partials: [0.0; 6],
            position: 0.0,
            noise: 0x1234_5678,
            filter: StateVariableFilter::new(sample_rate),
            choke: 1.0,
            choked: false,
        }
    }

    fn apply(&mut self, pad: &DrumPad, sample: Option<Arc<SampleBuffer>>) {
        self.pitch = pad.pitch;
        if self.sound != pad.sound {
            self.sound = pad.sound;
            self.active = false;
        }
        // Glides while the pad rings; a new hit starts at the new level (see `trigger`).
        self.gain.set(db_to_linear(pad.level_db));
        self.ratio = 2.0_f32.powf(pad.tune / 12.0);
        self.decay = pad.decay.clamp(0.1, 4.0);
        let same = match (&self.sample, &sample) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.sample = sample;
            self.active = false;
        }
    }

    fn trigger(&mut self, velocity: u8) {
        self.active = true;
        self.gain.snap(self.gain.target());
        self.time = 0.0;
        self.phase = 0.0;
        self.partials = [0.0; 6];
        self.position = 0.0;
        self.choke = 1.0;
        self.choked = false;
        self.velocity_gain = (f32::from(velocity.min(127)) / 127.0).powf(1.5);
        self.filter.reset();
        let (mode, cutoff, q) = match self.sound {
            DrumSound::Snare => (FilterMode::HighPass, 1_400.0, 0.7),
            DrumSound::Clap => (FilterMode::BandPass, 1_150.0, 1.4),
            DrumSound::ClosedHat | DrumSound::OpenHat => (FilterMode::HighPass, 7_000.0, 0.9),
            DrumSound::Rim => (FilterMode::HighPass, 2_500.0, 0.7),
            _ => (FilterMode::LowPass, 8_000.0, 0.7),
        };
        self.filter.set_mode(mode);
        self.filter
            .set_cutoff((cutoff * self.ratio.sqrt()).min(18_000.0));
        self.filter.set_resonance(q);
    }

    fn noise(&mut self) -> f32 {
        // xorshift32: deterministic, so renders repeat exactly.
        let mut x = self.noise;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn render_add(&mut self, output: &mut [f32], sample_rate: f32) {
        if !self.active {
            return;
        }
        let dt = 1.0 / sample_rate;
        let velocity_gain = self.velocity_gain;
        for out in output.iter_mut() {
            let gain = self.gain.tick() * velocity_gain;
            let (value, envelope) = if let Some(sample) = self.sample.as_deref() {
                sample_frame(
                    sample,
                    &mut self.position,
                    &mut self.active,
                    self.ratio,
                    self.decay,
                )
            } else {
                self.synth_frame(sample_rate)
            };
            if self.choked {
                self.choke *= (-dt / 0.006).exp();
            }
            *out += value * gain * self.choke;
            self.time += dt;
            if (envelope * self.choke < SILENCE && self.time > 0.005) || !self.active {
                self.active = false;
                break;
            }
        }
    }

    /// One frame of the built-in sound, and its main envelope (for ending the voice).
    fn synth_frame(&mut self, sample_rate: f32) -> (f32, f32) {
        let t = self.time;
        let d = self.decay;
        let r = self.ratio;
        let exp = |tau: f32| (-t / tau).exp();
        match self.sound {
            DrumSound::Kick => {
                let hz = (48.0 + 115.0 * exp(0.035)) * r;
                let body = self.sine(hz, sample_rate);
                let amp = exp(0.38 * d);
                let click = self.noise() * exp(0.0025) * 0.3;
                ((body * amp + click) * 1.1, amp)
            }
            DrumSound::Snare => {
                let hz = (175.0 + 70.0 * exp(0.02)) * r;
                let tone = self.sine(hz, sample_rate) * exp(0.07 * d) * 0.55;
                let amp = exp(0.16 * d);
                let noise = self.noise();
                let noise = self.filter.process(noise) * amp * 0.85;
                (tone + noise, amp)
            }
            DrumSound::Clap => {
                let envelope = if t < 0.03 {
                    (-(t % 0.0105) / 0.003).exp()
                } else {
                    (-(t - 0.03) / (0.2 * d)).exp()
                };
                let noise = self.noise();
                (
                    self.filter.process(noise) * envelope * 2.2,
                    envelope.max(exp(0.05)),
                )
            }
            DrumSound::ClosedHat | DrumSound::OpenHat => {
                let tau = if self.sound == DrumSound::ClosedHat {
                    0.045
                } else {
                    0.42
                };
                let amp = exp(tau * d);
                let mut metal = 0.0;
                for (phase, hz) in self.partials.iter_mut().zip(HAT_PARTIALS) {
                    *phase = (*phase + hz * r / sample_rate).fract();
                    metal += if *phase < 0.5 { 1.0 } else { -1.0 };
                }
                let source = metal / 6.0 * 0.6 + self.noise() * 0.4;
                (self.filter.process(source) * amp * 0.9, amp)
            }
            DrumSound::LowTom | DrumSound::HighTom => {
                let (base, tau) = if self.sound == DrumSound::LowTom {
                    (100.0, 0.32)
                } else {
                    (165.0, 0.24)
                };
                let hz = base * r * (1.0 + 0.45 * exp(0.045));
                let amp = exp(tau * d);
                let body = self.sine(hz, sample_rate);
                let attack = self.noise() * exp(0.004) * 0.2;
                (body * amp * 0.9 + attack, amp)
            }
            DrumSound::Rim => {
                let amp = exp(0.014 * d);
                let knock =
                    self.sine(1_700.0 * r, sample_rate) * 0.5 + (TAU * 480.0 * r * t).sin() * 0.5;
                let noise = self.noise();
                let crack = self.filter.process(noise) * exp(0.004) * 0.4;
                (knock * amp + crack, amp)
            }
        }
    }

    fn sine(&mut self, hz: f32, sample_rate: f32) -> f32 {
        self.phase = (self.phase + hz / sample_rate).fract();
        (TAU * self.phase).sin()
    }
}

/// One frame of a sample at `position` (advanced by `ratio`), and the envelope left.
/// Decay below 1 shortens the sample, fading the last fifth of what is kept.
fn sample_frame(
    sample: &SampleBuffer,
    position: &mut f64,
    active: &mut bool,
    ratio: f32,
    decay: f32,
) -> (f32, f32) {
    let end = sample.len() as f64 * f64::from(decay.min(1.0));
    if *position >= end || sample.is_empty() {
        *active = false;
        return (0.0, 0.0);
    }
    // Band-limited, as the sampler reads (see `justice_dsp::interpolate`).
    let right = sample.is_stereo().then_some(sample.right.as_slice());
    let (left, right) =
        justice_dsp::interpolate::frame(&sample.left, right, *position, f64::from(ratio));
    let value = 0.5 * (left + right);
    let fade_from = end * 0.8;
    let envelope = if decay < 1.0 && *position > fade_from {
        ((end - *position) / (end - fade_from)) as f32
    } else {
        1.0
    };
    *position += f64::from(ratio);
    (value * envelope, 1.0)
}

/// A drum machine with a voice per pad.
#[derive(Clone, Debug)]
pub struct DrumKit {
    pads: Vec<PadVoice>,
    sample_rate: f32,
}

impl DrumKit {
    /// Builds the kit; `samples` gives each pad's loaded sample, by index.
    #[must_use]
    pub fn new(
        sample_rate: f32,
        settings: &DrumSettings,
        samples: &[Option<Arc<SampleBuffer>>],
    ) -> Self {
        // Built here, off the audio thread.
        justice_dsp::interpolate::prepare();
        let mut kit = Self {
            pads: Vec::with_capacity(MAX_DRUM_PADS),
            sample_rate,
        };
        kit.set_settings(settings, samples);
        kit
    }

    /// Takes new settings without allocating; a pad whose sound or sample changed stops.
    pub fn set_settings(&mut self, settings: &DrumSettings, samples: &[Option<Arc<SampleBuffer>>]) {
        let count = settings.pads.len().min(MAX_DRUM_PADS);
        self.pads.truncate(count);
        while self.pads.len() < count {
            self.pads.push(PadVoice::new(self.sample_rate));
        }
        for (index, (voice, pad)) in self.pads.iter_mut().zip(&settings.pads).enumerate() {
            voice.apply(pad, samples.get(index).cloned().flatten());
        }
    }

    /// Hits the pad on this note, from the top. A closed hat chokes open hats.
    pub fn note_on(&mut self, _note_id: NoteId, pitch: u8, velocity: u8) {
        let Some(index) = self.pads.iter().position(|pad| pad.pitch == pitch) else {
            return;
        };
        if self.pads[index].sound == DrumSound::ClosedHat {
            for pad in &mut self.pads {
                if pad.sound == DrumSound::OpenHat && pad.active {
                    pad.choked = true;
                }
            }
        }
        self.pads[index].trigger(velocity);
    }

    /// Number of pads sounding.
    #[must_use]
    pub fn active_voice_count(&self) -> usize {
        self.pads.iter().filter(|pad| pad.active).count()
    }

    /// Adds the kit's output to a mono buffer. The buffer is not cleared.
    pub fn render_add(&mut self, output: &mut [f32]) {
        for pad in &mut self.pads {
            pad.render_add(output, self.sample_rate);
        }
    }

    /// Silences every pad.
    pub fn reset(&mut self) {
        for pad in &mut self.pads {
            pad.active = false;
        }
    }
}

/// One hit of a built-in sound at full velocity, until it has died away: for writing the
/// kit out as samples.
#[must_use]
pub fn render_sound(sound: DrumSound, sample_rate: f32) -> Vec<f32> {
    let settings = DrumSettings {
        pads: vec![DrumPad::new(sound)],
    };
    let mut kit = DrumKit::new(sample_rate, &settings, &[]);
    kit.note_on(NoteId::new(1), sound.pitch(), 127);
    let mut out = Vec::new();
    let mut block = [0.0_f32; 64];
    // At most four seconds; every built-in sound ends well before.
    while kit.active_voice_count() > 0 && out.len() < sample_rate as usize * 4 {
        block.fill(0.0);
        kit.render_add(&mut block);
        out.extend_from_slice(&block);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(kit: &mut DrumKit, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        for block in out.chunks_mut(64) {
            kit.render_add(block);
        }
        out
    }

    #[test]
    fn every_sound_makes_a_bounded_hit_that_ends() {
        for sound in DrumSound::ALL {
            let settings = DrumSettings {
                pads: vec![DrumPad::new(sound)],
            };
            let mut kit = DrumKit::new(48_000.0, &settings, &[]);
            kit.note_on(NoteId::new(1), sound.pitch(), 127);
            let out = render(&mut kit, 48_000 * 4);
            let peak = out.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
            assert!(peak > 0.1 && peak < 2.0, "{sound:?} peak {peak}");
            assert_eq!(kit.active_voice_count(), 0, "{sound:?} still sounding");
            assert!(out.iter().all(|s| s.is_finite()));
        }
    }

    #[test]
    fn notes_without_a_pad_are_ignored_and_a_closed_hat_chokes_the_open_one() {
        let settings = DrumSettings::default();
        let mut kit = DrumKit::new(48_000.0, &settings, &[]);
        kit.note_on(NoteId::new(1), 99, 127);
        assert_eq!(kit.active_voice_count(), 0);
        kit.note_on(NoteId::new(2), DrumSound::OpenHat.pitch(), 127);
        render(&mut kit, 4_800);
        kit.note_on(NoteId::new(3), DrumSound::ClosedHat.pitch(), 127);
        // 0.1 s later the open hat (natural tail ~2 s) has been cut off.
        render(&mut kit, 4_800);
        assert_eq!(kit.active_voice_count(), 1);
    }

    #[test]
    fn a_pad_plays_its_sample_instead_of_the_built_in_sound() {
        let settings = DrumSettings::default();
        let sample = Arc::new(SampleBuffer::mono(vec![0.5; 100]));
        let mut kit = DrumKit::new(48_000.0, &settings, &[Some(sample)]);
        kit.note_on(NoteId::new(1), DrumSound::Kick.pitch(), 127);
        let out = render(&mut kit, 256);
        assert!(out[..100].iter().all(|s| (s - 0.5).abs() < 1e-6));
        assert!(out[100..].iter().all(|s| *s == 0.0));
    }
}
