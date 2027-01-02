//! Playing a track's automation: at the start of every internal block, each lane's value at
//! that moment is set on the track's own copies of its settings (volume, pan, instrument,
//! effects), which then go to the running instrument and effects in place. Nothing here
//! allocates, so it runs on the audio thread; the export does exactly the same, on the same
//! block boundaries, so a song with automation exports as it plays.

use justice_core::{AutomationLane, Effect, Instrument, Param, Project, Track};

/// What a block's automation changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    /// Volume or pan.
    pub mix: bool,
    pub instrument: bool,
    pub effects: bool,
}

/// A track's lanes that have points, with the value each set last.
#[derive(Clone, Debug, Default)]
pub(crate) struct Automated {
    lanes: Vec<(AutomationLane, f64)>,
}

impl Automated {
    /// The lanes of `track` that play (built on the UI thread).
    pub fn new(track: &Track) -> Self {
        Self {
            lanes: track
                .automation
                .iter()
                .filter(|lane| !lane.points.is_empty() && lane.param.track() == Some(track.id))
                .map(|lane| (lane.clone(), f64::NAN))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty()
    }

    /// Sets each lane's value at `tick` where it differs from the last one set.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        tick: f64,
        nyquist: f64,
        volume_db: &mut f32,
        pan: &mut f32,
        mut instrument: Option<&mut Instrument>,
        effects: &mut [Effect],
        sends: &mut [crate::sends::SendTap],
        plugin: &mut dyn FnMut(Option<justice_core::EffectId>, u32, f64),
    ) -> Changes {
        let mut changes = Changes::default();
        for (lane, last) in &mut self.lanes {
            let Some(value) = lane.value_at(tick) else {
                continue;
            };
            if value == *last {
                continue;
            }
            *last = value;
            match lane.param {
                Param::TrackVolume(_) => {
                    *volume_db = value as f32;
                    changes.mix = true;
                }
                Param::TrackPan(_) => {
                    *pan = value as f32;
                    changes.mix = true;
                }
                Param::Effect(..) => {
                    changes.effects |= lane.param.set_on_effects(effects, value);
                }
                Param::Send(_, to) => {
                    for tap in sends.iter_mut().filter(|tap| tap.to == to) {
                        tap.level_db = value as f32;
                    }
                }
                Param::Plugin(_, device, id) => plugin(device, id, value),
                Param::MasterVolume | Param::MasterLimiter | Param::MasterCeiling => {}
                _ => {
                    if let Some(instrument) = instrument.as_deref_mut() {
                        changes.instrument |=
                            lane.param.set_on_instrument(instrument, value, nyquist);
                    }
                }
            }
        }
        changes
    }
}

/// The master's lanes that have points, with the value each set last.
#[derive(Clone, Debug, Default)]
pub(crate) struct MasterAutomated {
    lanes: Vec<(AutomationLane, f64)>,
}

impl MasterAutomated {
    /// The master's lanes that play (built on the UI thread).
    pub fn new(project: &Project) -> Self {
        Self {
            lanes: project
                .master_automation
                .iter()
                .filter(|lane| !lane.points.is_empty() && lane.param.track().is_none())
                .map(|lane| (lane.clone(), f64::NAN))
                .collect(),
        }
    }

    /// Sets the master's volume (as a gain), limiter with its ceiling, and effects from each lane's value at
    /// `tick`, where it differs from the last one set. Returns whether an effect's setting
    /// changed.
    pub fn apply(
        &mut self,
        tick: f64,
        gain: &mut f32,
        (limiter, ceiling_db): (&mut bool, &mut f32),
        effects: &mut [Effect],
        plugin: &mut dyn FnMut(justice_core::EffectId, u32, f64),
    ) -> bool {
        let mut changed = false;
        for (lane, last) in &mut self.lanes {
            let Some(value) = lane.value_at(tick) else {
                continue;
            };
            if value == *last {
                continue;
            }
            *last = value;
            match lane.param {
                Param::MasterVolume => {
                    *gain = justice_dsp::math::db_to_linear(value as f32);
                }
                Param::MasterLimiter => *limiter = value >= 0.5,
                Param::MasterCeiling => *ceiling_db = value as f32,
                Param::Effect(..) => changed |= lane.param.set_on_effects(effects, value),
                Param::Plugin(_, Some(effect), id) => plugin(effect, id, value),
                _ => {}
            }
        }
        changed
    }
}
