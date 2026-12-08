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

/// `ln(0.001)`: an exponential segment covers 60 dB of its distance in its stated time.
const SIXTY_DB_LN: f32 = -6.907_755;
/// Level (-80 dB) below which a released voice is silent and its voice is freed.
const SILENCE: f32 = 1.0e-4;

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
    /// Writes the next `out.len()` levels. Idle and sustain, where a voice spends most of
    /// its time, are a fill instead of a per-sample state machine.
    pub fn render(&mut self, out: &mut [f32]) {
        match self.stage {
            Stage::Idle => out.fill(0.0),
            Stage::Sustain => out.fill(self.config.sustain),
            _ => {
                for level in out.iter_mut() {
                    *level = self.next_sample();
                }
            }
        }
    }

    /// Advances by `frames` samples without writing them.
    pub fn advance(&mut self, frames: usize) {
        match self.stage {
            Stage::Idle | Stage::Sustain => {}
            _ => {
                for _ in 0..frames {
                    self.next_sample();
                }
            }
        }
    }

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
                if self.level.abs() < SILENCE {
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

        // Decay and release times are the time to cover 60 dB of the distance, as on most
        // synths; as plain time constants, a 250 ms release kept a voice alive for 2.7 s.
        let decay_samples = (self.config.decay * self.sample_rate).max(1.0);
        self.decay_coefficient = 1.0 - (SIXTY_DB_LN / decay_samples).exp();

        let release_samples = (self.config.release * self.sample_rate).max(1.0);
        self.release_coefficient = 1.0 - (SIXTY_DB_LN / release_samples).exp();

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
    fn release_time_is_the_time_to_fall_sixty_db() {
        let rate = 48_000.0;
        let mut envelope = Adsr::new(rate, config(0.001, 0.01, 1.0, 0.25));
        envelope.note_on();
        for _ in 0..4_800 {
            envelope.next_sample();
        }
        envelope.note_off();
        let mut released = Vec::new();
        while envelope.is_active() {
            released.push(envelope.next_sample());
        }
        let at_release_time = released[(0.25 * rate) as usize];
        assert!(
            (at_release_time - 1.0e-3).abs() < 1.0e-4,
            "-60 dB after the release time, got {at_release_time}"
        );
        // The voice is freed at -80 dB: a third longer than the release time, not ten times.
        let lifetime = released.len() as f32 / rate;
        assert!((0.3..0.36).contains(&lifetime), "voice lived {lifetime} s");
    }

    #[test]
    fn render_matches_next_sample() {
        let settings = config(0.003, 0.02, 0.6, 0.05);
        let mut a = Adsr::new(48_000.0, settings);
        let mut b = Adsr::new(48_000.0, settings);
        a.note_on();
        b.note_on();
        let mut block = [0.0; 64];
        for round in 0..200 {
            if round == 100 {
                a.note_off();
                b.note_off();
            }
            a.render(&mut block);
            for value in block {
                assert_eq!(value, b.next_sample());
            }
        }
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
