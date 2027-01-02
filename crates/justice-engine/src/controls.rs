//! Playing what a track's clips move besides notes: pitch bend and controllers
//! ([`justice_core::controls`]). At the start of every internal block each control's value at
//! that moment goes to the instrument when it changed, as automation does, so an export and
//! live playback do the same. Nothing here allocates once built.

use justice_core::{
    Clip, Track,
    controls::{Control, ControlLane},
};

/// A control the track's clips move.
#[derive(Clone, Debug)]
struct Moved {
    control: Control,
    /// The lanes, by clip: where the clip starts and ends, in the song's ticks.
    lanes: Vec<(u64, u64, ControlLane)>,
    /// What the instrument was told last.
    last: f32,
}

impl Moved {
    /// The value at `tick`: the clip's there, or at rest between clips.
    fn value_at(&self, tick: f64) -> f32 {
        let after = self
            .lanes
            .partition_point(|(start, ..)| *start as f64 <= tick);
        after
            .checked_sub(1)
            .map(|at| &self.lanes[at])
            .filter(|(_, end, _)| tick < *end as f64)
            .and_then(|(start, _, lane)| lane.value_at(tick - *start as f64))
            .unwrap_or_else(|| self.control.rest())
    }
}

/// The controls a track's clips move.
#[derive(Clone, Debug, Default)]
pub(crate) struct Controlled {
    moved: Vec<Moved>,
}

impl Controlled {
    /// Gathers them (off the audio thread).
    pub fn new(track: &Track) -> Self {
        let mut moved: Vec<Moved> = Vec::new();
        for clip in &track.clips {
            let Clip::Midi(clip) = clip else { continue };
            if clip.muted {
                continue;
            }
            for lane in clip.controls.iter().filter(|lane| !lane.points.is_empty()) {
                let at = moved.iter().position(|m| m.control == lane.control);
                let at = at.unwrap_or_else(|| {
                    moved.push(Moved {
                        control: lane.control,
                        lanes: Vec::new(),
                        last: lane.control.rest(),
                    });
                    moved.len() - 1
                });
                let end = clip.start_tick + clip.length_ticks;
                moved[at].lanes.push((clip.start_tick, end, lane.clone()));
            }
        }
        for moved in &mut moved {
            moved.lanes.sort_by_key(|(start, ..)| *start);
        }
        Self { moved }
    }

    /// Tells `set` every control whose value at `tick` is not the one told last; `None`, when
    /// the song is not playing, lets them all rest.
    pub fn apply(&mut self, tick: Option<f64>, mut set: impl FnMut(Control, f32)) {
        for moved in &mut self.moved {
            let value = tick.map_or_else(|| moved.control.rest(), |tick| moved.value_at(tick));
            if value != moved.last {
                moved.last = value;
                set(moved.control, value);
            }
        }
    }

    /// Carries on from `old`, which the same instrument followed until now.
    pub fn carry_on(&mut self, old: &Self) {
        for moved in &mut self.moved {
            if let Some(was) = old.moved.iter().find(|was| was.control == moved.control) {
                moved.last = was.last;
            }
        }
    }

    /// Lets the controls of `old` rest that this one no longer moves.
    pub fn let_go(&self, old: &Self, mut set: impl FnMut(Control, f32)) {
        for was in &old.moved {
            if was.last != was.control.rest()
                && !self.moved.iter().any(|moved| moved.control == was.control)
            {
                set(was.control, was.control.rest());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{ClipId, MidiClip, TrackId, TrackKind};

    fn bent(points: &[(u64, f32)]) -> Track {
        let mut lane = ControlLane::new(Control::PitchBend);
        for &(tick, value) in points {
            lane.put(tick, value);
        }
        let mut clip = MidiClip::new(ClipId::new(2), "Bent", 1_000, 1_000);
        clip.controls.push(lane);
        let mut track = Track::new(TrackId::new(1), "Lead", TrackKind::Instrument);
        track.clips.push(Clip::Midi(clip));
        track
    }

    fn told(controls: &mut Controlled, tick: Option<f64>) -> Vec<f32> {
        let mut told = Vec::new();
        controls.apply(tick, |_, value| told.push(value));
        told
    }

    #[test]
    fn a_clip_bends_while_it_plays_and_lets_go_after() {
        let mut controls = Controlled::new(&bent(&[(0, 0.0), (500, 1.0)]));
        assert!(told(&mut controls, Some(900.0)).is_empty(), "at rest");
        assert_eq!(told(&mut controls, Some(1_250.0)), [0.5]);
        assert_eq!(told(&mut controls, Some(1_700.0)), [1.0]);
        assert!(told(&mut controls, Some(1_800.0)).is_empty(), "no news");
        assert_eq!(told(&mut controls, Some(2_000.0)), [0.0]);
        told(&mut controls, Some(1_700.0));
        assert_eq!(told(&mut controls, None), [0.0], "stopped");
    }

    #[test]
    fn a_lane_taken_out_while_it_bends_lets_go() {
        let mut old = Controlled::new(&bent(&[(0, 0.5)]));
        told(&mut old, Some(1_100.0));
        let mut same = Controlled::new(&bent(&[(0, 0.5)]));
        same.carry_on(&old);
        assert!(told(&mut same, Some(1_100.0)).is_empty());
        let mut rested = Vec::new();
        Controlled::new(&bent(&[])).let_go(&old, |_, value| rested.push(value));
        assert_eq!(rested, [0.0]);
    }
}
