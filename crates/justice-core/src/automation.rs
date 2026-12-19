//! Automation: a parameter that changes over the song, as points joined by straight lines.
//!
//! A lane belongs to a track and names one [`Param`] of it. Its points are in ticks, with
//! values in the parameter's own unit (decibels, hertz, …). Between two points the value
//! moves in a straight line on the parameter's control scale, so a cutoff sweeps as its knob
//! would (evenly in octaves), and a volume evenly in decibels. Before the first point the
//! first value holds; after the last, the last. While a lane has points, the engine plays its
//! values in place of the parameter's own setting.

use crate::Param;
use serde::{Deserialize, Serialize};

/// One point of a lane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutomationPoint {
    /// Where, in ticks from the song's start.
    pub tick: u64,
    /// The value there, in the parameter's unit.
    pub value: f64,
}

/// A parameter's values over the song.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationLane {
    /// The parameter, of the lane's track.
    pub param: Param,
    /// Points by tick, at most one per tick.
    #[serde(default)]
    pub points: Vec<AutomationPoint>,
}

impl AutomationLane {
    /// An empty lane for `param`.
    #[must_use]
    pub fn new(param: Param) -> Self {
        Self {
            param,
            points: Vec::new(),
        }
    }

    /// The value at `tick`, or `None` for a lane without points.
    #[must_use]
    pub fn value_at(&self, tick: f64) -> Option<f64> {
        let spec = self.param.spec();
        let after = self.points.partition_point(|p| (p.tick as f64) <= tick);
        let value = match (
            after.checked_sub(1).map(|i| self.points[i]),
            self.points.get(after).copied(),
        ) {
            (None, None) => return None,
            (Some(point), None) | (None, Some(point)) => point.value,
            (Some(a), Some(b)) => {
                let span = (b.tick - a.tick) as f64;
                let t = if span > 0.0 {
                    ((tick - a.tick as f64) / span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let (from, to) = (spec.to_normalized(a.value), spec.to_normalized(b.value));
                spec.from_normalized(from + (to - from) * t)
            }
        };
        Some(spec.quantize(value))
    }

    /// Puts a point at `tick`, replacing one already there; keeps the points in order.
    pub fn put(&mut self, tick: u64, value: f64) {
        let value = self.param.spec().quantize(value);
        match self.points.binary_search_by_key(&tick, |p| p.tick) {
            Ok(index) => self.points[index].value = value,
            Err(index) => self.points.insert(index, AutomationPoint { tick, value }),
        }
    }

    /// Removes the points strictly between `from` and `to` (ticks), as a drag across them
    /// writes new ones.
    pub fn clear_between(&mut self, from: u64, to: u64) {
        let (from, to) = (from.min(to), from.max(to));
        self.points.retain(|p| p.tick <= from || p.tick >= to);
    }
}

/// The parameters of `track` that automation can change, grouped: (group, parameters).
/// The mixer's first, then the instrument's, then each effect's in chain order. A plugin's
/// own parameters are not here.
#[must_use]
pub fn automatable(track: &crate::Track) -> Vec<(String, Vec<Param>)> {
    use crate::{DrumParam, EffectParam, Instrument, PianoParam, SamplerParam, SynthParam};
    let id = track.id;
    let mut groups = vec![(
        "Mixer".to_owned(),
        [Param::TrackVolume(id), Param::TrackPan(id)]
            .into_iter()
            .chain(track.sends.iter().map(|send| Param::Send(id, send.to)))
            .collect(),
    )];
    let instrument: Option<(&str, Vec<Param>)> = match &track.instrument {
        Some(Instrument::Subtractive(_)) => Some((
            "Synth",
            [
                SynthParam::Cutoff,
                SynthParam::Resonance,
                SynthParam::EnvAmount,
                SynthParam::Detune,
                SynthParam::PulseWidth,
                SynthParam::Octave,
                SynthParam::Waveform,
                SynthParam::FilterKind,
                SynthParam::AmpAttack,
                SynthParam::AmpDecay,
                SynthParam::AmpSustain,
                SynthParam::AmpRelease,
                SynthParam::FilterAttack,
                SynthParam::FilterDecay,
                SynthParam::FilterSustain,
                SynthParam::FilterRelease,
                SynthParam::Gain,
            ]
            .into_iter()
            .map(|param| Param::Synth(id, param))
            .collect(),
        )),
        Some(Instrument::Sampler(_)) => Some((
            "Sampler",
            [
                SamplerParam::Gain,
                SamplerParam::Tune,
                SamplerParam::Start,
                SamplerParam::End,
                SamplerParam::Attack,
                SamplerParam::Release,
            ]
            .into_iter()
            .map(|param| Param::Sampler(id, param))
            .collect(),
        )),
        Some(Instrument::Piano(_)) => Some((
            "Piano",
            PianoParam::ALL
                .into_iter()
                .map(|param| Param::Piano(id, param))
                .collect(),
        )),
        Some(Instrument::Drums(drums)) => Some((
            "Drums",
            (0..drums.pads.len().min(usize::from(u8::MAX)))
                .flat_map(|pad| {
                    [DrumParam::Level, DrumParam::Tune, DrumParam::Decay]
                        .map(|param| Param::Drum(id, pad as u8, param))
                })
                .collect(),
        )),
        Some(Instrument::Plugin(_)) | None => None,
    };
    if let Some((name, params)) = instrument {
        groups.push((name.to_owned(), params));
    }
    for effect in &track.effects {
        let params: Vec<Param> = std::iter::once(EffectParam::Enabled)
            .chain(EffectParam::of(&effect.kind).iter().copied())
            .map(|param| Param::Effect(id, effect.id, param))
            .collect();
        if params.len() > 1 {
            groups.push((effect.kind.name().to_owned(), params));
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SynthParam, TrackId};

    fn lane(param: Param, points: &[(u64, f64)]) -> AutomationLane {
        let mut lane = AutomationLane::new(param);
        for &(tick, value) in points {
            lane.put(tick, value);
        }
        lane
    }

    #[test]
    fn values_hold_before_and_after_and_ramp_between() {
        let track = TrackId::new(1);
        let lane = lane(Param::TrackVolume(track), &[(100, -12.0), (300, 0.0)]);
        assert_eq!(lane.value_at(0.0), Some(-12.0));
        assert_eq!(lane.value_at(1000.0), Some(0.0));
        let middle = lane.value_at(200.0).expect("value");
        assert!(middle > -12.0 && middle < 0.0, "{middle}");
        assert_eq!(
            AutomationLane::new(Param::TrackPan(track)).value_at(5.0),
            None
        );
    }

    #[test]
    fn a_cutoff_sweeps_evenly_in_octaves() {
        let lane = lane(
            Param::Synth(TrackId::new(1), SynthParam::Cutoff),
            &[(0, 100.0), (100, 6400.0)],
        );
        // Halfway between 100 Hz and 6.4 kHz (six octaves) is three octaves up: 800 Hz.
        let middle = lane.value_at(50.0).expect("value");
        assert!((middle - 800.0).abs() < 1.0, "{middle}");
    }

    #[test]
    fn put_keeps_points_in_order_and_one_per_tick() {
        let mut lane = lane(Param::TrackPan(TrackId::new(1)), &[(200, 0.5), (100, -0.5)]);
        lane.put(200, 1.0);
        let ticks: Vec<u64> = lane.points.iter().map(|p| p.tick).collect();
        assert_eq!(ticks, [100, 200]);
        assert_eq!(lane.points[1].value, 1.0);
        lane.put(150, 0.0);
        lane.clear_between(100, 200);
        assert_eq!(lane.points.len(), 2);
    }
}
