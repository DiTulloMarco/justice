//! Automation that goes with clips: when a clip moves or is copied, what its track's lanes do
//! under it goes along.
//!
//! A lane goes along when it has a point under the clip. On another track only what both
//! tracks have goes: volume, pan and the sends to the same returns; the rest stays. Around the
//! place left and the place taken, the lanes keep the values they had.

use crate::{AutomationLane, AutomationPoint, ClipId, Param, Track, TrackId};
use std::sync::Arc;

/// A stretch of one lane on its way to another place.
struct Stretch {
    from: TrackId,
    param: Param,
    start: u64,
    length: u64,
    /// The values at its first and last tick, and its points, by the song's ticks.
    edges: (f64, f64),
    points: Vec<AutomationPoint>,
    to: TrackId,
    at: u64,
}

/// The same control on another track, when it is one that every track has.
pub(crate) fn on_track(param: Param, to: &Track) -> Option<Param> {
    match param {
        Param::TrackVolume(_) => Some(Param::TrackVolume(to.id)),
        Param::TrackPan(_) => Some(Param::TrackPan(to.id)),
        Param::Send(_, bus) => to
            .sends
            .iter()
            .any(|send| send.to == bus)
            .then_some(Param::Send(to.id, bus)),
        _ => None,
    }
}

/// Where the control of `track` stands without automation.
fn resting(param: Param, track: &Track) -> Option<f64> {
    match param {
        Param::TrackVolume(_) => Some(f64::from(track.volume_db)),
        Param::TrackPan(_) => Some(f64::from(track.pan)),
        Param::Send(_, bus) => Some(f64::from(track.send_level(bus))),
        _ => None,
    }
}

/// Puts a point only where the lane does not have that value already.
fn hold(lane: &mut AutomationLane, tick: u64, value: f64) {
    if lane.value_at(tick as f64) != Some(value) {
        lane.put(tick, value);
    }
}

/// Takes the points from `from` up to `to` out; the values before and after stay.
fn take_out(lane: &mut AutomationLane, from: u64, to: u64) {
    let before = lane.points.first().is_some_and(|p| p.tick < from);
    let after = lane.points.last().is_some_and(|p| p.tick >= to);
    let ends = (
        from.checked_sub(1).and_then(|at| lane.value_at(at as f64)),
        lane.value_at(to as f64),
    );
    lane.points.retain(|p| p.tick < from || p.tick >= to);
    if before && let (Some(at), Some(value)) = (from.checked_sub(1), ends.0) {
        hold(lane, at, value);
    }
    if after && let Some(value) = ends.1 {
        hold(lane, to, value);
    }
}

/// Writes `stretch` into `lane`, over what was there. `rest` is the value outside it for a lane
/// that has none yet.
fn write(lane: &mut AutomationLane, stretch: &Stretch, rest: Option<f64>) {
    let (at, end) = (stretch.at, stretch.at + stretch.length);
    let value = |tick: u64| lane.value_at(tick as f64).or(rest);
    let (before, after) = (at.checked_sub(1).and_then(value), value(end));
    lane.points.retain(|p| p.tick < at || p.tick >= end);
    if let (Some(tick), Some(before)) = (at.checked_sub(1), before) {
        lane.put(tick, before);
    }
    if let Some(after) = after {
        lane.put(end, after);
    }
    for point in &stretch.points {
        let tick = point.tick - stretch.start + at;
        lane.put_curved(tick, point.value, Some(point.curve));
    }
    // A lane with nothing around it holds its first and last values by itself.
    if before.is_some() {
        hold(lane, at, stretch.edges.0);
    }
    if after.is_some() {
        hold(lane, end - 1, stretch.edges.1);
    }
}

/// `after` with the automation of `base` that was under clips moved along with them. `pairs`
/// are the clips, as they are in `base` and in `after`: twice the same when moved, the
/// original and its copy when copied. `copied` leaves the originals' automation too.
#[must_use]
pub fn carry(
    base: &[Arc<Track>],
    after: &[Arc<Track>],
    pairs: &[(ClipId, ClipId)],
    copied: bool,
) -> Vec<Arc<Track>> {
    let mut tracks = after.to_vec();
    if base.iter().all(|track| track.automation.is_empty()) {
        return tracks;
    }
    let find = |tracks: &[Arc<Track>], id: ClipId| {
        tracks.iter().find_map(|track| {
            let clip = track.clips.iter().find(|clip| clip.id() == id)?;
            Some((track.id, clip.start_tick(), clip.length_ticks()))
        })
    };
    // From where, how long, to where; clips side by side that go together are one.
    let mut moves: Vec<(TrackId, u64, u64, TrackId, u64)> = pairs
        .iter()
        .filter_map(|&(old, new)| {
            let (from, start, length) = find(base, old)?;
            let (to, at, _) = find(after, new)?;
            (length > 0 && (from, start) != (to, at)).then_some((from, start, length, to, at))
        })
        .collect();
    moves.sort_unstable();
    moves.dedup_by(|next, last| {
        let joined =
            (last.0, last.1 + last.2, last.3, last.4 + last.2) == (next.0, next.1, next.3, next.4);
        if joined {
            last.2 += next.2;
        }
        joined
    });

    let mut stretches = Vec::new();
    for (from, start, length, to, at) in moves {
        let (Some(source), Some(target)) = (
            base.iter().find(|track| track.id == from),
            after.iter().find(|track| track.id == to),
        ) else {
            continue;
        };
        for lane in &source.automation {
            let points: Vec<AutomationPoint> = lane
                .points
                .iter()
                .filter(|p| (start..start + length).contains(&p.tick))
                .copied()
                .collect();
            let there = if from == to {
                // Gone since it was copied, perhaps with its device.
                target
                    .automation
                    .iter()
                    .any(|other| other.param == lane.param)
                    .then_some(lane.param)
            } else {
                on_track(lane.param, target)
            };
            let edges = (
                lane.value_at(start as f64),
                lane.value_at((start + length - 1) as f64),
            );
            if let (false, Some(param), (Some(first), Some(last))) =
                (points.is_empty(), there, edges)
            {
                stretches.push((
                    lane.param,
                    Stretch {
                        from,
                        param,
                        start,
                        length,
                        edges: (first, last),
                        points,
                        to,
                        at,
                    },
                ));
            }
        }
    }
    // All are taken out before any is put down: they may land where another one was.
    if !copied {
        for (param, stretch) in &stretches {
            if let Some(lane) = lane_of(&mut tracks, stretch.from, *param) {
                take_out(lane, stretch.start, stretch.start + stretch.length);
            }
        }
    }
    for (_, stretch) in &stretches {
        let Some(track) = tracks.iter_mut().find(|track| track.id == stretch.to) else {
            continue;
        };
        let track = Arc::make_mut(track);
        let rest = resting(stretch.param, track);
        let known = track
            .automation
            .iter()
            .position(|lane| lane.param == stretch.param);
        let place = known.unwrap_or_else(|| {
            track.automation.push(AutomationLane::new(stretch.param));
            track.automation.len() - 1
        });
        // On its own track a lane emptied by the move holds what comes down.
        let rest = rest.filter(|_| known.is_none());
        write(&mut track.automation[place], stretch, rest);
    }
    // A lane that has all gone to another track: the control is its fader's again.
    for (param, stretch) in &stretches {
        if lane_of(&mut tracks, stretch.from, *param).is_some_and(|lane| lane.points.is_empty())
            && let Some(track) = tracks.iter_mut().find(|track| track.id == stretch.from)
        {
            Arc::make_mut(track)
                .automation
                .retain(|lane| lane.param != *param);
        }
    }
    tracks
}

fn lane_of(tracks: &mut [Arc<Track>], track: TrackId, param: Param) -> Option<&mut AutomationLane> {
    let track = tracks.iter_mut().find(|other| other.id == track)?;
    let place = track
        .automation
        .iter()
        .position(|lane| lane.param == param)?;
    Some(&mut Arc::make_mut(track).automation[place])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, MidiClip, TrackKind};

    fn clip(id: u64, start: u64, length: u64) -> Clip {
        Clip::Midi(MidiClip {
            id: ClipId::new(id),
            name: "C".into(),
            start_tick: start,
            length_ticks: length,
            notes: Arc::default(),
            muted: false,
            swing: crate::Swing::default(),
            controls: Vec::new(),
        })
    }

    fn track(id: u64, clips: Vec<Clip>, volume: &[(u64, f64)]) -> Arc<Track> {
        let mut track = Track::new(TrackId::new(id), "T", TrackKind::Instrument);
        track.volume_db = -6.0;
        track.clips = clips;
        if !volume.is_empty() {
            let mut lane = AutomationLane::new(Param::TrackVolume(track.id));
            for &(tick, value) in volume {
                lane.put(tick, value);
            }
            track.automation.push(lane);
        }
        Arc::new(track)
    }

    /// The same track with its clips elsewhere.
    fn with(track: &Arc<Track>, clips: Vec<Clip>) -> Arc<Track> {
        let mut track = Arc::clone(track);
        Arc::make_mut(&mut track).clips = clips;
        track
    }

    fn same(id: u64) -> (ClipId, ClipId) {
        (ClipId::new(id), ClipId::new(id))
    }

    fn points(track: &Track) -> Vec<(u64, f64)> {
        track.automation[0]
            .points
            .iter()
            .map(|p| (p.tick, p.value))
            .collect()
    }

    fn at(track: &Track, tick: u64) -> f64 {
        track.automation[0].value_at(tick as f64).expect("a value")
    }

    #[test]
    fn a_lane_all_under_the_clip_just_moves() {
        let base = [track(
            1,
            vec![clip(9, 100, 100)],
            &[(100, -12.0), (150, 0.0)],
        )];
        let after = [with(&base[0], vec![clip(9, 500, 100)])];
        let moved = carry(&base, &after, &[same(9)], false);
        assert_eq!(points(&moved[0]), [(500, -12.0), (550, 0.0)]);
        // Back again, it is as it was.
        let back = carry(&moved, &base_clips(&moved, 100), &[same(9)], false);
        assert_eq!(points(&back[0]), [(100, -12.0), (150, 0.0)]);
    }

    fn base_clips(tracks: &[Arc<Track>], start: u64) -> Vec<Arc<Track>> {
        vec![with(&tracks[0], vec![clip(9, start, 100)])]
    }

    #[test]
    fn what_is_around_both_places_keeps_its_values() {
        let volume = [(0, -3.0), (120, -20.0), (160, -10.0), (1_000, -3.0)];
        let base = [track(1, vec![clip(9, 100, 100)], &volume)];
        let after = [with(&base[0], vec![clip(9, 400, 100)])];
        let moved = carry(&base, &after, &[same(9)], false);
        let old = |tick| at(&base[0], tick);
        let new = |tick| at(&moved[0], tick);
        for into in [0, 20, 40, 60, 99] {
            assert!((new(400 + into) - old(100 + into)).abs() < 1e-6, "{into}");
        }
        for tick in [0, 50, 99, 200, 1_000] {
            assert!((new(tick) - old(tick)).abs() < 1e-6, "{tick}");
        }
    }

    #[test]
    fn a_copy_leaves_the_original_s() {
        let base = [track(1, vec![clip(9, 0, 100)], &[(0, -12.0), (50, 0.0)])];
        let after = [with(&base[0], vec![clip(9, 0, 100), clip(10, 100, 100)])];
        let pair = (ClipId::new(9), ClipId::new(10));
        let copied = carry(&base, &after, &[pair], true);
        assert_eq!((at(&copied[0], 0), at(&copied[0], 50)), (-12.0, 0.0));
        assert_eq!((at(&copied[0], 100), at(&copied[0], 150)), (-12.0, 0.0));
    }

    #[test]
    fn on_another_track_the_fader_holds_around_it() {
        let base = [
            track(1, vec![clip(9, 100, 100)], &[(100, -12.0), (150, 0.0)]),
            track(2, vec![], &[]),
        ];
        let after = [
            with(&base[0], vec![]),
            with(&base[1], vec![clip(9, 100, 100)]),
        ];
        let moved = carry(&base, &after, &[same(9)], false);
        assert!(moved[0].automation.is_empty());
        assert_eq!(
            moved[1].automation[0].param,
            Param::TrackVolume(TrackId::new(2))
        );
        let new = |tick| at(&moved[1], tick);
        assert_eq!(
            (new(0), new(99), new(200), new(900)),
            (-6.0, -6.0, -6.0, -6.0)
        );
        assert_eq!((new(100), new(150), new(199)), (-12.0, 0.0, 0.0));
    }

    #[test]
    fn clips_side_by_side_go_as_one() {
        let volume = [(0, -30.0), (200, 0.0)];
        let base = [track(1, vec![clip(8, 0, 100), clip(9, 100, 101)], &volume)];
        let after = [with(
            &base[0],
            vec![clip(8, 1_000, 100), clip(9, 1_100, 101)],
        )];
        let moved = carry(&base, &after, &[same(8), same(9)], false);
        assert_eq!(points(&moved[0]), [(1_000, -30.0), (1_200, 0.0)]);
    }

    #[test]
    fn a_lane_without_a_point_under_the_clip_stays() {
        let base = [track(1, vec![clip(9, 100, 100)], &[(0, -3.0), (900, 0.0)])];
        let after = [with(&base[0], vec![clip(9, 300, 100)])];
        let moved = carry(&base, &after, &[same(9)], false);
        assert_eq!(points(&moved[0]), points(&base[0]));
    }
}
