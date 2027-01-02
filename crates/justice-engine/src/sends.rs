//! Sends: part of a track's signal goes to return tracks (bus tracks), which run it through
//! their own effects and add it to the master.
//!
//! A send taps the track after its effects: before its volume and pan (pre-fader), or after
//! them (post-fader, the default; the tap applies the volume and pan itself, so a send
//! keeps flowing from a track that solo silences elsewhere only when its return is the one
//! soloed). Each return's input is summed for a span of frames, then the return renders
//! after every other track. Its buffers come with the program: nothing here allocates.

use justice_core::{Project, Track, TrackId, TrackKind, TrackSend, groups};
use justice_dsp::math::{db_to_linear, equal_power_pan};
use justice_dsp::smooth::step;

/// The gain per side of a pan as a balance: both sides whole in the centre, one turned down
/// towards the other.
fn balance(pan: f32) -> (f32, f32) {
    let (left, right) = equal_power_pan(pan);
    let loudest = left.max(right).max(f32::EPSILON);
    (left / loudest, right / loudest)
}

/// The gain per side of a track's own pan. A group's is a balance: its members are panned
/// already, and grouping them must not turn them down.
pub(crate) fn pan_gains(group: bool, pan: f32) -> (f32, f32) {
    if group {
        balance(pan)
    } else {
        equal_power_pan(pan)
    }
}

/// One send of a track, as the audio thread plays it.
#[derive(Clone, Debug)]
pub(crate) struct SendTap {
    /// The return track.
    pub to: TrackId,
    /// The return's index among the tracks.
    pub bus: usize,
    pub level_db: f32,
    pub pre_fader: bool,
    /// 1, but for a group: what the pan of its centred members took, since the return pans
    /// again. A send on a group then gives what the same send on each of those would.
    pub makeup: f32,
    /// Whether the track feeds this return at all: not muted, and not silenced by a solo
    /// elsewhere (a soloed return still hears its tracks).
    pub flows: bool,
    /// The gain per side now, gliding to [`SendTap::target`].
    pub current: [f32; 2],
    /// Waits like the track does (see [`crate::latency`]), so returns line up.
    pub delay: crate::latency::Delay,
}

impl SendTap {
    /// The gain per side for a track at `volume_db` and `pan`. After the fader, the pan
    /// is a balance (the centre is unity, a side only turns the other down): the return
    /// pans the signal again, so the pan law is not applied twice, and pre and post match
    /// at 0 dB in the centre.
    pub fn target(&self, volume_db: f32, pan: f32) -> [f32; 2] {
        if !self.flows {
            return [0.0; 2];
        }
        let level = TrackSend::gain(self.level_db) * self.makeup;
        if self.pre_fader {
            [level; 2]
        } else {
            let gain = level * db_to_linear(volume_db);
            // Not through `balance`: in another order this rounds differently, and songs made
            // before would no longer come out bit for bit.
            let (left, right) = equal_power_pan(pan);
            let loudest = left.max(right).max(f32::EPSILON);
            [gain * left / loudest, gain * right / loudest]
        }
    }
}

/// Whether the solo state lets anything through `track`'s own output.
fn soloed_in(project: &Project, track: &Track, any_solo: bool) -> bool {
    !any_solo || groups::solo_lets_through(project, track)
}

/// Whether `track` sends to a soloed return.
fn sends_to_solo(project: &Project, track: &Track) -> bool {
    let mut returns = project.tracks.iter().filter(|bus| bus.solo);
    returns.any(|bus| bus.kind == TrackKind::Bus && track.send_to(bus.id).is_some())
}

/// Whether a track other than a return sounds: soloed (itself or by its groups) while
/// something is, else not muted. What a group around it sends to a soloed return goes on
/// too: the group itself is silent then, so only the return is heard.
pub(crate) fn track_audible(project: &Project, track: &Track, any_solo: bool) -> bool {
    if any_solo {
        groups::solo_lets_through(project, track)
            || (!track.mute
                && groups::groups_of(project, track)
                    .iter()
                    .any(|group| sends_to_solo(project, group)))
    } else {
        !track.mute
    }
}

/// The place among the tracks of the group `track` plays into.
pub(crate) fn group_place(project: &Project, track: &Track) -> Option<usize> {
    let group = groups::group_of(project, track)?.id;
    project.tracks.iter().position(|other| other.id == group)
}

/// A track's sends to the project's returns, each delayed by `delay` frames. Sends to a
/// track that is missing or not a return are left out.
pub(crate) fn taps(project: &Project, track: &Track, delay: u32) -> Vec<SendTap> {
    if track.kind == TrackKind::Bus {
        return Vec::new();
    }
    let any_solo = project.tracks.iter().any(|track| track.solo);
    // A muted group silences all its members do, their sends too.
    let muted = track.mute
        || groups::groups_of(project, track)
            .iter()
            .any(|group| group.mute);
    track
        .sends
        .iter()
        .filter_map(|send| {
            let bus = project
                .tracks
                .iter()
                .position(|other| other.id == send.to && other.kind == TrackKind::Bus)?;
            let to = &project.tracks[bus];
            let flows = !muted && (soloed_in(project, track, any_solo) || to.solo);
            let mut tap = SendTap {
                to: send.to,
                bus,
                level_db: send.level_db,
                pre_fader: send.pre_fader,
                makeup: if track.kind == TrackKind::Group {
                    1.0 / equal_power_pan(0.0).0
                } else {
                    1.0
                },
                flows,
                current: [0.0; 2],
                delay: crate::latency::Delay::new(delay),
            };
            tap.current = tap.target(track.volume_db, track.pan);
            Some(tap)
        })
        .collect()
}

/// Whether a return track sounds: not muted and, while something is soloed, soloed itself
/// or fed by a soloed track.
pub(crate) fn return_audible(project: &Project, bus: &Track) -> bool {
    if bus.mute {
        return false;
    }
    let any_solo = project.tracks.iter().any(|track| track.solo);
    !any_solo
        || bus.solo
        || project.tracks.iter().any(|track| {
            groups::solo_lets_through(project, track)
                && !track.mute
                && track
                    .send_to(bus.id)
                    .is_some_and(|send| TrackSend::gain(send.level_db) > 0.0)
        })
}

/// Input buffers for the returns and the groups, by track index (empty for other tracks).
pub(crate) fn inputs(project: &Project, frames: usize) -> Vec<[Vec<f32>; 2]> {
    project
        .tracks
        .iter()
        .map(|track| {
            if matches!(track.kind, TrackKind::Bus | TrackKind::Group) {
                [vec![0.0; frames], vec![0.0; frames]]
            } else {
                [Vec::new(), Vec::new()]
            }
        })
        .collect()
}

/// Clears the returns' and groups' inputs for a span of `frames`.
pub(crate) fn clear(inputs: &mut [[Vec<f32>; 2]], frames: usize) {
    for [left, right] in inputs {
        if !left.is_empty() {
            left[..frames].fill(0.0);
            right[..frames].fill(0.0);
        }
    }
}

/// Adds a track's signal after its effects, `source`, to its returns' inputs through its
/// sends, gliding each send's gain by `glide` per sample. `scratch` holds a delayed send.
pub(crate) fn feed(
    taps: &mut [SendTap],
    volume_db: f32,
    pan: f32,
    source: [&[f32]; 2],
    glide: f32,
    inputs: &mut [[Vec<f32>; 2]],
    scratch: &mut [impl AsMut<[f32]>; 2],
) {
    let frames = source[0].len().min(source[1].len());
    for tap in taps {
        let target = tap.target(volume_db, pan);
        if target == [0.0; 2] && tap.current == [0.0; 2] {
            continue;
        }
        let Some([in_l, in_r]) = inputs.get_mut(tap.bus) else {
            continue;
        };
        if in_l.len() < frames {
            continue;
        }
        if tap.delay.frames() == 0 {
            for index in 0..frames {
                let gain_l = step(&mut tap.current[0], target[0], glide);
                let gain_r = step(&mut tap.current[1], target[1], glide);
                in_l[index] += source[0][index] * gain_l;
                in_r[index] += source[1][index] * gain_r;
            }
        } else {
            let [scratch_l, scratch_r] = scratch;
            let (scratch_l, scratch_r) = (
                &mut scratch_l.as_mut()[..frames],
                &mut scratch_r.as_mut()[..frames],
            );
            for index in 0..frames {
                let gain_l = step(&mut tap.current[0], target[0], glide);
                let gain_r = step(&mut tap.current[1], target[1], glide);
                scratch_l[index] = source[0][index] * gain_l;
                scratch_r[index] = source[1][index] * gain_r;
            }
            tap.delay.process(scratch_l, scratch_r);
            for index in 0..frames {
                in_l[index] += scratch_l[index];
                in_r[index] += scratch_r[index];
            }
        }
    }
}
