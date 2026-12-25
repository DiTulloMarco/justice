//! The drum machine: one voice per pad, each a synthesized sound or a sample.
//!
//! Hits are one-shots: a note-on starts the pad again from the top and note-offs are
//! ignored, so a pattern's note lengths do not matter. A hit chokes the other pads of its
//! choke group, with a 6 ms fade; a kit without groups chokes as before, a closed hat
//! silencing open hats. Muted pads, and while any pad is soloed the others, play nothing,
//! and fade out if they were ringing. Nothing allocates on the audio thread: the pad list
//! keeps room for [`MAX_DRUM_PADS`] from the start.
//!
//! A kit with every pad in the centre renders mono, as it always has; once a pad is panned
//! it renders in stereo, each pad at the tracks' equal-power law, scaled so the centre is at
//! full level (the track's own pan is applied after).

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
    /// Left and right gains for the pad's pan (1 each in the centre), gliding when turned.
    pan_left: justice_dsp::smooth::Smoothed,
    pan_right: justice_dsp::smooth::Smoothed,
    /// Choke group, 0 for none.
    group: u8,
    /// Whether its hits are heard (mute and solo).
    audible: bool,
}

/// A pad's gains for its pan: the tracks' equal-power law, at full level in the centre.
fn pad_pan(pan: f32) -> (f32, f32) {
    if pan == 0.0 {
        return (1.0, 1.0);
    }
    let (left, right) = justice_dsp::math::equal_power_pan(pan);
    (
        left * std::f32::consts::SQRT_2,
        right * std::f32::consts::SQRT_2,
    )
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
            pan_left: {
                let mut gain = justice_dsp::smooth::Smoothed::new(sample_rate);
                gain.set(1.0);
                gain
            },
            pan_right: {
                let mut gain = justice_dsp::smooth::Smoothed::new(sample_rate);
                gain.set(1.0);
                gain
            },
            group: 0,
            audible: true,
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
        let (left, right) = pad_pan(pad.pan.clamp(-1.0, 1.0));
        self.pan_left.set(left);
        self.pan_right.set(right);
        self.group = pad.choke.unwrap_or(0);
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
        self.pan_left.snap(self.pan_left.target());
        self.pan_right.snap(self.pan_right.target());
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
        self.render(output, None, sample_rate);
    }

    /// Adds the voice to `left` (mono), or panned to `left` and `right`.
    fn render(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>, sample_rate: f32) {
        if !self.active {
            return;
        }
        let dt = 1.0 / sample_rate;
        let velocity_gain = self.velocity_gain;
        for (index, out) in left.iter_mut().enumerate() {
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
            let value = value * gain * self.choke;
            if let Some(right) = right.as_deref_mut() {
                *out += value * self.pan_left.tick();
                right[index] += value * self.pan_right.tick();
            } else {
                *out += value;
            }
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
    /// Chokes by groups ([`DrumSettings::chokes_by_group`]).
    groups: bool,
    /// A pad is panned: rendered in stereo.
    stereo: bool,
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
            groups: false,
            stereo: false,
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
            voice.audible = settings.audible(index);
            // Muted or soloed away while ringing: it fades as if choked.
            if !voice.audible && voice.active {
                voice.choked = true;
            }
        }
        self.groups = settings.chokes_by_group();
        self.stereo = settings.pads.iter().any(|pad| pad.pan != 0.0);
    }

    /// Whether it renders in stereo: a pad is panned.
    #[must_use]
    pub const fn is_stereo(&self) -> bool {
        self.stereo
    }

    /// Hits the pad on this note, from the top. It chokes the other pads of its group, or
    /// in a kit without groups, a closed hat chokes open hats.
    pub fn note_on(&mut self, _note_id: NoteId, pitch: u8, velocity: u8) {
        let Some(index) = self.pads.iter().position(|pad| pad.pitch == pitch) else {
            return;
        };
        if !self.pads[index].audible {
            return;
        }
        if self.groups {
            let group = self.pads[index].group;
            if group != 0 {
                for (other, pad) in self.pads.iter_mut().enumerate() {
                    if other != index && pad.group == group && pad.active {
                        pad.choked = true;
                    }
                }
            }
        } else if self.pads[index].sound == DrumSound::ClosedHat {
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

    /// Adds the kit's output, each pad at its pan, to a stereo pair. Not cleared.
    pub fn render_stereo_add(&mut self, left: &mut [f32], right: &mut [f32]) {
        for pad in &mut self.pads {
            pad.render(left, Some(right), self.sample_rate);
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
        choke_groups: false,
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
                choke_groups: false,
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

    fn render_stereo(kit: &mut DrumKit, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
        for (l, r) in left.chunks_mut(64).zip(right.chunks_mut(64)) {
            kit.render_stereo_add(l, r);
        }
        (left, right)
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|s| s * s).sum()
    }

    #[test]
    fn a_centred_kit_stays_mono_and_a_panned_pad_goes_to_its_side() {
        let mut settings = DrumSettings {
            pads: vec![DrumPad::new(DrumSound::Snare)],
            choke_groups: false,
        };
        let kit = DrumKit::new(48_000.0, &settings, &[]);
        assert!(!kit.is_stereo());
        settings.pads[0].pan = -1.0;
        let mut kit = DrumKit::new(48_000.0, &settings, &[]);
        assert!(kit.is_stereo());
        kit.note_on(NoteId::new(1), DrumSound::Snare.pitch(), 127);
        let (left, right) = render_stereo(&mut kit, 4_800);
        assert!(energy(&left) > 0.1);
        assert_eq!(energy(&right), 0.0);
        // Hard left keeps the level the centre has on each side: the law's centre is 1.
        assert_eq!(pad_pan(0.0), (1.0, 1.0));
        assert!((pad_pan(-1.0).0 - std::f32::consts::SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn muted_pads_and_pads_soloed_away_play_nothing() {
        let mut settings = DrumSettings::default();
        let (kick, snare) = (DrumSound::Kick.pitch(), DrumSound::Snare.pitch());
        settings.pads[0].mute = true;
        let mut kit = DrumKit::new(48_000.0, &settings, &[]);
        kit.note_on(NoteId::new(1), kick, 127);
        assert_eq!(kit.active_voice_count(), 0);
        kit.note_on(NoteId::new(2), snare, 127);
        assert_eq!(kit.active_voice_count(), 1);
        // Soloing the kick (still muted: mute wins) silences the ringing snare softly.
        settings.pads[0].solo = true;
        kit.set_settings(&settings, &[]);
        let out = render(&mut kit, 4_800);
        assert!(
            out[0].abs() > 0.0 || out[1].abs() > 0.0,
            "a fade, not a cut"
        );
        assert_eq!(kit.active_voice_count(), 0);
        kit.note_on(NoteId::new(3), snare, 127);
        assert_eq!(kit.active_voice_count(), 0);
        settings.pads[0].mute = false;
        kit.set_settings(&settings, &[]);
        kit.note_on(NoteId::new(4), kick, 127);
        assert_eq!(kit.active_voice_count(), 1);
    }

    #[test]
    fn a_hit_chokes_the_other_pads_of_its_group_with_a_short_fade() {
        let mut settings = DrumSettings::default();
        let open = settings.pad_for(DrumSound::OpenHat.pitch()).unwrap();
        let tom = settings.pad_for(DrumSound::LowTom.pitch()).unwrap();
        let rim = settings.pad_for(DrumSound::Rim.pitch()).unwrap();
        // The factory kit chokes its hats together; the toms join group 2 with the rim.
        assert_eq!(settings.pads[open].choke, Some(1));
        settings.pads[tom].choke = Some(2);
        settings.pads[rim].choke = Some(2);
        let mut kit = DrumKit::new(48_000.0, &settings, &[]);
        kit.note_on(NoteId::new(1), DrumSound::OpenHat.pitch(), 127);
        kit.note_on(NoteId::new(2), DrumSound::LowTom.pitch(), 127);
        render(&mut kit, 480);
        kit.note_on(NoteId::new(3), DrumSound::ClosedHat.pitch(), 127);
        render(&mut kit, 4_800);
        // Open hat gone, the tom (another group) and the closed hat still on.
        assert_eq!(kit.active_voice_count(), 2);
        kit.note_on(NoteId::new(4), DrumSound::Rim.pitch(), 127);
        render(&mut kit, 4_800);
        assert!(!kit.pads[tom].active, "the rim chokes the tom");
    }

    #[test]
    fn a_kit_without_groups_chokes_as_before() {
        let settings = DrumSettings {
            pads: DrumSound::ALL.into_iter().map(DrumPad::new).collect(),
            choke_groups: false,
        };
        let mut kit = DrumKit::new(48_000.0, &settings, &[]);
        // The open hat does not choke the closed one: only closed over open, as always.
        kit.note_on(NoteId::new(1), DrumSound::ClosedHat.pitch(), 127);
        kit.note_on(NoteId::new(2), DrumSound::OpenHat.pitch(), 127);
        render(&mut kit, 480);
        assert_eq!(kit.active_voice_count(), 2);
    }

    #[test]
    fn hats_taken_out_of_their_group_ring_over_each_other() {
        let ringing = |settings: &DrumSettings| {
            let mut kit = DrumKit::new(48_000.0, settings, &[]);
            kit.note_on(NoteId::new(1), DrumSound::OpenHat.pitch(), 127);
            render(&mut kit, 48);
            kit.note_on(NoteId::new(2), DrumSound::ClosedHat.pitch(), 127);
            render(&mut kit, 4_800);
            kit.active_voice_count()
        };
        let old = DrumSettings {
            pads: DrumSound::ALL.into_iter().map(DrumPad::new).collect(),
            choke_groups: false,
        };
        for mut settings in [DrumSettings::default(), old] {
            assert_eq!(ringing(&settings), 1);
            // Another pad's group changes nothing for the hats.
            let kick = settings.pad_for(DrumSound::Kick.pitch()).unwrap();
            settings.set_choke(kick, Some(2));
            assert_eq!(ringing(&settings), 1);
            settings.set_choke(kick, None);
            for hat in [DrumSound::ClosedHat, DrumSound::OpenHat] {
                let pad = settings.pad_for(hat.pitch()).unwrap();
                settings.set_choke(pad, None);
            }
            assert_eq!(ringing(&settings), 2);
        }
    }
}
