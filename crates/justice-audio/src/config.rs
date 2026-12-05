//! Audio device configuration and latency presets.

use justice_core::SampleRate;
use thiserror::Error;

/// The number of frames requested per device callback.
pub const MIN_BUFFER_FRAMES: u32 = 16;
/// Upper bound for the device buffer.
pub const MAX_BUFFER_FRAMES: u32 = 4_096;

/// A latency preset. Presets are starting points; every value remains user-configurable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LatencyPreset {
    /// Lowest stable buffer, for recording and monitoring.
    Recording,
    /// Balanced default for most work.
    #[default]
    Balanced,
    /// Larger buffer, for dense mixes with headroom.
    Mixing,
}

impl LatencyPreset {
    /// Returns the recommended buffer size in frames.
    #[must_use]
    pub const fn buffer_frames(self) -> u32 {
        match self {
            Self::Recording => 64,
            Self::Balanced => 256,
            Self::Mixing => 1_024,
        }
    }
}

/// A validated audio configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioConfig {
    /// Sample rate.
    pub sample_rate: SampleRate,
    /// Device buffer size in frames.
    pub buffer_frames: u32,
    /// Number of output channels.
    pub channels: u16,
}

impl AudioConfig {
    /// Creates a configuration, validating the buffer size and channel count.
    pub fn new(
        sample_rate: SampleRate,
        buffer_frames: u32,
        channels: u16,
    ) -> Result<Self, AudioConfigError> {
        if !(MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES).contains(&buffer_frames) {
            return Err(AudioConfigError::BufferOutOfRange(buffer_frames));
        }
        if !(1..=32).contains(&channels) {
            return Err(AudioConfigError::ChannelsOutOfRange(channels));
        }
        Ok(Self {
            sample_rate,
            buffer_frames,
            channels,
        })
    }

    /// Creates a configuration from a latency preset.
    pub fn from_preset(
        sample_rate: SampleRate,
        preset: LatencyPreset,
        channels: u16,
    ) -> Result<Self, AudioConfigError> {
        Self::new(sample_rate, preset.buffer_frames(), channels)
    }

    /// Returns the buffer duration in milliseconds.
    #[must_use]
    pub fn buffer_millis(self) -> f64 {
        f64::from(self.buffer_frames) * 1_000.0 / self.sample_rate.as_f64()
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::default(),
            buffer_frames: LatencyPreset::Balanced.buffer_frames(),
            channels: 2,
        }
    }
}

/// Errors produced by audio configuration validation.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AudioConfigError {
    /// Buffer size is outside the supported range.
    #[error("buffer size {0} is outside {min}..={max}", min = MIN_BUFFER_FRAMES, max = MAX_BUFFER_FRAMES)]
    BufferOutOfRange(u32),
    /// Channel count is outside the supported range.
    #[error("channel count {0} is outside 1..=32")]
    ChannelsOutOfRange(u16),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid() {
        let sr = SampleRate::default();
        for preset in [
            LatencyPreset::Recording,
            LatencyPreset::Balanced,
            LatencyPreset::Mixing,
        ] {
            let config = AudioConfig::from_preset(sr, preset, 2).expect("valid preset");
            assert_eq!(config.buffer_frames, preset.buffer_frames());
            assert!(config.buffer_millis() > 0.0);
        }
    }

    #[test]
    fn invalid_config_is_rejected() {
        let sr = SampleRate::default();
        assert!(AudioConfig::new(sr, 8, 2).is_err());
        assert!(AudioConfig::new(sr, 8_192, 2).is_err());
        assert!(AudioConfig::new(sr, 256, 0).is_err());
        assert!(AudioConfig::new(sr, 256, 33).is_err());
    }

    #[test]
    fn buffer_duration() {
        let config = AudioConfig::new(SampleRate::default(), 128, 2).expect("valid");
        assert!((config.buffer_millis() - 2.666_666_7).abs() < 1.0e-4);
    }
}
