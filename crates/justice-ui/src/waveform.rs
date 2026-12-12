//! Waveforms: each audio file reduced once to min/max pairs, then drawn at any zoom.

use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, size};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Frames per min/max pair.
pub(crate) const BIN: usize = 256;

/// A file's waveform overview.
#[derive(Debug)]
pub(crate) struct Peaks {
    /// Rate the file was read at: frames are counted at it.
    pub rate: u32,
    /// Frames in the file.
    pub frames: usize,
    /// Lowest and highest sample of each [`BIN`] frames.
    pub bins: Vec<(f32, f32)>,
    /// Root-mean-square level of each bin: the waveform's body, inside its peaks.
    pub rms: Vec<f32>,
    /// The loudest sample, so quiet files still show their shape.
    pub peak: f32,
}

impl Peaks {
    /// Reads a file and reduces it.
    pub(crate) fn load(path: &Path, rate: u32) -> Option<Self> {
        let buffer = justice_engine::load_sample(path, rate).ok()?;
        Some(Self::from_buffer(&buffer, rate))
    }

    /// Reduces a decoded sample: each bin spans both channels of a stereo file.
    pub(crate) fn from_buffer(buffer: &justice_engine::SampleBuffer, rate: u32) -> Self {
        let range = |frames: &[f32]| {
            frames
                .iter()
                .fold((0.0_f32, 0.0_f32), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
        };
        let bins: Vec<(f32, f32)> = buffer
            .left
            .chunks(BIN)
            .enumerate()
            .map(|(index, chunk)| {
                let (lo, hi) = range(chunk);
                if buffer.is_stereo() {
                    let start = index * BIN;
                    let (rlo, rhi) = range(&buffer.right[start..start + chunk.len()]);
                    (lo.min(rlo), hi.max(rhi))
                } else {
                    (lo, hi)
                }
            })
            .collect();
        let rms = buffer
            .left
            .chunks(BIN)
            .enumerate()
            .map(|(index, chunk)| {
                let mut sum: f32 = chunk.iter().map(|s| s * s).sum();
                let mut count = chunk.len();
                if buffer.is_stereo() {
                    let start = index * BIN;
                    sum += buffer.right[start..start + chunk.len()]
                        .iter()
                        .map(|s| s * s)
                        .sum::<f32>();
                    count *= 2;
                }
                (sum / count.max(1) as f32).sqrt()
            })
            .collect();
        let peak = bins.iter().fold(0.0_f32, |p, (lo, hi)| p.max(-lo).max(*hi));
        Self {
            rate,
            frames: buffer.len(),
            bins,
            rms,
            peak,
        }
    }

    /// Length in seconds.
    pub(crate) fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate.max(1))
    }
}

/// Loaded waveforms by sample path as the project stores it; `None` for a file that does not
/// load. Equal as props only when it is the same map.
#[derive(Clone, Default)]
pub(crate) struct Waveforms(pub Arc<HashMap<String, Option<Arc<Peaks>>>>);

impl PartialEq for Waveforms {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Waveforms {
    pub(crate) fn get(&self, source: &str) -> Option<&Peaks> {
        self.0.get(source)?.as_deref()
    }
}

/// Draws a waveform in `bounds`: its first column shows `first_frame` of the file, each
/// pixel `frames_per_px` frames. Only the part inside the window's content mask is drawn.
///
/// Each column is the range of its peaks, faint, with the signal's body (its RMS level) solid
/// inside it, over a hairline at zero: loud and quiet passages read apart at a glance.
pub(crate) fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    frames_per_px: f64,
    color: Rgba,
) {
    paint_with_gain(
        window,
        bounds,
        peaks,
        first_frame,
        frames_per_px,
        color,
        &|_| 1.0,
    );
}

/// [`paint`], with the levels scaled by `gain` at each pixel column from the left (an audio
/// clip's volume line): louder fills more of the height, up to all of it.
pub(crate) fn paint_with_gain(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    frames_per_px: f64,
    color: Rgba,
    gain: &dyn Fn(f32) -> f32,
) {
    let height = f32::from(bounds.size.height);
    if height < 2.0 || frames_per_px <= 0.0 || peaks.bins.is_empty() {
        return;
    }
    let middle = f32::from(bounds.origin.y) + height / 2.0;
    let half = height / 2.0 * 0.94;
    let peak = peaks.peak.max(1.0e-3);
    // Levels are drawn on a gentle curve, so quiet passages still have a shape while the
    // loudest moment fills the clip.
    let shape = |level: f32, gain: f32| (level * gain / peak).clamp(0.0, 1.0).powf(0.7) * half;
    let visible = window.content_mask().bounds;
    let left = f32::from(bounds.left().max(visible.left()) - bounds.left()).floor() as usize;
    let right = f32::from(bounds.right().min(visible.right()) - bounds.left()).ceil() as usize;

    // One sample per pixel column: the highest and lowest peak, and the loudness.
    let mut columns: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(right.saturating_sub(left));
    for x in left..right {
        let from = first_frame + x as f64 * frames_per_px;
        let to = from + frames_per_px;
        if from >= peaks.frames as f64 {
            break;
        }
        let first = (from / BIN as f64).floor().max(0.0) as usize;
        let last = ((to / BIN as f64).ceil() as usize).clamp(first + 1, peaks.bins.len());
        let (Some(slice), Some(levels)) = (peaks.bins.get(first..last), peaks.rms.get(first..last))
        else {
            break;
        };
        let (lo, hi) = slice
            .iter()
            .fold((0.0_f32, 0.0_f32), |(l, h), (a, b)| (l.min(*a), h.max(*b)));
        let body = (levels.iter().map(|r| r * r).sum::<f32>() / levels.len() as f32).sqrt();
        let g = gain(x as f32);
        let x = f32::from(bounds.origin.x) + x as f32 + 0.5;
        // The body never reaches past the peaks.
        columns.push((
            x,
            shape(hi, g),
            shape(-lo, g),
            shape(body.min(hi.max(-lo)), g),
        ));
    }
    if columns.is_empty() {
        return;
    }

    // One column per pixel: the peaks faint, the body solid inside them. Quads are instanced
    // and anti-aliased at their fractional ends (docs/gpui.md rule 5: no paths).
    let faint = Rgba {
        a: color.a * 0.42,
        ..color
    };
    for &(x, up, down, body) in &columns {
        let column = |top: f32, bottom: f32, color: Rgba, window: &mut Window| {
            window.paint_quad(fill(
                Bounds::new(
                    point(px(x - 0.5), px(top)),
                    size(px(1.0), px((bottom - top).max(0.8))),
                ),
                color,
            ));
        };
        column(middle - up.max(0.4), middle + down.max(0.4), faint, window);
        column(
            middle - body.max(0.4),
            middle + body.max(0.4),
            color,
            window,
        );
    }
}

/// A file's shape for a small preview (the browser's rows): the loudest level of each of
/// `columns` slices, scaled so the loudest is 1.
pub(crate) fn thumbnail(buffer: &justice_engine::SampleBuffer, columns: usize) -> Vec<f32> {
    let frames = buffer.len();
    if frames == 0 || columns == 0 {
        return Vec::new();
    }
    let mut out: Vec<f32> = (0..columns)
        .map(|column| {
            let from = column * frames / columns;
            let to = ((column + 1) * frames / columns).max(from + 1).min(frames);
            let level = |channel: &[f32]| {
                channel
                    .get(from..to)
                    .map_or(0.0, |s| s.iter().fold(0.0_f32, |m, v| m.max(v.abs())))
            };
            let mut level_here = level(&buffer.left);
            if buffer.is_stereo() {
                level_here = level_here.max(level(&buffer.right));
            }
            level_here
        })
        .collect();
    let loudest = out.iter().fold(0.0_f32, |m, v| m.max(*v));
    if loudest > 0.0 {
        for value in &mut out {
            *value /= loudest;
        }
    }
    out
}
