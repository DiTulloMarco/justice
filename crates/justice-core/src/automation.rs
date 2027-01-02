//! Automation: a parameter that changes over the song, as points joined by lines or curves.
//!
//! A lane belongs to a track and names one [`Param`] of it. Its points are in ticks, with
//! values in the parameter's own unit (decibels, hertz, …). Between two points the value
//! moves in a straight line on the parameter's control scale, so a cutoff sweeps as its knob
//! would (evenly in octaves), and a volume evenly in decibels; a point's `curve` bends the
//! segment after it into an exponential ease, slow then fast or fast then slow. Before the first point the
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
    /// How the segment to the next point bends, -1..=1: 0 is straight, above 0 it starts
    /// slowly and ends fast, below 0 the other way round.
    #[serde(default, skip_serializing_if = "is_straight")]
    pub curve: f64,
}

// Serde's `skip_serializing_if` passes a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_straight(curve: &f64) -> bool {
    *curve == 0.0
}

/// How steep the bend of a segment with curve ±1 is.
const CURVE_STEEPNESS: f64 = 6.0;

/// Where a bent segment is at `t` (0..=1 of the way along), as a fraction of its rise.
#[must_use]
pub fn bend(t: f64, curve: f64) -> f64 {
    let curve = curve.clamp(-1.0, 1.0);
    if curve.abs() < 1e-6 {
        return t;
    }
    let k = curve * CURVE_STEEPNESS;
    (k * t).exp_m1() / k.exp_m1()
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
                spec.from_normalized(from + (to - from) * bend(t, a.curve))
            }
        };
        Some(spec.quantize(value))
    }

    /// Puts a point at `tick`, replacing the value of one already there (its curve stays);
    /// keeps the points in order.
    pub fn put(&mut self, tick: u64, value: f64) {
        self.put_curved(tick, value, None);
    }

    /// Puts a point at `tick` with `curve` (`None` keeps the curve of one already there, or
    /// is straight).
    pub fn put_curved(&mut self, tick: u64, value: f64, curve: Option<f64>) {
        let value = self.param.spec().quantize(value);
        match self.points.binary_search_by_key(&tick, |p| p.tick) {
            Ok(index) => {
                let point = &mut self.points[index];
                point.value = value;
                if let Some(curve) = curve {
                    point.curve = curve.clamp(-1.0, 1.0);
                }
            }
            Err(index) => self.points.insert(
                index,
                AutomationPoint {
                    tick,
                    value,
                    curve: curve.unwrap_or(0.0).clamp(-1.0, 1.0),
                },
            ),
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
    use crate::{DrumParam, Instrument, PianoParam, SamplerParam, SynthParam};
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
                .flat_map(|pad| DrumParam::ALL.map(|param| Param::Drum(id, pad as u8, param)))
                .collect(),
        )),
        Some(Instrument::Plugin(_)) | None => None,
    };
    if let Some((name, params)) = instrument {
        groups.push((name.to_owned(), params));
    }
    groups.extend(of_effects(id, &track.effects));
    groups
}

/// The master's automatable parameters, grouped as [`automatable`] does a track's.
#[must_use]
pub fn automatable_on_master(project: &crate::Project) -> Vec<(String, Vec<Param>)> {
    let master = vec![
        Param::MasterVolume,
        Param::MasterLimiter,
        Param::MasterCeiling,
    ];
    std::iter::once(("Master".to_owned(), master))
        .chain(of_effects(crate::TrackId::MASTER, &project.master.effects))
        .collect()
}

/// The parameters of the built-in ones among `owner`'s effects, grouped by effect.
fn of_effects(owner: crate::TrackId, effects: &[crate::Effect]) -> Vec<(String, Vec<Param>)> {
    use crate::EffectParam;
    let mut groups = Vec::new();
    for effect in effects {
        let params: Vec<Param> = std::iter::once(EffectParam::Enabled)
            .chain(EffectParam::of(&effect.kind).iter().copied())
            .map(|param| Param::Effect(owner, effect.id, param))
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
    fn the_masters_own_and_its_effects_controls_are_listed() {
        use crate::{Effect, EffectId, EffectKind, SaturationSettings, TrackId};
        let mut project = crate::demo::demo_project(
            "Master",
            crate::SampleRate::new(48_000).expect("rate"),
            crate::Tempo::new(120.0).expect("tempo"),
        );
        let id = EffectId::new(project.alloc_id());
        let kind = EffectKind::Saturation(SaturationSettings::default());
        project.master.effects.push(Effect::new(id, kind));
        let groups = automatable_on_master(&project);
        assert_eq!(groups.len(), 2);
        for param in groups.iter().flat_map(|(_, params)| params) {
            assert_eq!(param.track(), None, "{param:?}");
            assert!(param.get(&project).is_ok(), "{param:?}");
        }
        assert!(
            groups[1]
                .1
                .iter()
                .all(|param| matches!(param, Param::Effect(TrackId::MASTER, of, _) if *of == id))
        );
        // The usual ceiling is not written: such songs stay as they were.
        let text = |project: &crate::Project| serde_json::to_string(project).expect("json");
        assert!(!text(&project).contains("ceiling"));
        project.master.limiter_ceiling_db = -3.0;
        let back: crate::Project = serde_json::from_str(&text(&project)).expect("read");
        assert_eq!(back, project);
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

    #[test]
    fn a_curve_bends_the_segment_after_its_point() {
        assert_eq!(bend(0.3, 0.0), 0.3);
        for curve in [-1.0, -0.4, 0.4, 1.0] {
            assert!(bend(0.0, curve).abs() < 1e-12);
            assert!((bend(1.0, curve) - 1.0).abs() < 1e-12);
        }
        // Above 0 it starts slowly; below, fast; the two mirror each other.
        assert!(bend(0.5, 0.5) < 0.5);
        assert!(bend(0.5, -0.5) > 0.5);
        assert!((bend(0.25, 0.5) + bend(0.75, -0.5) - 1.0).abs() < 1e-12);
        // Rising evenly in t, it never goes back.
        let samples: Vec<f64> = (0..=20).map(|i| bend(f64::from(i) / 20.0, 1.0)).collect();
        assert!(samples.windows(2).all(|w| w[1] >= w[0]));

        let mut lane = lane(Param::TrackPan(TrackId::new(1)), &[(0, -1.0), (100, 1.0)]);
        let straight = lane.value_at(50.0).expect("value");
        lane.put_curved(0, -1.0, Some(0.8));
        let bent = lane.value_at(50.0).expect("value");
        assert!(bent < straight - 0.1, "{bent} vs {straight}");
        // Moving the point's value keeps its curve; out of range is clamped.
        lane.put(0, -0.5);
        assert_eq!(lane.points[0].curve, 0.8);
        lane.put_curved(0, -0.5, Some(3.0));
        assert_eq!(lane.points[0].curve, 1.0);
    }

    #[test]
    fn a_straight_point_is_saved_as_before_and_old_points_load_straight() {
        let point = AutomationPoint {
            tick: 10,
            value: 0.5,
            curve: 0.0,
        };
        let text = serde_json::to_string(&point).expect("save");
        assert!(!text.contains("curve"), "{text}");
        let old: AutomationPoint =
            serde_json::from_str(r#"{"tick":10,"value":0.5}"#).expect("load");
        assert_eq!(old, point);
        let bent = AutomationPoint {
            curve: -0.25,
            ..point
        };
        let back: AutomationPoint =
            serde_json::from_str(&serde_json::to_string(&bent).expect("save")).expect("load");
        assert_eq!(back, bent);
    }
}
