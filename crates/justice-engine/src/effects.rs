//! A track's effect chain: the built-in effects after its instrument, in order.
//!
//! The chain works in stereo. A chain is built (and its delay lines allocated) off the audio
//! thread; a running chain takes new settings in place when its effects are the same ones in
//! the same order ([`chain_shape`]), so tails keep ringing through knob moves.

use justice_core::{Effect, EffectKind};
use justice_dsp::biquad::{Biquad, Coefficients};
use justice_dsp::compressor::Compressor;
use justice_dsp::delay::Delay;
use justice_dsp::reverb::Reverb;
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug)]
enum Dsp {
    Eq {
        bands: [Coefficients; 3],
        state: [[Biquad; 3]; 2],
    },
    Compressor(Compressor),
    Delay(Delay),
    Reverb(Box<Reverb>),
}

#[derive(Clone, Debug)]
struct Unit {
    enabled: bool,
    dsp: Dsp,
}

/// A track's effects, running.
#[derive(Clone, Debug, Default)]
pub struct EffectChain {
    units: Vec<Unit>,
    sample_rate: f32,
}

/// What must match for a running chain to take new settings in place: each effect's id and
/// kind, in order.
#[must_use]
pub fn chain_shape(effects: &[Effect]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for effect in effects {
        effect.id.hash(&mut hasher);
        std::mem::discriminant(&effect.kind).hash(&mut hasher);
    }
    hasher.finish()
}

impl EffectChain {
    /// Builds the chain (allocates: call off the audio thread).
    #[must_use]
    pub fn new(sample_rate: f32, effects: &[Effect]) -> Self {
        let units = effects
            .iter()
            .map(|effect| {
                let dsp = match &effect.kind {
                    EffectKind::Eq(_) => Dsp::Eq {
                        bands: [Coefficients::IDENTITY; 3],
                        state: Default::default(),
                    },
                    EffectKind::Compressor(_) => Dsp::Compressor(Compressor::new(sample_rate)),
                    EffectKind::Delay(_) => Dsp::Delay(Delay::new(sample_rate)),
                    EffectKind::Reverb(_) => Dsp::Reverb(Box::new(Reverb::new(sample_rate))),
                };
                Unit { enabled: true, dsp }
            })
            .collect();
        let mut chain = Self { units, sample_rate };
        chain.set_settings(effects);
        for unit in &mut chain.units {
            if let Dsp::Delay(delay) = &mut unit.dsp {
                delay.settle();
            }
        }
        chain
    }

    /// Takes new settings in place, without allocating. `effects` must have the chain's
    /// shape; effects that do not match are left as they are.
    pub fn set_settings(&mut self, effects: &[Effect]) {
        let rate = self.sample_rate;
        for (unit, effect) in self.units.iter_mut().zip(effects) {
            unit.enabled = effect.enabled;
            match (&mut unit.dsp, &effect.kind) {
                (Dsp::Eq { bands, .. }, EffectKind::Eq(s)) => {
                    *bands = [
                        Coefficients::low_shelf(rate, s.low_hz, s.low_gain_db),
                        Coefficients::peak(rate, s.mid_hz, s.mid_q, s.mid_gain_db),
                        Coefficients::high_shelf(rate, s.high_hz, s.high_gain_db),
                    ];
                }
                (Dsp::Compressor(c), EffectKind::Compressor(s)) => {
                    c.set(
                        s.threshold_db,
                        s.ratio,
                        s.attack_ms,
                        s.release_ms,
                        s.makeup_db,
                    );
                }
                (Dsp::Delay(d), EffectKind::Delay(s)) => {
                    d.set(s.time_ms, s.feedback, s.mix, s.ping_pong);
                }
                (Dsp::Reverb(r), EffectKind::Reverb(s)) => {
                    r.set(s.size, s.damping, s.predelay_ms, s.mix);
                }
                _ => {}
            }
        }
    }

    /// Whether the chain has no effects.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Processes a stereo buffer in place.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for unit in self.units.iter_mut().filter(|unit| unit.enabled) {
            match &mut unit.dsp {
                Dsp::Eq { bands, state } => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        for (band, coefficients) in bands.iter().enumerate() {
                            *l = state[0][band].process(coefficients, *l);
                            *r = state[1][band].process(coefficients, *r);
                        }
                    }
                }
                Dsp::Compressor(c) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = c.process(*l, *r);
                    }
                }
                Dsp::Delay(d) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = d.process(*l, *r);
                    }
                }
                Dsp::Reverb(reverb) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = reverb.process(*l, *r);
                    }
                }
            }
        }
    }

    /// Clears every tail.
    pub fn reset(&mut self) {
        for unit in &mut self.units {
            match &mut unit.dsp {
                Dsp::Eq { state, .. } => {
                    for biquad in state.iter_mut().flatten() {
                        biquad.reset();
                    }
                }
                Dsp::Compressor(c) => c.reset(),
                Dsp::Delay(d) => d.reset(),
                Dsp::Reverb(r) => r.reset(),
            }
        }
    }
}
