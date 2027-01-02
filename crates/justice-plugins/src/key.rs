//! The sound a plug-in hears at its sidechain input, kept from the call that gives it to the
//! block that hears it.

use justice_engine::INTERNAL_BLOCK_FRAMES;

pub(crate) struct Key {
    sound: [[f32; INTERNAL_BLOCK_FRAMES]; 2],
    given: bool,
}

impl Key {
    pub const fn new() -> Self {
        Self {
            sound: [[0.0; INTERNAL_BLOCK_FRAMES]; 2],
            given: false,
        }
    }

    /// Keeps the sound for the next block.
    pub fn set(&mut self, sound: [&[f32]; 2]) {
        for (kept, given) in self.sound.iter_mut().zip(sound) {
            let frames = given.len().min(INTERNAL_BLOCK_FRAMES);
            kept[..frames].copy_from_slice(&given[..frames]);
            kept[frames..].fill(0.0);
        }
        self.given = true;
    }

    /// Writes the sound, if there is one for this block, into an input's channels, each
    /// [`INTERNAL_BLOCK_FRAMES`] long and back to back; both sides together for a mono one.
    pub fn write(&mut self, input: &mut [f32], frames: usize) {
        if !std::mem::take(&mut self.given) {
            return;
        }
        let [left, right] = &self.sound;
        if input.len() >= 2 * INTERNAL_BLOCK_FRAMES {
            input[..frames].copy_from_slice(&left[..frames]);
            input[INTERNAL_BLOCK_FRAMES..][..frames].copy_from_slice(&right[..frames]);
        } else if input.len() >= frames {
            for ((out, l), r) in input[..frames].iter_mut().zip(left).zip(right) {
                *out = 0.5 * (l + r);
            }
        }
    }
}
