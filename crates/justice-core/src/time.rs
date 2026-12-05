//! Musical time, sample rates and conversions.
//!
//! Justice stores musical positions in ticks with 960 ticks per quarter note. The engine
//! converts ticks to frames at the project tempo. The conversion is centralized here so the
//! UI, the scheduler and the tests all agree on rounding.

use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// Ticks per quarter note. Chosen for compatibility with common DAW grids (960 = 2^6 * 3 * 5).
pub const TICKS_PER_QUARTER: u64 = 960;

/// Default sample rate for new projects.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

/// A validated sample rate in hertz.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct SampleRate(u32);

impl SampleRate {
    /// Minimum supported sample rate.
    pub const MIN: u32 = 8_000;
    /// Maximum supported sample rate.
    pub const MAX: u32 = 384_000;

    /// Creates a sample rate, rejecting values outside [`Self::MIN`]..=[`Self::MAX`].
    pub fn new(hz: u32) -> Result<Self, TimeError> {
        if (Self::MIN..=Self::MAX).contains(&hz) {
            Ok(Self(hz))
        } else {
            Err(TimeError::SampleRateOutOfRange(hz))
        }
    }

    /// Returns the sample rate in hertz.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Returns the sample rate as `f64`.
    #[must_use]
    pub fn as_f64(self) -> f64 {
        f64::from(self.0)
    }

    /// Returns the Nyquist frequency.
    #[must_use]
    pub fn nyquist(self) -> f64 {
        self.as_f64() * 0.5
    }
}

impl Default for SampleRate {
    fn default() -> Self {
        Self(DEFAULT_SAMPLE_RATE)
    }
}

impl TryFrom<u32> for SampleRate {
    type Error = TimeError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<SampleRate> for u32 {
    fn from(value: SampleRate) -> Self {
        value.0
    }
}

impl fmt::Display for SampleRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} Hz", self.0)
    }
}

/// A validated tempo in beats per minute.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Tempo(f64);

impl Tempo {
    /// Minimum supported tempo.
    pub const MIN: f64 = 20.0;
    /// Maximum supported tempo.
    pub const MAX: f64 = 999.0;

    /// Creates a tempo, rejecting non-finite or out-of-range values.
    pub fn new(bpm: f64) -> Result<Self, TimeError> {
        if !bpm.is_finite() {
            return Err(TimeError::NonFiniteTempo);
        }
        if (Self::MIN..=Self::MAX).contains(&bpm) {
            Ok(Self(bpm))
        } else {
            Err(TimeError::TempoOutOfRange(bpm))
        }
    }

    /// Returns the tempo in BPM.
    #[must_use]
    pub const fn bpm(self) -> f64 {
        self.0
    }
}

impl Default for Tempo {
    fn default() -> Self {
        Self(120.0)
    }
}

impl TryFrom<f64> for Tempo {
    type Error = TimeError;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Tempo> for f64 {
    fn from(value: Tempo) -> Self {
        value.0
    }
}

impl fmt::Display for Tempo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.2} BPM", self.0)
    }
}

/// A validated time signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "TimeSignatureWire", into = "TimeSignatureWire")]
pub struct TimeSignature {
    numerator: u8,
    denominator: u8,
}

#[derive(Serialize, Deserialize)]
struct TimeSignatureWire {
    numerator: u8,
    denominator: u8,
}

impl TimeSignature {
    /// Creates a time signature.
    ///
    /// The numerator must be 1..=32 and the denominator must be a power of two between 1 and 32.
    pub fn new(numerator: u8, denominator: u8) -> Result<Self, TimeError> {
        let valid_denominator =
            denominator != 0 && denominator.is_power_of_two() && denominator <= 32;
        if (1..=32).contains(&numerator) && valid_denominator {
            Ok(Self {
                numerator,
                denominator,
            })
        } else {
            Err(TimeError::InvalidTimeSignature {
                numerator,
                denominator,
            })
        }
    }

    /// Returns the numerator (beats per bar).
    #[must_use]
    pub const fn numerator(self) -> u8 {
        self.numerator
    }

    /// Returns the denominator (note value of one beat).
    #[must_use]
    pub const fn denominator(self) -> u8 {
        self.denominator
    }

    /// Returns the number of ticks in one bar.
    #[must_use]
    pub fn ticks_per_bar(self) -> u64 {
        // TICKS_PER_QUARTER is the length of a quarter note. A bar of n/d has n * (4/d)
        // quarter notes.
        TICKS_PER_QUARTER * 4 * u64::from(self.numerator) / u64::from(self.denominator)
    }
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
        }
    }
}

impl TryFrom<TimeSignatureWire> for TimeSignature {
    type Error = TimeError;

    fn try_from(value: TimeSignatureWire) -> Result<Self, Self::Error> {
        Self::new(value.numerator, value.denominator)
    }
}

impl From<TimeSignature> for TimeSignatureWire {
    fn from(value: TimeSignature) -> Self {
        Self {
            numerator: value.numerator,
            denominator: value.denominator,
        }
    }
}

impl fmt::Display for TimeSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.numerator, self.denominator)
    }
}

/// Errors produced by time and parameter validation.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum TimeError {
    /// The sample rate is outside the supported range.
    #[error("sample rate {0} Hz is outside the supported range {min}..={max}", min = SampleRate::MIN, max = SampleRate::MAX)]
    SampleRateOutOfRange(u32),
    /// The tempo is outside the supported range.
    #[error("tempo {0} BPM is outside the supported range {min}..={max}", min = Tempo::MIN, max = Tempo::MAX)]
    TempoOutOfRange(f64),
    /// The tempo is NaN or infinite.
    #[error("tempo must be a finite number")]
    NonFiniteTempo,
    /// The time signature is invalid.
    #[error("time signature {numerator}/{denominator} is invalid")]
    InvalidTimeSignature {
        /// Numerator supplied by the caller.
        numerator: u8,
        /// Denominator supplied by the caller.
        denominator: u8,
    },
}

/// Converts musical ticks to audio frames at the given sample rate and tempo.
#[must_use]
pub fn ticks_to_frames(ticks: u64, sample_rate: SampleRate, tempo: Tempo) -> u64 {
    let frames =
        ticks as f64 * sample_rate.as_f64() * 60.0 / (tempo.bpm() * TICKS_PER_QUARTER as f64);
    if frames.is_finite() {
        frames.round().max(0.0) as u64
    } else {
        0
    }
}

/// Converts audio frames to musical ticks at the given sample rate and tempo.
#[must_use]
pub fn frames_to_ticks(frames: u64, sample_rate: SampleRate, tempo: Tempo) -> u64 {
    let ticks =
        frames as f64 * tempo.bpm() * TICKS_PER_QUARTER as f64 / (sample_rate.as_f64() * 60.0);
    if ticks.is_finite() {
        ticks.round().max(0.0) as u64
    } else {
        0
    }
}

/// Converts frames to seconds.
#[must_use]
pub fn frames_to_seconds(frames: u64, sample_rate: SampleRate) -> f64 {
    frames as f64 / sample_rate.as_f64()
}

/// Converts seconds to frames, rounding to the nearest frame.
#[must_use]
pub fn seconds_to_frames(seconds: f64, sample_rate: SampleRate) -> u64 {
    if seconds.is_finite() {
        (seconds * sample_rate.as_f64()).round().max(0.0) as u64
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rate_validation() {
        assert!(SampleRate::new(48_000).is_ok());
        assert!(SampleRate::new(7_999).is_err());
        assert!(SampleRate::new(384_001).is_err());
        assert_eq!(SampleRate::default().get(), 48_000);
    }

    #[test]
    fn tempo_validation() {
        assert!(Tempo::new(120.0).is_ok());
        assert!(Tempo::new(19.9).is_err());
        assert!(Tempo::new(1_000.0).is_err());
        assert!(Tempo::new(f64::NAN).is_err());
        assert!(Tempo::new(f64::INFINITY).is_err());
    }

    #[test]
    fn time_signature_validation() {
        assert!(TimeSignature::new(4, 4).is_ok());
        assert!(TimeSignature::new(6, 8).is_ok());
        assert!(TimeSignature::new(0, 4).is_err());
        assert!(TimeSignature::new(4, 3).is_err());
        assert!(TimeSignature::new(4, 64).is_err());
    }

    #[test]
    fn bar_length() {
        let four_four = TimeSignature::new(4, 4).expect("4/4");
        assert_eq!(four_four.ticks_per_bar(), 3_840);

        let six_eight = TimeSignature::new(6, 8).expect("6/8");
        assert_eq!(six_eight.ticks_per_bar(), 2_880);

        let three_four = TimeSignature::new(3, 4).expect("3/4");
        assert_eq!(three_four.ticks_per_bar(), 2_880);
    }

    #[test]
    fn tick_frame_round_trip() {
        let sr = SampleRate::new(48_000).expect("sample rate");
        let tempo = Tempo::new(120.0).expect("tempo");

        assert_eq!(ticks_to_frames(0, sr, tempo), 0);
        assert_eq!(ticks_to_frames(TICKS_PER_QUARTER, sr, tempo), 24_000);
        assert_eq!(ticks_to_frames(3_840, sr, tempo), 96_000);

        let frames = ticks_to_frames(7_680, sr, tempo);
        assert_eq!(frames, 192_000);
        assert_eq!(frames_to_ticks(frames, sr, tempo), 7_680);
    }

    #[test]
    fn time_signature_serde_round_trip() {
        let signature = TimeSignature::new(7, 8).expect("7/8");
        let json = serde_json::to_string(&signature).expect("serialize");
        assert_eq!(json, r#"{"numerator":7,"denominator":8}"#);
        let decoded: TimeSignature = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, signature);
    }

    #[test]
    fn invalid_time_signature_is_rejected_by_serde() {
        let json = r#"{"numerator":4,"denominator":3}"#;
        assert!(serde_json::from_str::<TimeSignature>(json).is_err());
    }

    #[test]
    fn invalid_sample_rate_is_rejected_by_serde() {
        assert!(serde_json::from_str::<SampleRate>("1000").is_err());
        assert!(serde_json::from_str::<Tempo>("1000.0").is_err());
    }
}
