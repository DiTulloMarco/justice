//! Adjustable values: every knob, fader and selector edits a [`Param`].
//!
//! A [`Param`] names one value in a [`Project`] and knows its [`Spec`]: range, scale, default
//! and whether it steps. Controls work in a normalised 0..=1 position so that a drag feels the
//! same on a log-scaled cutoff and a linear pan; [`Spec::to_normalized`] and
//! [`Spec::from_normalized`] convert. Edits go through [`crate::Edit::SetParam`], so every
//! parameter change is undoable in the same way.

use crate::{DrumPad, FilterKind, Instrument, Project, SubtractiveSettings, TrackId, Waveform};

/// One adjustable value in a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    /// A track's volume, in decibels.
    TrackVolume(TrackId),
    /// A track's pan, -1 (left) to 1 (right).
    TrackPan(TrackId),
    /// The master volume, in decibels.
    MasterVolume,
    /// The master limiter, on (1) or off (0).
    MasterLimiter,
    /// A parameter of a track's subtractive synth.
    Synth(TrackId, SynthParam),
    /// A parameter of one pad (by index) of a track's drum machine.
    Drum(TrackId, u8, DrumParam),
    /// A parameter of a track's sampler.
    Sampler(TrackId, SamplerParam),
}

/// A parameter of the sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamplerParam {
    /// The note that plays the sample at its own pitch.
    Root,
    /// Fine tuning, in semitones.
    Tune,
    /// Output gain, in decibels.
    Gain,
    /// Fade-in, in milliseconds.
    Attack,
    /// Fade-out after the note, in milliseconds.
    Release,
}

/// A parameter of a drum machine pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrumParam {
    /// Level, in decibels.
    Level,
    /// Tuning, in semitones.
    Tune,
    /// Length, as a factor of the sound's natural decay.
    Decay,
}

/// A parameter of the subtractive synth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynthParam {
    /// Oscillator waveform (a choice).
    Waveform,
    /// Octave transpose.
    Octave,
    /// Detune, in cents.
    Detune,
    /// Square-wave pulse width.
    PulseWidth,
    /// Filter response (a choice).
    FilterKind,
    /// Filter cutoff, in hertz.
    Cutoff,
    /// Filter resonance.
    Resonance,
    /// Filter-envelope amount.
    EnvAmount,
    /// Amplitude envelope attack, in milliseconds.
    AmpAttack,
    /// Amplitude envelope decay, in milliseconds.
    AmpDecay,
    /// Amplitude envelope sustain level.
    AmpSustain,
    /// Amplitude envelope release, in milliseconds.
    AmpRelease,
    /// Filter envelope attack, in milliseconds.
    FilterAttack,
    /// Filter envelope decay, in milliseconds.
    FilterDecay,
    /// Filter envelope sustain level.
    FilterSustain,
    /// Filter envelope release, in milliseconds.
    FilterRelease,
    /// Output gain, in decibels.
    Gain,
    /// Maximum simultaneous voices.
    Voices,
}

/// How a parameter's value maps to a control's travel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    /// Even steps across the range.
    Linear,
    /// Logarithmic: equal travel multiplies the value by the same factor. `min` must be > 0.
    Log,
    /// Logarithmic in `value + 1`, for times that start at 0.
    Time,
}

/// Range, scale and default of a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    /// Smallest value.
    pub min: f64,
    /// Largest value.
    pub max: f64,
    /// Value a reset (double-click) returns to.
    pub default: f64,
    /// Mapping between value and travel.
    pub scale: Scale,
    /// Smallest change, or 0 for continuous. Choices and counts step by 1.
    pub step: f64,
    /// Whether the control draws from its centre (pan, detune).
    pub bipolar: bool,
}

impl Spec {
    const fn linear(min: f64, max: f64, default: f64) -> Self {
        Self {
            min,
            max,
            default,
            scale: Scale::Linear,
            step: 0.0,
            bipolar: false,
        }
    }

    const fn stepped(self, step: f64) -> Self {
        Self { step, ..self }
    }

    const fn bipolar(self) -> Self {
        Self {
            bipolar: true,
            ..self
        }
    }

    const fn scaled(self, scale: Scale) -> Self {
        Self { scale, ..self }
    }

    /// The control position, 0..=1, of a value.
    #[must_use]
    pub fn to_normalized(&self, value: f64) -> f64 {
        let value = value.clamp(self.min, self.max);
        let (lo, hi, v) = match self.scale {
            Scale::Linear => (self.min, self.max, value),
            Scale::Log => (self.min.ln(), self.max.ln(), value.ln()),
            Scale::Time => (
                (self.min + 1.0).ln(),
                (self.max + 1.0).ln(),
                (value + 1.0).ln(),
            ),
        };
        if hi > lo { (v - lo) / (hi - lo) } else { 0.0 }
    }

    /// The value at a control position, clamped to the range and rounded to the step.
    #[must_use]
    pub fn from_normalized(&self, position: f64) -> f64 {
        let n = position.clamp(0.0, 1.0);
        // The ends are exact: log and exp would land a rounding error short of them.
        if n <= 0.0 {
            return self.quantize(self.min);
        }
        if n >= 1.0 {
            return self.quantize(self.max);
        }
        let value = match self.scale {
            Scale::Linear => self.min + n * (self.max - self.min),
            Scale::Log => (self.min.ln() + n * (self.max.ln() - self.min.ln())).exp(),
            Scale::Time => {
                let (lo, hi) = ((self.min + 1.0).ln(), (self.max + 1.0).ln());
                (lo + n * (hi - lo)).exp() - 1.0
            }
        };
        self.quantize(value)
    }

    /// Clamps a value to the range and rounds it to the step.
    #[must_use]
    pub fn quantize(&self, value: f64) -> f64 {
        let value = if self.step > 0.0 {
            (value / self.step).round() * self.step
        } else {
            value
        };
        value.clamp(self.min, self.max)
    }

    /// Number of choices for a stepped parameter, or `None` for a continuous one.
    #[must_use]
    pub fn choices(&self) -> Option<usize> {
        (self.step > 0.0).then(|| ((self.max - self.min) / self.step).round() as usize + 1)
    }
}

/// A parameter could not be read or written: its track, or its instrument, is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("parameter {0:?} does not exist in the project")]
pub struct MissingParam(pub Param);

const WAVEFORMS: [Waveform; 4] = [
    Waveform::Sine,
    Waveform::Saw,
    Waveform::Square,
    Waveform::Triangle,
];
const FILTER_KINDS: [FilterKind; 3] = [
    FilterKind::LowPass,
    FilterKind::BandPass,
    FilterKind::HighPass,
];

impl Param {
    /// Range, scale and default.
    #[must_use]
    pub fn spec(&self) -> Spec {
        let defaults = SubtractiveSettings::default();
        let time =
            |default: f32| Spec::linear(0.0, 20_000.0, f64::from(default)).scaled(Scale::Time);
        match self {
            // Faders cover -60..=+6 dB: below -60 is inaudible, and +6 leaves headroom.
            Self::TrackVolume(_) => Spec::linear(-60.0, 6.0, 0.0),
            Self::MasterVolume => Spec::linear(-60.0, 6.0, -3.0),
            Self::TrackPan(_) => Spec::linear(-1.0, 1.0, 0.0).bipolar(),
            Self::MasterLimiter => Spec::linear(0.0, 1.0, 1.0).stepped(1.0),
            Self::Synth(_, param) => match param {
                SynthParam::Waveform => Spec::linear(0.0, 3.0, 1.0).stepped(1.0),
                SynthParam::Octave => Spec::linear(-4.0, 4.0, 0.0).stepped(1.0).bipolar(),
                SynthParam::Detune => Spec::linear(-100.0, 100.0, 0.0).bipolar(),
                SynthParam::PulseWidth => Spec::linear(0.05, 0.95, 0.5),
                SynthParam::FilterKind => Spec::linear(0.0, 2.0, 0.0).stepped(1.0),
                SynthParam::Cutoff => {
                    Spec::linear(20.0, 20_000.0, f64::from(defaults.filter.cutoff_hz))
                        .scaled(Scale::Log)
                }
                SynthParam::Resonance => {
                    Spec::linear(0.1, 10.0, f64::from(defaults.filter.resonance)).scaled(Scale::Log)
                }
                SynthParam::EnvAmount => {
                    Spec::linear(-1.0, 1.0, f64::from(defaults.filter.env_amount)).bipolar()
                }
                SynthParam::AmpAttack => time(defaults.amp_envelope.attack_ms),
                SynthParam::AmpDecay => time(defaults.amp_envelope.decay_ms),
                SynthParam::AmpSustain => {
                    Spec::linear(0.0, 1.0, f64::from(defaults.amp_envelope.sustain))
                }
                SynthParam::AmpRelease => time(defaults.amp_envelope.release_ms),
                SynthParam::FilterAttack => time(defaults.filter_envelope.attack_ms),
                SynthParam::FilterDecay => time(defaults.filter_envelope.decay_ms),
                SynthParam::FilterSustain => {
                    Spec::linear(0.0, 1.0, f64::from(defaults.filter_envelope.sustain))
                }
                SynthParam::FilterRelease => time(defaults.filter_envelope.release_ms),
                SynthParam::Gain => Spec::linear(-60.0, 12.0, f64::from(defaults.gain_db)),
                SynthParam::Voices => {
                    Spec::linear(1.0, 64.0, f64::from(defaults.polyphony)).stepped(1.0)
                }
            },
            Self::Sampler(_, param) => match param {
                SamplerParam::Root => Spec::linear(0.0, 127.0, 60.0).stepped(1.0),
                SamplerParam::Tune => Spec::linear(-24.0, 24.0, 0.0).stepped(0.01).bipolar(),
                SamplerParam::Gain => Spec::linear(-60.0, 12.0, 0.0),
                SamplerParam::Attack => time(0.0),
                SamplerParam::Release => time(80.0),
            },
            Self::Drum(_, _, param) => match param {
                DrumParam::Level => Spec::linear(-60.0, 12.0, 0.0),
                DrumParam::Tune => Spec::linear(-24.0, 24.0, 0.0).stepped(0.1).bipolar(),
                DrumParam::Decay => Spec::linear(0.1, 4.0, 1.0).scaled(Scale::Log),
            },
        }
    }

    /// Name for undo labels and tooltips.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::TrackVolume(_) => "Set Track Volume",
            Self::TrackPan(_) => "Set Track Pan",
            Self::MasterVolume => "Set Master Volume",
            Self::MasterLimiter => "Toggle Master Limiter",
            Self::Synth(_, param) => match param {
                SynthParam::Waveform => "Set Waveform",
                SynthParam::Octave => "Set Octave",
                SynthParam::Detune => "Set Detune",
                SynthParam::PulseWidth => "Set Pulse Width",
                SynthParam::FilterKind => "Set Filter Type",
                SynthParam::Cutoff => "Set Cutoff",
                SynthParam::Resonance => "Set Resonance",
                SynthParam::EnvAmount => "Set Filter Env Amount",
                SynthParam::AmpAttack => "Set Amp Attack",
                SynthParam::AmpDecay => "Set Amp Decay",
                SynthParam::AmpSustain => "Set Amp Sustain",
                SynthParam::AmpRelease => "Set Amp Release",
                SynthParam::FilterAttack => "Set Filter Attack",
                SynthParam::FilterDecay => "Set Filter Decay",
                SynthParam::FilterSustain => "Set Filter Sustain",
                SynthParam::FilterRelease => "Set Filter Release",
                SynthParam::Gain => "Set Synth Gain",
                SynthParam::Voices => "Set Voices",
            },
            Self::Sampler(_, param) => match param {
                SamplerParam::Root => "Set Root Note",
                SamplerParam::Tune => "Set Sampler Tune",
                SamplerParam::Gain => "Set Sampler Gain",
                SamplerParam::Attack => "Set Sampler Attack",
                SamplerParam::Release => "Set Sampler Release",
            },
            Self::Drum(_, _, param) => match param {
                DrumParam::Level => "Set Pad Level",
                DrumParam::Tune => "Set Pad Tune",
                DrumParam::Decay => "Set Pad Decay",
            },
        }
    }

    /// The current value.
    ///
    /// # Errors
    ///
    /// Returns an error if the parameter's track or instrument is not in the project.
    pub fn get(&self, project: &Project) -> Result<f64, MissingParam> {
        let missing = || MissingParam(*self);
        Ok(match *self {
            Self::TrackVolume(track) => {
                f64::from(project.track(track).ok_or_else(missing)?.volume_db)
            }
            Self::TrackPan(track) => f64::from(project.track(track).ok_or_else(missing)?.pan),
            Self::MasterVolume => f64::from(project.master.volume_db),
            Self::MasterLimiter => f64::from(u8::from(project.master.limiter_enabled)),
            Self::Synth(track, param) => {
                let Some(Instrument::Subtractive(s)) =
                    project.track(track).and_then(|t| t.instrument.as_ref())
                else {
                    return Err(missing());
                };
                synth_get(s, param)
            }
            Self::Sampler(track, param) => {
                let Some(Instrument::Sampler(s)) =
                    project.track(track).and_then(|t| t.instrument.as_ref())
                else {
                    return Err(missing());
                };
                match param {
                    SamplerParam::Root => f64::from(s.root),
                    SamplerParam::Tune => f64::from(s.tune),
                    SamplerParam::Gain => f64::from(s.gain_db),
                    SamplerParam::Attack => f64::from(s.attack_ms),
                    SamplerParam::Release => f64::from(s.release_ms),
                }
            }
            Self::Drum(track, pad, param) => {
                let pad = drum_pad(project, track, pad).ok_or_else(missing)?;
                f64::from(match param {
                    DrumParam::Level => pad.level_db,
                    DrumParam::Tune => pad.tune,
                    DrumParam::Decay => pad.decay,
                })
            }
        })
    }

    /// Sets the value, clamped to the range (and to the project's Nyquist for the cutoff).
    ///
    /// # Errors
    ///
    /// Returns an error, changing nothing, if the parameter's track or instrument is gone.
    pub fn set(&self, project: &mut Project, value: f64) -> Result<(), MissingParam> {
        let missing = MissingParam(*self);
        let value = self.spec().quantize(value);
        match *self {
            Self::TrackVolume(track) => {
                project.track_mut(track).ok_or(missing)?.volume_db = value as f32;
            }
            Self::TrackPan(track) => project.track_mut(track).ok_or(missing)?.pan = value as f32,
            Self::MasterVolume => project.master.volume_db = value as f32,
            Self::MasterLimiter => project.master.limiter_enabled = value >= 0.5,
            Self::Synth(track, param) => {
                let nyquist = project.sample_rate.nyquist();
                let Some(Instrument::Subtractive(s)) =
                    project.track_mut(track).and_then(|t| t.instrument.as_mut())
                else {
                    return Err(missing);
                };
                let value = if param == SynthParam::Cutoff {
                    value.min(nyquist)
                } else {
                    value
                };
                synth_set(s, param, value);
            }
            Self::Sampler(track, param) => {
                let Some(Instrument::Sampler(s)) =
                    project.track_mut(track).and_then(|t| t.instrument.as_mut())
                else {
                    return Err(missing);
                };
                let v = value as f32;
                match param {
                    SamplerParam::Root => s.root = value.round().clamp(0.0, 127.0) as u8,
                    SamplerParam::Tune => s.tune = v,
                    SamplerParam::Gain => s.gain_db = v,
                    SamplerParam::Attack => s.attack_ms = v,
                    SamplerParam::Release => s.release_ms = v,
                }
            }
            Self::Drum(track, pad, param) => {
                let pad = drum_pad_mut(project, track, pad).ok_or(missing)?;
                let value = value as f32;
                match param {
                    DrumParam::Level => pad.level_db = value,
                    DrumParam::Tune => pad.tune = value,
                    DrumParam::Decay => pad.decay = value,
                }
            }
        }
        Ok(())
    }
}

fn drum_pad(project: &Project, track: TrackId, pad: u8) -> Option<&DrumPad> {
    match project.track(track)?.instrument.as_ref()? {
        Instrument::Drums(drums) => drums.pads.get(usize::from(pad)),
        Instrument::Subtractive(_) | Instrument::Sampler(_) => None,
    }
}

fn drum_pad_mut(project: &mut Project, track: TrackId, pad: u8) -> Option<&mut DrumPad> {
    match project.track_mut(track)?.instrument.as_mut()? {
        Instrument::Drums(drums) => drums.pads.get_mut(usize::from(pad)),
        Instrument::Subtractive(_) | Instrument::Sampler(_) => None,
    }
}

fn synth_get(s: &SubtractiveSettings, param: SynthParam) -> f64 {
    let (osc, filter) = (&s.oscillator, &s.filter);
    let (amp, fenv) = (&s.amp_envelope, &s.filter_envelope);
    match param {
        SynthParam::Waveform => WAVEFORMS
            .iter()
            .position(|w| *w == osc.waveform)
            .unwrap_or(0) as f64,
        SynthParam::Octave => f64::from(osc.octave),
        SynthParam::Detune => f64::from(osc.detune_cents),
        SynthParam::PulseWidth => f64::from(osc.pulse_width),
        SynthParam::FilterKind => FILTER_KINDS
            .iter()
            .position(|k| *k == filter.kind)
            .unwrap_or(0) as f64,
        SynthParam::Cutoff => f64::from(filter.cutoff_hz),
        SynthParam::Resonance => f64::from(filter.resonance),
        SynthParam::EnvAmount => f64::from(filter.env_amount),
        SynthParam::AmpAttack => f64::from(amp.attack_ms),
        SynthParam::AmpDecay => f64::from(amp.decay_ms),
        SynthParam::AmpSustain => f64::from(amp.sustain),
        SynthParam::AmpRelease => f64::from(amp.release_ms),
        SynthParam::FilterAttack => f64::from(fenv.attack_ms),
        SynthParam::FilterDecay => f64::from(fenv.decay_ms),
        SynthParam::FilterSustain => f64::from(fenv.sustain),
        SynthParam::FilterRelease => f64::from(fenv.release_ms),
        SynthParam::Gain => f64::from(s.gain_db),
        SynthParam::Voices => f64::from(s.polyphony),
    }
}

fn synth_set(s: &mut SubtractiveSettings, param: SynthParam, value: f64) {
    let v = value as f32;
    let index = value.round() as usize;
    match param {
        SynthParam::Waveform => s.oscillator.waveform = WAVEFORMS[index.min(WAVEFORMS.len() - 1)],
        SynthParam::Octave => s.oscillator.octave = value.round() as i8,
        SynthParam::Detune => s.oscillator.detune_cents = v,
        SynthParam::PulseWidth => s.oscillator.pulse_width = v,
        SynthParam::FilterKind => {
            s.filter.kind = FILTER_KINDS[index.min(FILTER_KINDS.len() - 1)];
        }
        SynthParam::Cutoff => s.filter.cutoff_hz = v,
        SynthParam::Resonance => s.filter.resonance = v,
        SynthParam::EnvAmount => s.filter.env_amount = v,
        SynthParam::AmpAttack => s.amp_envelope.attack_ms = v,
        SynthParam::AmpDecay => s.amp_envelope.decay_ms = v,
        SynthParam::AmpSustain => s.amp_envelope.sustain = v,
        SynthParam::AmpRelease => s.amp_envelope.release_ms = v,
        SynthParam::FilterAttack => s.filter_envelope.attack_ms = v,
        SynthParam::FilterDecay => s.filter_envelope.decay_ms = v,
        SynthParam::FilterSustain => s.filter_envelope.sustain = v,
        SynthParam::FilterRelease => s.filter_envelope.release_ms = v,
        SynthParam::Gain => s.gain_db = v,
        SynthParam::Voices => s.polyphony = value.round() as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SampleRate, Tempo, demo_project, validation::validate_project};

    const ALL_SYNTH: [SynthParam; 18] = [
        SynthParam::Waveform,
        SynthParam::Octave,
        SynthParam::Detune,
        SynthParam::PulseWidth,
        SynthParam::FilterKind,
        SynthParam::Cutoff,
        SynthParam::Resonance,
        SynthParam::EnvAmount,
        SynthParam::AmpAttack,
        SynthParam::AmpDecay,
        SynthParam::AmpSustain,
        SynthParam::AmpRelease,
        SynthParam::FilterAttack,
        SynthParam::FilterDecay,
        SynthParam::FilterSustain,
        SynthParam::FilterRelease,
        SynthParam::Gain,
        SynthParam::Voices,
    ];

    fn project() -> Project {
        demo_project(
            "Params",
            SampleRate::new(48_000).unwrap(),
            Tempo::new(120.0).unwrap(),
        )
    }

    fn all_params(project: &Project) -> Vec<Param> {
        let track = project.tracks[0].id;
        let mut params = vec![
            Param::TrackVolume(track),
            Param::TrackPan(track),
            Param::MasterVolume,
            Param::MasterLimiter,
        ];
        params.extend(ALL_SYNTH.iter().map(|p| Param::Synth(track, *p)));
        params
    }

    #[test]
    fn normalised_positions_round_trip() {
        for param in all_params(&project()) {
            let spec = param.spec();
            for value in [spec.min, spec.default, spec.max] {
                let back = spec.from_normalized(spec.to_normalized(value));
                assert!(
                    (back - spec.quantize(value)).abs() < 1e-6 * spec.max.abs().max(1.0),
                    "{param:?}: {value} came back as {back}"
                );
            }
            assert_eq!(spec.from_normalized(-1.0), spec.min, "{param:?}");
            assert_eq!(spec.from_normalized(2.0), spec.max, "{param:?}");
        }
    }

    #[test]
    fn log_scales_put_the_geometric_middle_at_half_travel() {
        let spec = Param::Synth(TrackId::new(1), SynthParam::Cutoff).spec();
        let middle = spec.from_normalized(0.5);
        assert!(
            (middle - (20.0f64 * 20_000.0).sqrt()).abs() < 0.01,
            "{middle}"
        );
    }

    #[test]
    fn every_value_in_range_keeps_the_project_valid() {
        let mut project = project();
        for param in all_params(&project) {
            let spec = param.spec();
            for n in [0.0, 0.25, 0.5, 0.75, 1.0] {
                param.set(&mut project, spec.from_normalized(n)).unwrap();
                validate_project(&project).unwrap_or_else(|e| panic!("{param:?} at {n}: {e}"));
                let read = param.get(&project).unwrap();
                assert!(
                    (read - spec.from_normalized(n)).abs() < 1e-3 * spec.max.abs().max(1.0),
                    "{param:?} at {n}: read back {read}"
                );
            }
        }
    }

    #[test]
    fn choices_step_and_clamp() {
        let mut project = project();
        let track = project.tracks[0].id;
        let wave = Param::Synth(track, SynthParam::Waveform);
        assert_eq!(wave.spec().choices(), Some(4));
        wave.set(&mut project, 2.4).unwrap();
        assert_eq!(wave.get(&project).unwrap(), 2.0);
        wave.set(&mut project, 99.0).unwrap();
        assert_eq!(wave.get(&project).unwrap(), 3.0);
        assert_eq!(Param::TrackVolume(track).spec().choices(), None);
    }

    #[test]
    fn missing_tracks_are_reported() {
        let mut project = project();
        let gone = Param::TrackVolume(TrackId::new(9_999));
        assert_eq!(gone.get(&project), Err(MissingParam(gone)));
        assert_eq!(gone.set(&mut project, 0.0), Err(MissingParam(gone)));
    }
}
