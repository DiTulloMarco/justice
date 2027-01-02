//! What a MIDI clip moves besides its notes: pitch bend, the mod wheel and the other
//! controllers, each a lane of points.
//!
//! Between two points the value goes straight from one to the other; it holds before the first
//! and after the last. Ticks are from the clip's start, as its notes' are. Where no clip with
//! a lane plays, the control rests ([`Control::rest`]).

use serde::{Deserialize, Serialize};

/// A control a clip can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    /// The pitch wheel: -1 (down two semitones, as most sounds take it) to 1.
    PitchBend,
    /// A controller by its MIDI number, 0..=119: 0 to 1.
    Cc(u8),
}

impl Control {
    /// The mod wheel.
    pub const MOD_WHEEL: Self = Self::Cc(1);
    /// Expression: a second volume, for swells.
    pub const EXPRESSION: Self = Self::Cc(11);
    /// The sustain pedal: down from 0.5.
    pub const SUSTAIN: Self = Self::Cc(64);

    /// The least and the most it goes to.
    #[must_use]
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::PitchBend => (-1.0, 1.0),
            Self::Cc(_) => (0.0, 1.0),
        }
    }

    /// Where it is when nothing moves it: the volume and expression up, the rest at 0.
    #[must_use]
    pub fn rest(self) -> f32 {
        match self {
            Self::Cc(7 | 11) => 1.0,
            _ => 0.0,
        }
    }

    /// Whether it exists: numbers from 120 on are not controllers but commands.
    #[must_use]
    pub fn is_valid(self) -> bool {
        !matches!(self, Self::Cc(120..))
    }
}

/// A value at a place.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlPoint {
    /// Ticks from the clip's start.
    pub tick: u64,
    /// The value, within [`Control::range`].
    pub value: f32,
}

/// One control's movement in a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlLane {
    /// What it moves.
    pub control: Control,
    /// Points by tick, at most one on a tick.
    pub points: Vec<ControlPoint>,
}

impl ControlLane {
    /// A lane without points.
    #[must_use]
    pub fn new(control: Control) -> Self {
        Self {
            control,
            points: Vec::new(),
        }
    }

    /// The value at `tick`; none without points.
    #[must_use]
    pub fn value_at(&self, tick: f64) -> Option<f32> {
        let after = self.points.partition_point(|p| p.tick as f64 <= tick);
        let before = after.checked_sub(1).map(|at| self.points[at]);
        match (before, self.points.get(after)) {
            (None, None) => None,
            (Some(point), None) => Some(point.value),
            (None, Some(point)) => Some(point.value),
            (Some(a), Some(b)) => {
                let along = (tick - a.tick as f64) / (b.tick - a.tick) as f64;
                Some(a.value + (b.value - a.value) * along as f32)
            }
        }
    }

    /// Puts a point at `tick`, in place of one that is there.
    pub fn put(&mut self, tick: u64, value: f32) {
        let (low, high) = self.control.range();
        let value = if value.is_finite() {
            value.clamp(low, high)
        } else {
            self.control.rest()
        };
        let point = ControlPoint { tick, value };
        match self.points.binary_search_by_key(&tick, |p| p.tick) {
            Ok(at) => self.points[at] = point,
            Err(at) => self.points.insert(at, point),
        }
    }

    /// The part from `from` up to `to`, its ticks from `from`, sounding as it did there: what
    /// a split or a trimmed clip keeps.
    #[must_use]
    pub fn between(&self, from: u64, to: u64) -> Self {
        let mut part = Self::new(self.control);
        if to <= from {
            return part;
        }
        part.points = self
            .points
            .iter()
            .filter(|p| (from..to).contains(&p.tick))
            .map(|p| ControlPoint {
                tick: p.tick - from,
                value: p.value,
            })
            .collect();
        for tick in [from, to - 1] {
            if let Some(value) = self.value_at(tick as f64)
                && part.value_at((tick - from) as f64) != Some(value)
            {
                part.put(tick - from, value);
            }
        }
        part
    }

    /// Takes out the points a straight line between their neighbours passes within `close` of:
    /// a recorded wheel sends hundreds.
    pub fn thin(&mut self, close: f32) {
        if self.points.len() < 3 {
            return;
        }
        // Ramer-Douglas-Peucker, on a stack of its own.
        let points = &self.points;
        let mut keep = vec![false; points.len()];
        (keep[0], keep[points.len() - 1]) = (true, true);
        let mut spans = vec![(0, points.len() - 1)];
        while let Some((first, last)) = spans.pop() {
            let (a, b) = (points[first], points[last]);
            let furthest = (first + 1..last)
                .map(|at| {
                    let p = points[at];
                    let along = (p.tick - a.tick) as f32 / (b.tick - a.tick) as f32;
                    (
                        at,
                        (p.value - (a.value + (b.value - a.value) * along)).abs(),
                    )
                })
                .max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((at, apart)) = furthest
                && apart > close
            {
                keep[at] = true;
                spans.extend([(first, at), (at, last)]);
            }
        }
        let mut kept = keep.into_iter();
        self.points.retain(|_| kept.next().unwrap_or(true));
    }
}

/// What is wrong with a clip's lanes, if anything.
pub(crate) fn fault(lanes: &[ControlLane]) -> Option<&'static str> {
    for (at, lane) in lanes.iter().enumerate() {
        let (low, high) = lane.control.range();
        if !lane.control.is_valid() {
            return Some("a controller's number is at most 119");
        }
        if lanes[..at]
            .iter()
            .any(|other| other.control == lane.control)
        {
            return Some("a control has two lanes");
        }
        if lane
            .points
            .windows(2)
            .any(|pair| pair[0].tick >= pair[1].tick)
        {
            return Some("a lane's points must be sorted, at most one on a tick");
        }
        if !lane.points.iter().all(|p| (low..=high).contains(&p.value)) {
            return Some("a value is out of its control's range");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(points: &[(u64, f32)]) -> ControlLane {
        let mut lane = ControlLane::new(Control::PitchBend);
        for &(tick, value) in points {
            lane.put(tick, value);
        }
        lane
    }

    #[test]
    fn values_go_straight_between_points_and_hold_outside() {
        let bend = lane(&[(100, 0.0), (200, 1.0)]);
        assert_eq!(bend.value_at(0.0), Some(0.0));
        assert_eq!(bend.value_at(150.0), Some(0.5));
        assert_eq!(bend.value_at(900.0), Some(1.0));
        assert_eq!(lane(&[]).value_at(5.0), None);
        assert_eq!(lane(&[(3, 7.0)]).points[0].value, 1.0, "within its range");
    }

    #[test]
    fn a_part_sounds_as_it_did() {
        let bend = lane(&[(0, 0.0), (400, 1.0), (800, -1.0)]);
        let (left, right) = (bend.between(0, 300), bend.between(300, 1_000));
        for tick in [0, 100, 299] {
            let (was, is) = (bend.value_at(tick as f64), left.value_at(tick as f64));
            assert!((was.unwrap() - is.unwrap()).abs() < 1e-5, "{tick}");
        }
        for tick in [300, 400, 650, 999] {
            let was = bend.value_at(tick as f64);
            let is = right.value_at((tick - 300) as f64);
            assert!((was.unwrap() - is.unwrap()).abs() < 1e-5, "{tick}");
        }
    }

    #[test]
    fn thinning_keeps_the_shape() {
        let mut bend = ControlLane::new(Control::PitchBend);
        for tick in 0..=200 {
            bend.put(tick, 1.0 - (tick as f32 / 100.0 - 1.0).abs());
        }
        let before = bend.clone();
        bend.thin(0.01);
        assert_eq!(bend.points.len(), 3);
        for tick in 0..=200 {
            let (was, is) = (before.value_at(tick.into()), bend.value_at(tick.into()));
            assert!((was.unwrap() - is.unwrap()).abs() <= 0.011, "{tick}");
        }
    }

    #[test]
    fn lanes_are_checked() {
        assert_eq!(fault(&[lane(&[(0, 0.5)])]), None);
        assert!(fault(&[lane(&[]), lane(&[])]).is_some());
        assert!(fault(&[ControlLane::new(Control::Cc(123))]).is_some());
        let mut wrong = lane(&[(0, 0.5), (5, 0.1)]);
        wrong.points[1].tick = 0;
        assert!(fault(&[wrong]).is_some());
    }
}
