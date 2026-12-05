//! ADSR envelope with click-free retriggering.

/// Envelope stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Silent.
    Idle,
    /// Rising toward 1.0.
    Attack,
    /// Falling toward the sustain level.
    Decay,
    /// Holding the sustain level.
    Sustain,
    /// Falling toward 0.0.
    Release,
}

/// Envelope configuration in seconds and normalized sustain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdsrConfig {
    /// Attack time in seconds.
    pub attack: f32,
    /// Decay time in seconds.
    pub decay: f32,
    /// Sustain level, 0.0..=1.0.
    pub sustain: f32,
    /// Release time in seconds.
    pub release: f32,
}

impl Default for AdsrConfig {
    fn default() -> Self {
        Self {
            attack: 0.005,
            decay: 0.18,
            sustain: 0.7,
            release: 0.25,
        }
    }
}

/// A linear-attack, exponential-decay/release ADSR envelope.
#[derive(Clone, Debug)]
pub struct Adsr {
    sample_rate: f32,
    config: AdsrConfig,
    stage: Stage,
    level: f32,
    attack_increment: f32,
    decay_coefficient: f32,
    release_coefficient: f32,
}

impl Adsr {
    /// Creates an idle envelope.
    #[must_use]
    pub fn new(sample_rate: f32, config: AdsrConfig) -> Self {
        let mut envelope = Self {
            sample_rate: sample_rate.max(1.0),
            config,
            stage: Stage::Idle,
            level: 0.0,
            attack_increment: 0.0,
            decay_coefficient: 0.0,
            release_coefficient: 0.0,
        };
        envelope.recalculate();
        envelope
    }

    /// Updates the sample rate and recalculates coefficients.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate.max(1.0);
        self.recalculate();
    }

    /// Updates the configuration and recalculates coefficients.
    pub fn set_config(&mut self, config: AdsrConfig) {
        self.config = config;
        self.recalculate();
    }

    /// Returns the current configuration.
    #[must_use]
    pub fn config(&self) -> AdsrConfig {
        self.config
    }

    /// Returns the current stage.
    #[must_use]
    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// Returns the current level.
    #[must_use]
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Returns true while the envelope is producing sound.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.stage != Stage::Idle
    }

    /// Starts or retriggers the envelope from the current level, avoiding clicks.
    pub fn note_on(&mut self) {
        if self.stage == Stage::Idle {
            self.level = 0.0;
        }
        self.stage = Stage::Attack;
    }

    /// Starts the release stage.
    pub fn note_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    /// Immediately silences the envelope.
    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
    }

    /// Produces the next envelope value.
    pub fn next_sample(&mut self) -> f32 {
        match self.stage {
            Stage::Idle => 0.0,
            Stage::Attack => {
                self.level += self.attack_increment;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
                self.level
            }
            Stage::Decay => {
                self.level += (self.config.sustain - self.level) * self.decay_coefficient;
                if (self.level - self.config.sustain).abs() < 1.0e-4 {
                    self.level = self.config.sustain;
                    self.stage = Stage::Sustain;
                }
                self.level
            }
            Stage::Sustain => self.config.sustain,
            Stage::Release => {
                self.level += (0.0 - self.level) * self.release_coefficient;
                if self.level.abs() < 1.0e-5 {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
                self.level
            }
        }
    }

    fn recalculate(&mut self) {
        let attack_samples = (self.config.attack * self.sample_rate).max(1.0);
        self.attack_increment = 1.0 / attack_samples;

        let decay_samples = (self.config.decay * self.sample_rate).max(1.0);
        self.decay_coefficient = 1.0 - (-1.0 / decay_samples).exp();

        let release_samples = (self.config.release * self.sample_rate).max(1.0);
        self.release_coefficient = 1.0 - (-1.0 / release_samples).exp();

        self.config.sustain = self.config.sustain.clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(attack: f32, decay: f32, sustain: f32, release: f32) -> AdsrConfig {
        AdsrConfig {
            attack,
            decay,
            sustain,
            release,
        }
    }

    #[test]
    fn idle_by_default() {
        let envelope = Adsr::new(48_000.0, AdsrConfig::default());
        assert_eq!(envelope.stage(), Stage::Idle);
        assert!(!envelope.is_active());
        assert_eq!(envelope.level(), 0.0);
    }

    #[test]
    fn attack_reaches_one() {
        let mut envelope = Adsr::new(48_000.0, config(0.01, 0.1, 0.5, 0.1));
        envelope.note_on();
        let attack_samples = 480;
        for _ in 0..attack_samples {
            envelope.next_sample();
        }
        assert!(envelope.level() >= 0.99, "level = {}", envelope.level());
        assert_eq!(envelope.stage(), Stage::Decay);
    }

    #[test]
    fn decays_to_sustain() {
        let mut envelope = Adsr::new(48_000.0, config(0.001, 0.01, 0.25, 0.1));
        envelope.note_on();
        for _ in 0..48_000 {
            envelope.next_sample();
        }
        assert!((envelope.level() - 0.25).abs() < 1.0e-3);
        assert_eq!(envelope.stage(), Stage::Sustain);
    }

    #[test]
    fn release_finishes_at_zero() {
        let mut envelope = Adsr::new(48_000.0, config(0.001, 0.01, 0.5, 0.02));
        envelope.note_on();
        for _ in 0..1_000 {
            envelope.next_sample();
        }
        envelope.note_off();
        for _ in 0..48_000 {
            envelope.next_sample();
        }
        assert_eq!(envelope.level(), 0.0);
        assert_eq!(envelope.stage(), Stage::Idle);
        assert!(!envelope.is_active());
    }

    #[test]
    fn retrigger_does_not_jump_to_zero() {
        let mut envelope = Adsr::new(48_000.0, config(0.1, 0.1, 0.7, 0.1));
        envelope.note_on();
        for _ in 0..2_400 {
            envelope.next_sample();
        }
        let before = envelope.level();
        envelope.note_on();
        let after = envelope.next_sample();
        assert!(after >= before - 0.01);
    }

    #[test]
    fn zero_attack_is_immediate() {
        let mut envelope = Adsr::new(48_000.0, config(0.0, 0.0, 0.5, 0.0));
        envelope.note_on();
        let sample = envelope.next_sample();
        assert!(sample >= 0.99);
    }
}
