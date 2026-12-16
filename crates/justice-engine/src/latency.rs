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
    track
        .effects
        .iter()
        .filter(|effect| effect.enabled)
        .filter_map(|effect| plugins.get(&(track.id, Some(effect.id))))
        .map(crate::plugin::PluginSlot::latency)
        .fold(instrument, u32::saturating_add)
}

/// Each track's compensating delay, in project order, and the mix's latency (the largest
/// track latency).
#[must_use]
pub fn compensation(project: &Project, plugins: &PluginSlots) -> (Vec<u32>, u32) {
    let latencies: Vec<u32> = project
        .tracks
        .iter()
        .map(|track| track_latency(track, plugins))
        .collect();
    let most = latencies.iter().copied().max().unwrap_or(0);
    (latencies.iter().map(|own| most - own).collect(), most)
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
