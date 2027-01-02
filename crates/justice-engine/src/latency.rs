//! Plugin delay compensation: a plugin that reports latency plays late, so every other
//! track is delayed to match. Each track waits for `max - its own latency` frames; the
//! whole mix is then `max` frames late, which an export trims off its start.

use crate::plugin::PluginSlots;
use justice_core::{Project, Track};

/// How late a track's output is: the latencies of its plugin instrument and its enabled
/// plugin effects, in a row.
#[must_use]
pub fn track_latency(track: &Track, plugins: &PluginSlots) -> u32 {
    // A plugin instrument also plays a block late (see `PluginInstrument`).
    let instrument = plugins.get(&(track.id, None)).map_or(0, |slot| {
        slot.latency()
            .saturating_add(crate::plugin::INSTRUMENT_LATENCY)
    });
    instrument.saturating_add(effects_latency(track.id, &track.effects, plugins))
}

/// The latencies of the enabled plugin effects of `owner` (a track, or the master).
fn effects_latency(
    owner: justice_core::TrackId,
    effects: &[justice_core::Effect],
    plugins: &PluginSlots,
) -> u32 {
    effects
        .iter()
        .filter(|effect| effect.enabled)
        .filter_map(|effect| plugins.get(&(owner, Some(effect.id))))
        .map(crate::plugin::PluginSlot::latency)
        .fold(0, u32::saturating_add)
}

/// The compensating delays of a project's tracks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compensation {
    /// Each track's delay on its way to the master or its group, in project order.
    pub master: Vec<u32>,
    /// Each track's delay on its way to the returns (its sends), in project order.
    pub sends: Vec<u32>,
    /// How late the whole mix is.
    pub total: u32,
    /// The sidechains: render order, their delays, and the latency they add.
    pub plan: crate::sidechain::Plan,
}

/// Each track's compensating delays and the mix's latency.
///
/// Tracks other than returns wait for the slowest of them (`A`), so their sends reach the
/// returns together; a return then adds its own latency, so each waits for the slowest
/// return (`B`), and the tracks' own way to the master waits `B` more. The mix is `A + B`
/// late. Without returns this is each track waiting for the slowest. A group's members wait
/// for the slowest of them, and the group is as late as that and its own plugins. The master's own
/// plugin effects delay everything alike: they only add to the mix's latency.
#[must_use]
pub fn compensation(project: &Project, plugins: &PluginSlots) -> Compensation {
    let plan = crate::sidechain::plan(project, plugins);
    let latencies: Vec<u32> = project
        .tracks
        .iter()
        .zip(&plan.extra)
        .zip(&plan.input)
        .map(|((track, extra), input)| track_latency(track, plugins) + extra + input)
        .collect();
    let is_bus = |index: usize| project.tracks[index].kind == justice_core::TrackKind::Bus;
    let most = |bus: bool| {
        latencies
            .iter()
            .enumerate()
            .filter(|(index, _)| is_bus(*index) == bus)
            .map(|(_, own)| *own)
            .max()
            .unwrap_or(0)
    };
    let (tracks, returns) = (most(false), most(true));
    let groups: Vec<Option<u32>> = project
        .tracks
        .iter()
        .map(|track| crate::sends::group_place(project, track).map(|group| plan.input[group]))
        .collect();
    let mut compensation = Compensation {
        total: (tracks + returns).saturating_add(effects_latency(
            justice_core::TrackId::MASTER,
            &project.master.effects,
            plugins,
        )),
        plan,
        ..Compensation::default()
    };
    for (index, own) in latencies.iter().enumerate() {
        if is_bus(index) {
            compensation.master.push(returns - own);
            compensation.sends.push(0);
        } else {
            compensation.master.push(match groups[index] {
                Some(input) => input.saturating_sub(*own),
                None => tracks - own + returns,
            });
            compensation.sends.push(tracks - own);
        }
    }
    compensation
}

/// A fixed stereo delay. Built off the audio thread; `process` does not allocate.
#[derive(Clone, Debug, Default)]
pub struct Delay {
    line: Vec<[f32; 2]>,
    at: usize,
}

impl Delay {
    /// A delay of `frames`, silent at first.
    #[must_use]
    pub fn new(frames: u32) -> Self {
        Self {
            line: vec![[0.0; 2]; frames as usize],
            at: 0,
        }
    }

    /// The delay in frames.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.line.len()
    }

    /// Delays a stereo pair in place.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.line.is_empty() {
            return;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let [out_l, out_r] = self.line[self.at];
            self.line[self.at] = [*l, *r];
            *l = out_l;
            *r = out_r;
            self.at += 1;
            if self.at == self.line.len() {
                self.at = 0;
            }
        }
    }

    /// Silences what it holds.
    pub fn clear(&mut self) {
        self.line.fill([0.0; 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delay_plays_its_input_frames_later_in_any_block_size() {
        let mut delay = Delay::new(5);
        let input: Vec<f32> = (1..=20).map(|i| i as f32).collect();
        let mut left = input.clone();
        let mut right: Vec<f32> = input.iter().map(|v| -v).collect();
        let (a, b) = left.split_at_mut(3);
        let (c, d) = right.split_at_mut(3);
        delay.process(a, c);
        delay.process(b, d);
        assert_eq!(&left[..5], &[0.0; 5]);
        assert_eq!(&left[5..], &input[..15]);
        assert_eq!(right[7], -3.0);
    }
}
