//! Audio input: a device the user chose to record from, its channels, and the samples it
//! delivers, handed from the device's thread through a lock-free ring.
//!
//! Nothing opens an input unless the user chose one ([`crate::InputSettings`]). The input
//! runs at the output's rate: there is no resampling, so a device that cannot is refused.

use crate::settings::InputChannels;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// How much the input ring holds, in seconds: what the engine may fall behind by before
/// samples are dropped.
pub const INPUT_RING_SECONDS: u32 = 2;

/// An input device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDeviceInfo {
    /// Stable identifier, saved in the settings.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Whether this is the system default input.
    pub is_default: bool,
    /// How many channels it records as 32-bit float.
    pub channels: u16,
    /// Common sample rates it records at, ascending.
    pub sample_rates: Vec<u32>,
}

/// What the input's thread reports: the loudest sample per channel since last read, and
/// how many frames the full ring dropped. Written on the device's thread without locks.
#[derive(Debug, Default)]
pub struct InputLevel {
    peaks: [AtomicU32; 2],
    dropped: AtomicU64,
}

impl InputLevel {
    /// Raises the peak of `channel` to `|sample|`.
    #[inline]
    pub(crate) fn note(&self, channel: usize, sample: f32) {
        let level = sample.abs();
        let slot = &self.peaks[channel.min(1)];
        if level > f32::from_bits(slot.load(Ordering::Relaxed)) {
            slot.store(level.to_bits(), Ordering::Relaxed);
        }
    }

    /// Counts `frames` the full ring could not take.
    #[inline]
    pub(crate) fn drop_frames(&self, frames: u64) {
        self.dropped.fetch_add(frames, Ordering::Relaxed);
    }

    /// The loudest sample per channel since the last call (linear, 0 to 1 and over), and
    /// resets them. A mono input reports the same on both.
    pub fn take_peaks(&self) -> [f32; 2] {
        self.peaks
            .each_ref()
            .map(|peak| f32::from_bits(peak.swap(0, Ordering::Relaxed)))
    }

    /// Frames dropped so far because the ring was full.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// A running input stream. Dropping it closes the device.
pub struct RunningInput {
    /// The device recorded from.
    pub device: InputDeviceInfo,
    /// Its channels the settings choose: what the meter shows.
    pub channels: InputChannels,
    /// How many of its channels are open, from the first.
    pub open: u16,
    /// Its rate, the output's.
    pub sample_rate: u32,
    /// Frames it delivers at a time, when the device took a fixed size.
    pub buffer_frames: Option<u32>,
    /// From the sound arriving at the device to its callback, as the device reports it.
    pub latency: Arc<crate::device::MeasuredLatency>,
    /// The recorded samples, interleaved `open` to a frame, for the engine to
    /// take. Until something reads it, it fills and further frames are dropped (and
    /// counted in [`InputLevel::dropped`]).
    pub samples: Option<rtrb::Consumer<f32>>,
    pub(crate) level: Arc<InputLevel>,
    pub(crate) lost: Arc<AtomicBool>,
    pub(crate) _stream: Box<dyn std::any::Any>,
}

impl RunningInput {
    /// The input's levels.
    #[must_use]
    pub fn level(&self) -> &InputLevel {
        &self.level
    }

    /// Whether the device went away; it no longer records.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for RunningInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningInput")
            .field("device", &self.device)
            .field("channels", &self.channels)
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

/// What the input callback does with one block of the device's interleaved samples: the
/// first `open` channels go into `ring`, frame by frame, and the peaks of the chosen ones,
/// `channels`, into `level`. A frame
/// the ring has no room for is dropped whole. Real-time safe: no allocation, no locks.
pub(crate) fn deliver(
    data: &[f32],
    device_channels: usize,
    channels: InputChannels,
    open: usize,
    ring: &mut rtrb::Producer<f32>,
    level: &InputLevel,
) {
    let width = channels.width();
    let mut frame = [0.0_f32; 2];
    let mut dropped = 0_u64;
    for samples in data.chunks_exact(device_channels.max(1)) {
        if channels.take(samples, &mut frame) != width {
            continue;
        }
        for (channel, &sample) in frame[..width].iter().enumerate() {
            level.note(channel, sample);
            if width == 1 {
                level.note(1, sample);
            }
        }
        if ring.slots() < open {
            dropped += 1;
            continue;
        }
        for &sample in &samples[..open.min(samples.len())] {
            // Room was checked above, and only this thread pushes.
            let _ = ring.push(sample);
        }
    }
    if dropped > 0 {
        level.drop_frames(dropped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_channels_reach_the_ring_and_a_full_ring_drops_whole_frames() {
        let (mut producer, mut consumer) = rtrb::RingBuffer::new(9);
        let level = InputLevel::default();
        // Four channels, three frames: all open, 3/4 chosen.
        let data = [
            0.0, 0.1, 0.2, 0.3, //
            1.0, 1.1, -1.2, 1.3, //
            2.0, 2.1, 2.2, 2.3,
        ];
        deliver(&data, 4, InputChannels::Stereo(2), 4, &mut producer, &level);
        let mut got = Vec::new();
        while let Ok(sample) = consumer.pop() {
            got.push(sample);
        }
        // Room for two frames of four: the third is dropped, not split.
        assert_eq!(got, data[..8]);
        assert_eq!(level.dropped(), 1);
        // The meter shows what the device hears, dropped frames included.
        assert_eq!(level.take_peaks(), [2.2, 2.3]);
        assert_eq!(level.take_peaks(), [0.0, 0.0], "read peaks reset");

        deliver(&data, 4, InputChannels::Mono(1), 2, &mut producer, &level);
        let mut got = Vec::new();
        while let Ok(sample) = consumer.pop() {
            got.push(sample);
        }
        assert_eq!(got, [0.0, 0.1, 1.0, 1.1, 2.0, 2.1]);
        assert_eq!(level.take_peaks(), [2.1, 2.1], "mono reads on both");
    }
}
