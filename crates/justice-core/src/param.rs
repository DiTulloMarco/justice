//! Adjustable values: every knob, fader and selector edits a [`Param`].
//!
//! A [`Param`] names one value in a [`Project`] and knows its [`Spec`]: range, scale, default
//! and whether it steps. Controls work in a normalised 0..=1 position so that a drag feels the
//! same on a log-scaled cutoff and a linear pan; [`Spec::to_normalized`] and
//! [`Spec::from_normalized`] convert. Edits go through [`crate::Edit::SetParam`], so every
//! parameter change is undoable in the same way.

use crate::{
    DrumPad, EffectId, EffectKind, FilterKind, Instrument, Project, SubtractiveSettings, TrackId,
    Waveform,
};
use justice_i18n::control;

/// One adjustable value in a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    /// A track's volume, in decibels.
    TrackVolume(TrackId),
    /// A track's pan, -1 (left) to 1 (right).
    TrackPan(TrackId),
    /// The level of a track's send to a return track, in decibels (the track, the return).
    Send(TrackId, TrackId),
    /// The master volume, in decibels.
    MasterVolume,
    /// The master limiter, on (1) or off (0).
    MasterLimiter,
    /// The true peak the master limiter keeps the mix under, in decibels.
    MasterCeiling,
    /// A parameter of a track's subtractive synth.
    Synth(TrackId, SynthParam),
    /// A parameter of one pad (by index) of a track's drum machine.
    Drum(TrackId, u8, DrumParam),
    /// A parameter of a track's sampler.
    Sampler(TrackId, SamplerParam),
    /// A setting of a track's piano.
    Piano(TrackId, PianoParam),
    /// A setting of an effect in a track's chain.
    Effect(TrackId, EffectId, EffectParam),
    /// A hosted plug-in's parameter, by the plug-in's own id: on the track's instrument
    /// (`None`) or one of its effects. Its value is normalized, 0..=1, and lives in the
    /// plug-in, not the project: [`Param::get`] cannot read it and [`Param::set`] leaves
    /// the project alone (the host sends it to the plug-in).
    Plugin(TrackId, Option<EffectId>, u32),
}

/// A setting of the piano.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PianoParam {
    Tone,
    Decay,
    Release,
    Gain,
}

impl PianoParam {
    /// Every piano setting.
    pub const ALL: [Self; 4] = [Self::Tone, Self::Decay, Self::Release, Self::Gain];
}

/// A setting of an effect. Each effect has its own; [`EffectParam::Enabled`] is everyone's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectParam {
    Enabled,
    EqLowGain,
    EqLowFreq,
    EqMidGain,
    EqMidFreq,
    EqMidQ,
    EqHighGain,
    EqHighFreq,
    EqLowCut,
    EqHighCut,
    EqBell1Gain,
    EqBell1Freq,
    EqBell1Q,
    EqBell2Gain,
    EqBell2Freq,
    EqBell2Q,
    EqBell3Gain,
    EqBell3Freq,
    EqBell3Q,
    CompThreshold,
    CompRatio,
    CompAttack,
    CompRelease,
    CompMakeup,
    DelayTime,
    DelayFeedback,
    DelayMix,
    DelayPingPong,
    ReverbSize,
    ReverbDamping,
    ReverbPredelay,
    ReverbMix,
    FilterType,
    FilterCutoff,
    FilterResonance,
    FilterMix,
    SaturationDrive,
    SaturationOutput,
    SaturationMix,
    ChorusRate,
    ChorusDepth,
    ChorusMix,
}

impl EffectParam {
    /// The settings an effect of `kind` has, besides [`EffectParam::Enabled`].
    #[must_use]
    pub const fn of(kind: &EffectKind) -> &'static [Self] {
        match kind {
            EffectKind::Eq(_) => &[
                Self::EqLowGain,
                Self::EqLowFreq,
                Self::EqMidGain,
                Self::EqMidFreq,
                Self::EqMidQ,
                Self::EqHighGain,
                Self::EqHighFreq,
                Self::EqLowCut,
                Self::EqHighCut,
                Self::EqBell1Gain,
                Self::EqBell1Freq,
                Self::EqBell1Q,
                Self::EqBell2Gain,
                Self::EqBell2Freq,
                Self::EqBell2Q,
                Self::EqBell3Gain,
                Self::EqBell3Freq,
                Self::EqBell3Q,
            ],
            EffectKind::Compressor(_) => &[
                Self::CompThreshold,
                Self::CompRatio,
                Self::CompAttack,
                Self::CompRelease,
                Self::CompMakeup,
            ],
            EffectKind::Delay(_) => &[
                Self::DelayTime,
                Self::DelayFeedback,
                Self::DelayMix,
                Self::DelayPingPong,
            ],
            EffectKind::Reverb(_) => &[
                Self::ReverbSize,
                Self::ReverbDamping,
                Self::ReverbPredelay,
                Self::ReverbMix,
            ],
            EffectKind::Filter(_) => &[
                Self::FilterType,
                Self::FilterCutoff,
                Self::FilterResonance,
                Self::FilterMix,
            ],
            EffectKind::Saturation(_) => &[
                Self::SaturationDrive,
                Self::SaturationOutput,
                Self::SaturationMix,
            ],
            EffectKind::Chorus(_) => &[Self::ChorusRate, Self::ChorusDepth, Self::ChorusMix],
            // A plugin's parameters are its own, saved in its state.
            EffectKind::Plugin(_) => &[],
        }
    }

    fn spec(self) -> Spec {
        let gain = || Spec::linear(-18.0, 18.0, 0.0).bipolar();
        let hz =
            |min: f64, max: f64, default: f64| Spec::linear(min, max, default).scaled(Scale::Log);
        match self {
            Self::Enabled | Self::DelayPingPong => Spec::linear(0.0, 1.0, 1.0).stepped(1.0),
            Self::EqLowGain
            | Self::EqMidGain
            | Self::EqHighGain
            | Self::EqBell1Gain
            | Self::EqBell2Gain
            | Self::EqBell3Gain => gain(),
            Self::EqLowCut => hz(20.0, 2_000.0, 20.0),
            Self::EqHighCut => hz(1_000.0, 20_000.0, 20_000.0),
            Self::EqBell1Freq => hz(20.0, 20_000.0, 250.0),
            Self::EqBell2Freq => hz(20.0, 20_000.0, 500.0),
            Self::EqBell3Freq => hz(20.0, 20_000.0, 2_500.0),
            Self::EqLowFreq => hz(30.0, 1_000.0, 120.0),
            Self::EqMidFreq => hz(100.0, 10_000.0, 1_000.0),
            Self::EqMidQ | Self::EqBell1Q | Self::EqBell2Q | Self::EqBell3Q => hz(0.3, 8.0, 1.0),
            Self::EqHighFreq => hz(1_000.0, 18_000.0, 6_000.0),
            Self::CompThreshold => Spec::linear(-60.0, 0.0, -18.0),
            Self::CompRatio => hz(1.0, 20.0, 4.0),
            Self::CompAttack => hz(0.1, 200.0, 10.0),
            Self::CompRelease => hz(5.0, 2_000.0, 120.0),
            Self::CompMakeup => Spec::linear(0.0, 24.0, 0.0),
            Self::DelayTime => hz(1.0, 2_000.0, 375.0),
            Self::DelayFeedback => Spec::linear(0.0, 0.95, 0.35),
            Self::DelayMix | Self::ReverbMix => Spec::linear(0.0, 1.0, 0.25),
            Self::ReverbSize => Spec::linear(0.0, 1.0, 0.6),
            Self::ReverbDamping => Spec::linear(0.0, 1.0, 0.4),
            Self::ReverbPredelay => Spec::linear(0.0, 200.0, 10.0),
            Self::FilterType => Spec::linear(0.0, 2.0, 0.0).stepped(1.0),
            Self::FilterCutoff => hz(20.0, 20_000.0, 2_000.0),
            Self::FilterResonance => hz(0.5, 12.0, 0.707),
            Self::FilterMix | Self::SaturationMix => Spec::linear(0.0, 1.0, 1.0),
            Self::SaturationDrive => Spec::linear(0.0, 36.0, 6.0),
            Self::SaturationOutput => Spec::linear(-24.0, 12.0, 0.0),
            Self::ChorusRate => hz(0.05, 5.0, 0.8),
            Self::ChorusDepth | Self::ChorusMix => Spec::linear(0.0, 1.0, 0.5),
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Enabled => control("Toggle Effect"),
            Self::EqLowGain => control("Set EQ Low Gain"),
            Self::EqLowFreq => control("Set EQ Low Frequency"),
            Self::EqMidGain => control("Set EQ Mid Gain"),
            Self::EqMidFreq => control("Set EQ Mid Frequency"),
            Self::EqMidQ => control("Set EQ Mid Width"),
            Self::EqHighGain => control("Set EQ High Gain"),
            Self::EqHighFreq => control("Set EQ High Frequency"),
            Self::EqLowCut => control("Set EQ Low Cut"),
            Self::EqHighCut => control("Set EQ High Cut"),
            Self::EqBell1Gain => control("Set EQ Bell 1 Gain"),
            Self::EqBell1Freq => control("Set EQ Bell 1 Frequency"),
            Self::EqBell1Q => control("Set EQ Bell 1 Width"),
            Self::EqBell2Gain => control("Set EQ Bell 2 Gain"),
            Self::EqBell2Freq => control("Set EQ Bell 2 Frequency"),
            Self::EqBell2Q => control("Set EQ Bell 2 Width"),
            Self::EqBell3Gain => control("Set EQ Bell 3 Gain"),
            Self::EqBell3Freq => control("Set EQ Bell 3 Frequency"),
            Self::EqBell3Q => control("Set EQ Bell 3 Width"),
            Self::CompThreshold => control("Set Threshold"),
            Self::CompRatio => control("Set Ratio"),
            Self::CompAttack => control("Set Compressor Attack"),
            Self::CompRelease => control("Set Compressor Release"),
            Self::CompMakeup => control("Set Makeup Gain"),
            Self::DelayTime => control("Set Delay Time"),
            Self::DelayFeedback => control("Set Feedback"),
            Self::DelayMix => control("Set Delay Mix"),
            Self::DelayPingPong => control("Toggle Ping-Pong"),
            Self::ReverbSize => control("Set Reverb Size"),
            Self::ReverbDamping => control("Set Damping"),
            Self::ReverbPredelay => control("Set Pre-delay"),
            Self::ReverbMix => control("Set Reverb Mix"),
            Self::FilterType => control("Set Filter Type"),
            Self::FilterCutoff => control("Set Filter Cutoff"),
            Self::FilterResonance => control("Set Filter Resonance"),
            Self::FilterMix => control("Set Filter Mix"),
            Self::SaturationDrive => control("Set Drive"),
            Self::SaturationOutput => control("Set Saturation Output"),
            Self::SaturationMix => control("Set Saturation Mix"),
            Self::ChorusRate => control("Set Chorus Rate"),
            Self::ChorusDepth => control("Set Chorus Depth"),
            Self::ChorusMix => control("Set Chorus Mix"),
        }
    }
}

/// The value of an effect setting, if the effect has it.
fn effect_field(kind: &mut EffectKind, param: EffectParam) -> Option<&mut f32> {
    use EffectParam as E;
    Some(match (kind, param) {
        (EffectKind::Eq(s), E::EqLowGain) => &mut s.low_gain_db,
        (EffectKind::Eq(s), E::EqLowFreq) => &mut s.low_hz,
        (EffectKind::Eq(s), E::EqMidGain) => &mut s.mid_gain_db,
        (EffectKind::Eq(s), E::EqMidFreq) => &mut s.mid_hz,
        (EffectKind::Eq(s), E::EqMidQ) => &mut s.mid_q,
        (EffectKind::Eq(s), E::EqHighGain) => &mut s.high_gain_db,
        (EffectKind::Eq(s), E::EqHighFreq) => &mut s.high_hz,
        (EffectKind::Eq(s), E::EqLowCut) => &mut s.low_cut_hz,
        (EffectKind::Eq(s), E::EqHighCut) => &mut s.high_cut_hz,
        (EffectKind::Eq(s), E::EqBell1Gain) => &mut s.bells[0].gain_db,
        (EffectKind::Eq(s), E::EqBell1Freq) => &mut s.bells[0].hz,
        (EffectKind::Eq(s), E::EqBell1Q) => &mut s.bells[0].q,
        (EffectKind::Eq(s), E::EqBell2Gain) => &mut s.bells[1].gain_db,
        (EffectKind::Eq(s), E::EqBell2Freq) => &mut s.bells[1].hz,
        (EffectKind::Eq(s), E::EqBell2Q) => &mut s.bells[1].q,
        (EffectKind::Eq(s), E::EqBell3Gain) => &mut s.bells[2].gain_db,
        (EffectKind::Eq(s), E::EqBell3Freq) => &mut s.bells[2].hz,
        (EffectKind::Eq(s), E::EqBell3Q) => &mut s.bells[2].q,
        (EffectKind::Compressor(s), E::CompThreshold) => &mut s.threshold_db,
        (EffectKind::Compressor(s), E::CompRatio) => &mut s.ratio,
        (EffectKind::Compressor(s), E::CompAttack) => &mut s.attack_ms,
        (EffectKind::Compressor(s), E::CompRelease) => &mut s.release_ms,
        (EffectKind::Compressor(s), E::CompMakeup) => &mut s.makeup_db,
        (EffectKind::Delay(s), E::DelayTime) => &mut s.time_ms,
        (EffectKind::Delay(s), E::DelayFeedback) => &mut s.feedback,
        (EffectKind::Delay(s), E::DelayMix) => &mut s.mix,
        (EffectKind::Reverb(s), E::ReverbSize) => &mut s.size,
        (EffectKind::Reverb(s), E::ReverbDamping) => &mut s.damping,
        (EffectKind::Reverb(s), E::ReverbPredelay) => &mut s.predelay_ms,
        (EffectKind::Reverb(s), E::ReverbMix) => &mut s.mix,
        (EffectKind::Filter(s), E::FilterCutoff) => &mut s.cutoff_hz,
        (EffectKind::Filter(s), E::FilterResonance) => &mut s.resonance,
        (EffectKind::Filter(s), E::FilterMix) => &mut s.mix,
        (EffectKind::Saturation(s), E::SaturationDrive) => &mut s.drive_db,
        (EffectKind::Saturation(s), E::SaturationOutput) => &mut s.output_db,
        (EffectKind::Saturation(s), E::SaturationMix) => &mut s.mix,
        (EffectKind::Chorus(s), E::ChorusRate) => &mut s.rate_hz,
        (EffectKind::Chorus(s), E::ChorusDepth) => &mut s.depth,
        (EffectKind::Chorus(s), E::ChorusMix) => &mut s.mix,
        _ => return None,
    })
}

/// The smallest part of a sample between the sampler's start and end, as a fraction.
const MIN_SPAN: f32 = 0.005;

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
    /// Where notes start in the sample, as a fraction of its length.
    Start,
    /// Where notes stop in the sample, as a fraction of its length.
    End,
    /// The lowest note that plays the sample.
    LowKey,
    /// The highest note that plays the sample.
    HighKey,
    /// How readily a rise in level starts a slice.
    Sensitivity,
    /// How many equal slices.
    Slices,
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
    /// Position in the stereo field.
    Pan,
}

impl DrumParam {
    /// Every pad parameter, in the order the drum editor shows them.
    pub const ALL: [Self; 4] = [Self::Level, Self::Pan, Self::Tune, Self::Decay];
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
            Self::Send(..) => Spec::linear(
                f64::from(crate::SEND_OFF_DB),
                f64::from(crate::SEND_MAX_DB),
                f64::from(crate::SEND_OFF_DB),
            ),
            Self::MasterLimiter => Spec::linear(0.0, 1.0, 1.0).stepped(1.0),
            Self::MasterCeiling => Spec::linear(-12.0, 0.0, f64::from(crate::LIMITER_CEILING_DB)),
            Self::Plugin(..) => Spec::linear(0.0, 1.0, 0.0),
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
                SamplerParam::Start => Spec::linear(0.0, 1.0, 0.0),
                SamplerParam::End => Spec::linear(0.0, 1.0, 1.0),
                SamplerParam::LowKey => Spec::linear(0.0, 127.0, 0.0).stepped(1.0),
                SamplerParam::HighKey => Spec::linear(0.0, 127.0, 127.0).stepped(1.0),
                SamplerParam::Sensitivity => Spec::linear(0.0, 1.0, 0.5),
                SamplerParam::Slices => {
                    Spec::linear(2.0, crate::MAX_SLICES as f64, 8.0).stepped(1.0)
                }
            },
            Self::Piano(_, param) => match param {
                PianoParam::Tone => Spec::linear(-1.0, 1.0, 0.0).bipolar(),
                PianoParam::Decay => Spec::linear(0.2, 3.0, 1.0).scaled(Scale::Log),
                PianoParam::Release => Spec::linear(20.0, 2_000.0, 180.0).scaled(Scale::Log),
                PianoParam::Gain => Spec::linear(-60.0, 12.0, 0.0),
            },
            Self::Effect(_, _, param) => param.spec(),
            Self::Drum(_, _, param) => match param {
                DrumParam::Level => Spec::linear(-60.0, 12.0, 0.0),
                DrumParam::Tune => Spec::linear(-24.0, 24.0, 0.0).stepped(0.1).bipolar(),
                DrumParam::Decay => Spec::linear(0.1, 4.0, 1.0).scaled(Scale::Log),
                DrumParam::Pan => Spec::linear(-1.0, 1.0, 0.0).bipolar(),
            },
        }
    }

    /// Name for undo labels and tooltips.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::TrackVolume(_) => control("Set Track Volume"),
            Self::TrackPan(_) => control("Set Track Pan"),
            Self::Send(..) => control("Set Send Level"),
            Self::Plugin(..) => control("Set Plug-in Parameter"),
            Self::MasterVolume => control("Set Master Volume"),
            Self::MasterLimiter => control("Toggle Master Limiter"),
            Self::MasterCeiling => control("Set Limiter Ceiling"),
            Self::Synth(_, param) => match param {
                SynthParam::Waveform => control("Set Waveform"),
                SynthParam::Octave => control("Set Octave"),
                SynthParam::Detune => control("Set Detune"),
                SynthParam::PulseWidth => control("Set Pulse Width"),
                SynthParam::FilterKind => control("Set Filter Type"),
                SynthParam::Cutoff => control("Set Cutoff"),
                SynthParam::Resonance => control("Set Resonance"),
                SynthParam::EnvAmount => control("Set Filter Env Amount"),
                SynthParam::AmpAttack => control("Set Amp Attack"),
                SynthParam::AmpDecay => control("Set Amp Decay"),
                SynthParam::AmpSustain => control("Set Amp Sustain"),
                SynthParam::AmpRelease => control("Set Amp Release"),
                SynthParam::FilterAttack => control("Set Filter Attack"),
                SynthParam::FilterDecay => control("Set Filter Decay"),
                SynthParam::FilterSustain => control("Set Filter Sustain"),
                SynthParam::FilterRelease => control("Set Filter Release"),
                SynthParam::Gain => control("Set Synth Gain"),
                SynthParam::Voices => control("Set Voices"),
            },
            Self::Sampler(_, param) => match param {
                SamplerParam::Root => control("Set Root Note"),
                SamplerParam::Tune => control("Set Sampler Tune"),
                SamplerParam::Gain => control("Set Sampler Gain"),
                SamplerParam::Attack => control("Set Sampler Attack"),
                SamplerParam::Release => control("Set Sampler Release"),
                SamplerParam::Start => control("Set Sample Start"),
                SamplerParam::End => control("Set Sample End"),
                SamplerParam::LowKey => control("Set Lowest Key"),
                SamplerParam::HighKey => control("Set Highest Key"),
                SamplerParam::Sensitivity => control("Set Slice Sensitivity"),
                SamplerParam::Slices => control("Set Slice Count"),
            },
            Self::Piano(_, param) => match param {
                PianoParam::Tone => control("Set Piano Tone"),
                PianoParam::Decay => control("Set Piano Decay"),
                PianoParam::Release => control("Set Piano Release"),
                PianoParam::Gain => control("Set Piano Gain"),
            },
            Self::Effect(_, _, param) => param.label(),
            Self::Drum(_, _, param) => match param {
                DrumParam::Level => control("Set Pad Level"),
                DrumParam::Tune => control("Set Pad Tune"),
                DrumParam::Decay => control("Set Pad Decay"),
                DrumParam::Pan => control("Set Pad Pan"),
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
            // The value is the plug-in's own.
            Self::Plugin(..) => return Err(missing()),
            Self::TrackVolume(track) => {
                f64::from(project.track(track).ok_or_else(missing)?.volume_db)
            }
            Self::TrackPan(track) => f64::from(project.track(track).ok_or_else(missing)?.pan),
            Self::Send(track, to) => {
                f64::from(project.track(track).ok_or_else(missing)?.send_level(to))
            }
            Self::MasterVolume => f64::from(project.master.volume_db),
            Self::MasterLimiter => f64::from(u8::from(project.master.limiter_enabled)),
            Self::MasterCeiling => f64::from(project.master.limiter_ceiling_db),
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
                    SamplerParam::Start => f64::from(s.start),
                    SamplerParam::End => f64::from(s.end),
                    SamplerParam::LowKey => f64::from(s.low_key),
                    SamplerParam::HighKey => f64::from(s.high_key),
                    SamplerParam::Sensitivity => f64::from(s.slice_sensitivity),
                    SamplerParam::Slices => f64::from(s.slice_count),
                }
            }
            Self::Piano(track, param) => {
                let Some(Instrument::Piano(s)) =
                    project.track(track).and_then(|t| t.instrument.as_ref())
                else {
                    return Err(missing());
                };
                f64::from(match param {
                    PianoParam::Tone => s.tone,
                    PianoParam::Decay => s.decay,
                    PianoParam::Release => s.release_ms,
                    PianoParam::Gain => s.gain_db,
                })
            }
            Self::Effect(track, effect, param) => {
                let effect = project
                    .effects(track)
                    .and_then(|effects| effects.iter().find(|e| e.id == effect))
                    .ok_or_else(missing)?;
                match (param, &effect.kind) {
                    (EffectParam::Enabled, _) => f64::from(u8::from(effect.enabled)),
                    (EffectParam::DelayPingPong, EffectKind::Delay(s)) => {
                        f64::from(u8::from(s.ping_pong))
                    }
                    (EffectParam::FilterType, EffectKind::Filter(s)) => filter_index(s.kind),
                    _ => {
                        let mut kind = effect.kind.clone();
                        f64::from(*effect_field(&mut kind, param).ok_or_else(missing)?)
                    }
                }
            }
            Self::Drum(track, pad, param) => {
                let pad = drum_pad(project, track, pad).ok_or_else(missing)?;
                f64::from(match param {
                    DrumParam::Level => pad.level_db,
                    DrumParam::Tune => pad.tune,
                    DrumParam::Decay => pad.decay,
                    DrumParam::Pan => pad.pan,
                })
            }
        })
    }

    /// Its name for a lane or a menu: the undo label without "Set" ("Cutoff", "Track
    /// Volume"). Drum pads are numbered from one.
    #[must_use]
    pub fn name(&self) -> String {
        let label = self.label();
        let name = label
            .strip_prefix("Set ")
            .or_else(|| label.strip_prefix("Toggle "))
            .unwrap_or(label);
        match self {
            Self::Drum(_, pad, _) => format!("Pad {} {}", pad + 1, name.trim_start_matches("Pad ")),
            Self::Effect(_, _, EffectParam::Enabled) => "On/Off".to_owned(),
            _ => name.to_owned(),
        }
    }

    /// The track the parameter belongs to (none for the master's).
    #[must_use]
    pub fn track(&self) -> Option<TrackId> {
        match *self {
            Self::Effect(TrackId::MASTER, ..) | Self::Plugin(TrackId::MASTER, ..) => None,
            Self::TrackVolume(track)
            | Self::TrackPan(track)
            | Self::Send(track, _)
            | Self::Synth(track, _)
            | Self::Drum(track, _, _)
            | Self::Sampler(track, _)
            | Self::Piano(track, _)
            | Self::Effect(track, _, _)
            | Self::Plugin(track, _, _) => Some(track),
            Self::MasterVolume | Self::MasterLimiter | Self::MasterCeiling => None,
        }
    }

    /// The same parameter on another track (and with effects renumbered by `effect`), for a
    /// copy of a track.
    #[must_use]
    pub fn on_track(&self, to: TrackId, effect: impl Fn(EffectId) -> EffectId) -> Self {
        match *self {
            Self::TrackVolume(_) => Self::TrackVolume(to),
            Self::TrackPan(_) => Self::TrackPan(to),
            Self::Send(_, bus) => Self::Send(to, bus),
            Self::Synth(_, param) => Self::Synth(to, param),
            Self::Drum(_, pad, param) => Self::Drum(to, pad, param),
            Self::Sampler(_, param) => Self::Sampler(to, param),
            Self::Piano(_, param) => Self::Piano(to, param),
            Self::Effect(_, id, param) => Self::Effect(to, effect(id), param),
            Self::Plugin(_, device, id) => Self::Plugin(to, device.map(effect), id),
            Self::MasterVolume | Self::MasterLimiter | Self::MasterCeiling => *self,
        }
    }

    /// Sets the value, clamped to the range (and to the project's Nyquist for the cutoff).
    ///
    /// # Errors
    ///
    /// Returns an error, changing nothing, if the parameter's track or instrument is gone.
    pub fn set(&self, project: &mut Project, value: f64) -> Result<(), MissingParam> {
        let missing = MissingParam(*self);
        let value = self.spec().quantize(value);
        let nyquist = project.sample_rate.nyquist();
        match *self {
            // Nothing in the project: the host sends the value to the plug-in.
            Self::Plugin(track, _, _) => {
                project.effects(track).ok_or(missing)?;
            }
            Self::TrackVolume(track) => {
                project.track_mut(track).ok_or(missing)?.volume_db = value as f32;
            }
            Self::TrackPan(track) => project.track_mut(track).ok_or(missing)?.pan = value as f32,
            Self::Send(track, to) => project
                .track_mut(track)
                .ok_or(missing)?
                .set_send_level(to, value as f32),
            Self::MasterVolume => project.master.volume_db = value as f32,
            Self::MasterLimiter => project.master.limiter_enabled = value >= 0.5,
            Self::MasterCeiling => project.master.limiter_ceiling_db = value as f32,
            Self::Synth(track, _)
            | Self::Sampler(track, _)
            | Self::Piano(track, _)
            | Self::Drum(track, _, _) => {
                let instrument = project
                    .track_mut(track)
                    .and_then(|t| t.instrument.as_mut())
                    .ok_or(missing)?;
                if !self.set_on_instrument(instrument, value, nyquist) {
                    return Err(missing);
                }
            }
            Self::Effect(track, _, _) => {
                let effects = project.effects_mut(track).ok_or(missing)?;
                if !self.set_on_effects(effects, value) {
                    return Err(missing);
                }
            }
        }
        Ok(())
    }

    /// Sets an instrument parameter on `instrument` (the track's, or a copy of it), without
    /// allocating; false if it is not this instrument's. The value is used as given: clamp
    /// it with [`Spec::quantize`] first.
    pub fn set_on_instrument(&self, instrument: &mut Instrument, value: f64, nyquist: f64) -> bool {
        let v = value as f32;
        match (*self, instrument) {
            (Self::Synth(_, param), Instrument::Subtractive(s)) => {
                let value = if param == SynthParam::Cutoff {
                    value.min(nyquist)
                } else {
                    value
                };
                synth_set(s, param, value);
            }
            (Self::Sampler(_, param), Instrument::Sampler(s)) => match param {
                SamplerParam::Root => s.root = value.round().clamp(0.0, 127.0) as u8,
                SamplerParam::Tune => s.tune = v,
                SamplerParam::Gain => s.gain_db = v,
                SamplerParam::Attack => s.attack_ms = v,
                SamplerParam::Release => s.release_ms = v,
                // Start stays before end, with a sliver of sample between them.
                SamplerParam::Start => s.start = v.clamp(0.0, (s.end - MIN_SPAN).max(0.0)),
                SamplerParam::End => s.end = v.clamp((s.start + MIN_SPAN).min(1.0), 1.0),
                SamplerParam::LowKey => {
                    s.low_key = value.round().clamp(0.0, f64::from(s.high_key)) as u8;
                }
                SamplerParam::HighKey => {
                    s.high_key = value.round().clamp(f64::from(s.low_key), 127.0) as u8;
                }
                SamplerParam::Sensitivity => s.slice_sensitivity = v.clamp(0.0, 1.0),
                SamplerParam::Slices => {
                    s.slice_count = value.round().clamp(2.0, crate::MAX_SLICES as f64) as u8;
                }
            },
            (Self::Piano(_, param), Instrument::Piano(s)) => match param {
                PianoParam::Tone => s.tone = v,
                PianoParam::Decay => s.decay = v,
                PianoParam::Release => s.release_ms = v,
                PianoParam::Gain => s.gain_db = v,
            },
            (Self::Drum(_, pad, param), Instrument::Drums(drums)) => {
                let Some(pad) = drums.pads.get_mut(usize::from(pad)) else {
                    return false;
                };
                match param {
                    DrumParam::Level => pad.level_db = v,
                    DrumParam::Tune => pad.tune = v,
                    DrumParam::Decay => pad.decay = v,
                    DrumParam::Pan => pad.pan = v,
                }
            }
            _ => return false,
        }
        true
    }

    /// Sets an effect parameter in `effects` (the track's chain, or a copy of it), without
    /// allocating; false if the effect is not there or has no such setting.
    pub fn set_on_effects(&self, effects: &mut [crate::Effect], value: f64) -> bool {
        let Self::Effect(_, id, param) = *self else {
            return false;
        };
        let Some(effect) = effects.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        match (param, &mut effect.kind) {
            (EffectParam::Enabled, _) => effect.enabled = value >= 0.5,
            (EffectParam::DelayPingPong, EffectKind::Delay(s)) => s.ping_pong = value >= 0.5,
            (EffectParam::FilterType, EffectKind::Filter(s)) => s.kind = filter_at(value),
            (_, kind) => match effect_field(kind, param) {
                Some(field) => *field = value as f32,
                None => return false,
            },
        }
        true
    }
}

/// A filter type as a stepped parameter value: low-, band-, high-pass.
fn filter_index(kind: crate::FilterKind) -> f64 {
    match kind {
        crate::FilterKind::LowPass => 0.0,
        crate::FilterKind::BandPass => 1.0,
        crate::FilterKind::HighPass => 2.0,
    }
}

fn filter_at(value: f64) -> crate::FilterKind {
    match value.round() as i64 {
        ..=0 => crate::FilterKind::LowPass,
        1 => crate::FilterKind::BandPass,
        _ => crate::FilterKind::HighPass,
    }
}

fn drum_pad(project: &Project, track: TrackId, pad: u8) -> Option<&DrumPad> {
    match project.track(track)?.instrument.as_ref()? {
        Instrument::Drums(drums) => drums.pads.get(usize::from(pad)),
        Instrument::Subtractive(_)
        | Instrument::Sampler(_)
        | Instrument::Piano(_)
        | Instrument::Plugin(_) => None,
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
            Param::MasterCeiling,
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
