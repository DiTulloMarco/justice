//! A track's effect chain: the built-in effects after its instrument, in order.
//!
//! The chain works in stereo. A chain is built (and its delay lines allocated) off the audio
//! thread; a running chain takes new settings in place when its effects are the same ones in
//! the same order ([`chain_shape`]), so tails keep ringing through knob moves.

use crate::plugin::PluginSlot;
use justice_core::{Effect, EffectId, EffectKind};
use justice_dsp::compressor::Compressor;
use justice_dsp::delay::Delay;
use justice_dsp::eq::{Bell, Eq, EqSettings};
use justice_dsp::filter::FilterMode;
use justice_dsp::fx::{Chorus, Saturator, StereoFilter};
use justice_dsp::reverb::Reverb;
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug)]
enum Dsp {
    Eq(Box<Eq>),
    Compressor(Compressor),
    Delay(Delay),
    Reverb(Box<Reverb>),
    Filter(Box<StereoFilter>),
    Saturation(Box<Saturator>),
    Chorus(Box<Chorus>),
    /// A plugin, and the parameter changes for its next block.
    Plugin(PluginSlot, Vec<crate::plugin::PluginEvent>),
}

/// An equaliser's settings as the filters take them: a band that is off is flat, or its cut
/// open. For the audio thread too: nothing is allocated.
#[must_use]
pub fn eq_settings(s: &justice_core::EqSettings) -> EqSettings {
    use justice_core::EqBand;
    let gain = |band, db: f32| if s.is_on(band) { db } else { 0.0 };
    let cut = |band, hz: f32, open: f32| if s.is_on(band) { hz } else { open };
    let bell = |band, index: usize| Bell {
        hz: s.bells[index].hz,
        q: s.bells[index].q,
        gain_db: gain(band, s.bells[index].gain_db),
    };
    EqSettings {
        low_cut_hz: cut(
            EqBand::LowCut,
            s.low_cut_hz,
            justice_core::EqSettings::LOW_CUT_OFF,
        ),
        low_hz: s.low_hz,
        low_gain_db: gain(EqBand::Low, s.low_gain_db),
        mid_hz: s.mid_hz,
        mid_q: s.mid_q,
        mid_gain_db: gain(EqBand::Mid, s.mid_gain_db),
        bells: [
            bell(EqBand::Bell1, 0),
            bell(EqBand::Bell2, 1),
            bell(EqBand::Bell3, 2),
        ],
        high_hz: s.high_hz,
        high_gain_db: gain(EqBand::High, s.high_gain_db),
        high_cut_hz: cut(
            EqBand::HighCut,
            s.high_cut_hz,
            justice_core::EqSettings::HIGH_CUT_OFF,
        ),
    }
}

/// Most parameter changes queued for a plugin effect between two blocks; more are dropped.
const MAX_PLUGIN_PARAMS: usize = 256;

#[derive(Clone, Debug)]
struct Unit {
    id: EffectId,
    enabled: bool,
    dsp: Dsp,
}

/// A track's effects, running.
#[derive(Clone, Debug, Default)]
pub struct EffectChain {
    units: Vec<Unit>,
    /// Where the song is at the next frame processed, for plugin effects.
    transport: crate::plugin::Transport,
}

/// What must match for a running chain to take new settings in place: each effect's id and
/// kind, in order.
#[must_use]
pub fn chain_shape(effects: &[Effect]) -> u64 {
    chain_shape_with(effects, |_| None)
}

/// [`chain_shape`], with the plugin each plugin effect runs: a chain is rebuilt when a
/// plugin is replaced.
#[must_use]
pub fn chain_shape_with(
    effects: &[Effect],
    plugin: impl Fn(EffectId) -> Option<PluginSlot>,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for effect in effects {
        effect.id.hash(&mut hasher);
        std::mem::discriminant(&effect.kind).hash(&mut hasher);
        if matches!(effect.kind, EffectKind::Plugin(_)) {
            plugin(effect.id).map(|slot| slot.id()).hash(&mut hasher);
        }
    }
    hasher.finish()
}

impl EffectChain {
    /// Builds the chain (allocates: call off the audio thread).
    #[must_use]
    pub fn new(sample_rate: f32, effects: &[Effect]) -> Self {
        Self::with_plugins(sample_rate, effects, |_| None)
    }

    /// [`EffectChain::new`], running each plugin effect in the slot `plugin` gives (silence
    /// for a plugin without one).
    #[must_use]
    pub fn with_plugins(
        sample_rate: f32,
        effects: &[Effect],
        plugin: impl Fn(EffectId) -> Option<PluginSlot>,
    ) -> Self {
        let units = effects
            .iter()
            .map(|effect| {
                let dsp = match &effect.kind {
                    EffectKind::Eq(_) => Dsp::Eq(Box::new(Eq::new(sample_rate))),
                    EffectKind::Compressor(_) => Dsp::Compressor(Compressor::new(sample_rate)),
                    EffectKind::Delay(_) => Dsp::Delay(Delay::new(sample_rate)),
                    EffectKind::Reverb(_) => Dsp::Reverb(Box::new(Reverb::new(sample_rate))),
                    EffectKind::Filter(_) => Dsp::Filter(Box::new(StereoFilter::new(sample_rate))),
                    EffectKind::Saturation(_) => {
                        Dsp::Saturation(Box::new(Saturator::new(sample_rate)))
                    }
                    EffectKind::Chorus(_) => Dsp::Chorus(Box::new(Chorus::new(sample_rate))),
                    EffectKind::Plugin(_) => Dsp::Plugin(
                        plugin(effect.id).unwrap_or_else(PluginSlot::silent),
                        Vec::with_capacity(MAX_PLUGIN_PARAMS),
                    ),
                };
                Unit {
                    id: effect.id,
                    enabled: true,
                    dsp,
                }
            })
            .collect();
        let mut chain = Self {
            units,
            transport: crate::plugin::Transport::default(),
        };
        chain.set_settings(effects);
        for unit in &mut chain.units {
            match &mut unit.dsp {
                Dsp::Delay(delay) => delay.settle(),
                Dsp::Filter(filter) => filter.settle(),
                Dsp::Saturation(saturator) => saturator.settle(),
                Dsp::Chorus(chorus) => chorus.settle(),
                _ => {}
            }
        }
        chain
    }

    /// Takes new settings in place, without allocating. `effects` must have the chain's
    /// shape; effects that do not match are left as they are.
    pub fn set_settings(&mut self, effects: &[Effect]) {
        for (unit, effect) in self.units.iter_mut().zip(effects) {
            unit.enabled = effect.enabled;
            match (&mut unit.dsp, &effect.kind) {
                (Dsp::Eq(eq), EffectKind::Eq(s)) => {
                    eq.set(&eq_settings(s));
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
                (Dsp::Filter(f), EffectKind::Filter(s)) => {
                    let mode = match s.kind {
                        justice_core::FilterKind::LowPass => FilterMode::LowPass,
                        justice_core::FilterKind::BandPass => FilterMode::BandPass,
                        justice_core::FilterKind::HighPass => FilterMode::HighPass,
                    };
                    f.set(mode, s.cutoff_hz, s.resonance, s.mix);
                }
                (Dsp::Saturation(d), EffectKind::Saturation(s)) => {
                    d.set(s.drive_db, s.output_db, s.mix);
                }
                (Dsp::Chorus(c), EffectKind::Chorus(s)) => {
                    c.set(s.rate_hz, s.depth, s.mix);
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
        self.process_with(left, right, None);
    }

    /// [`EffectChain::process`], with the sidechains of its compressors (`keys`).
    pub fn process_with(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        mut keys: Option<crate::sidechain::Keys<'_>>,
    ) {
        let transport = self.transport;
        self.transport = transport.later(left.len().min(right.len()) as i64);
        for (index, unit) in self.units.iter_mut().enumerate() {
            if !unit.enabled {
                continue;
            }
            // A compressor turned down by another track's sound, or a plug-in that hears it.
            if matches!(unit.dsp, Dsp::Compressor(_) | Dsp::Plugin(..))
                && let Some(keys) = keys.as_mut()
                && let Some(link) = keys.links.iter_mut().find(|link| link.unit == index)
                && let Some([key_l, key_r]) = keys.bank.get(link.source)
            {
                let frames = left.len().min(key_l.len());
                link.pre_delay
                    .process(&mut left[..frames], &mut right[..frames]);
                let [scratch_l, scratch_r] = &mut link.scratch;
                scratch_l[..frames].copy_from_slice(&key_l[..frames]);
                scratch_r[..frames].copy_from_slice(&key_r[..frames]);
                link.key_delay
                    .process(&mut scratch_l[..frames], &mut scratch_r[..frames]);
                match &mut unit.dsp {
                    Dsp::Compressor(c) => {
                        for frame in 0..frames {
                            let key = scratch_l[frame].abs().max(scratch_r[frame].abs());
                            (left[frame], right[frame]) =
                                c.process_keyed(left[frame], right[frame], key);
                        }
                    }
                    Dsp::Plugin(slot, params) => {
                        slot.process_keyed(
                            &transport,
                            params,
                            [&mut left[..frames], &mut right[..frames]],
                            [&scratch_l[..frames], &scratch_r[..frames]],
                        );
                        params.clear();
                    }
                    _ => {}
                }
                continue;
            }
            match &mut unit.dsp {
                Dsp::Eq(eq) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = eq.process(*l, *r);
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
                Dsp::Filter(filter) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = filter.process(*l, *r);
                    }
                }
                Dsp::Saturation(saturator) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = saturator.process(*l, *r);
                    }
                }
                Dsp::Chorus(chorus) => {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = chorus.process(*l, *r);
                    }
                }
                Dsp::Plugin(slot, params) => {
                    slot.process(&transport, params, [&mut *left, &mut *right]);
                    params.clear();
                }
            }
        }
    }

    /// At the start of each engine block: where the song is (spans within the block follow
    /// on from it).
    pub fn set_transport(&mut self, transport: crate::plugin::Transport) {
        self.transport = transport;
    }

    /// Sets a parameter (normalized) of plugin effect `effect`, from the next span on.
    pub fn plugin_param(&mut self, effect: EffectId, id: u32, value: f64) {
        for unit in &mut self.units {
            if unit.id == effect
                && let Dsp::Plugin(_, params) = &mut unit.dsp
            {
                if let Some(queued) = params.iter_mut().find(|event| {
                    matches!(event, crate::plugin::PluginEvent::Param { id: other, .. } if *other == id)
                }) {
                    *queued = crate::plugin::PluginEvent::Param { frame: 0, id, value };
                } else if params.len() < MAX_PLUGIN_PARAMS {
                    params.push(crate::plugin::PluginEvent::Param { frame: 0, id, value });
                }
            }
        }
    }

    /// Clears every tail.
    pub fn reset(&mut self) {
        for unit in &mut self.units {
            match &mut unit.dsp {
                Dsp::Eq(eq) => eq.reset(),
                Dsp::Compressor(c) => c.reset(),
                Dsp::Delay(d) => d.reset(),
                Dsp::Reverb(r) => r.reset(),
                Dsp::Filter(f) => f.reset(),
                Dsp::Saturation(s) => s.reset(),
                Dsp::Chorus(c) => c.reset(),
                // A plugin keeps its own state.
                Dsp::Plugin(..) => {}
            }
        }
    }
}
