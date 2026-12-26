//! Waveforms: each audio file reduced once to min/max pairs, then drawn at any zoom.

use crate::theme::{Mode, Theme};
use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, size};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Frames per min/max pair.
pub(crate) const BIN: usize = 256;
/// Frames per pair of the finer level, for zoomed-in views.
const FINE: usize = 16;
/// Files up to this many frames keep their samples (mono), so the deepest zoom draws the
/// wave itself: 90 seconds at 48 kHz, 17 MB.
const KEEP_SAMPLES: usize = 48_000 * 90;
/// Below this many frames a pixel, the wave is drawn as a line through its samples.
const LINE_BELOW: f64 = 3.0;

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
    /// Lowest and highest sample of each [`FINE`] frames.
    fine: Vec<(f32, f32)>,
    /// The samples, both channels averaged, for files up to [`KEEP_SAMPLES`] frames.
    samples: Option<Arc<[f32]>>,
}

impl Peaks {
    /// Reads a file and reduces it.
    /// The level envelope (loudest sample of each run of frames) and the run's length,
    /// for finding transients.
    pub(crate) fn envelope(&self) -> (Vec<f32>, usize) {
        let levels = self.fine.iter().map(|(lo, hi)| (-lo).max(*hi)).collect();
        (levels, FINE)
    }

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
        let mono: Vec<f32> = if buffer.is_stereo() {
            buffer
                .left
                .iter()
                .zip(&buffer.right)
                .map(|(l, r)| (l + r) * 0.5)
                .collect()
        } else {
            buffer.left.clone()
        };
        let fine = mono.chunks(FINE).map(range).collect();
        Self {
            rate,
            frames: buffer.len(),
            bins,
            rms,
            peak,
            fine,
            samples: (mono.len() <= KEEP_SAMPLES).then(|| Arc::from(mono)),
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

/// A sample's [`thumbnail`] and its length in seconds, found together.
#[derive(Clone, PartialEq)]
pub(crate) struct SampleThumbnail {
    pub peaks: Arc<Vec<(f32, f32)>>,
    pub seconds: f32,
}

/// Every sample's [`SampleThumbnail`], by path.
pub(crate) type Thumbnails = Arc<std::collections::HashMap<std::path::PathBuf, SampleThumbnail>>;

/// The colours of a waveform: the peaks' fill and the brighter core of its loudness (RMS).
#[derive(Clone, Copy)]
pub(crate) struct WaveColors {
    pub fill: Rgba,
    pub core: Rgba,
}

impl WaveColors {
    /// FL Studio's look: the wave in a light tint of `color`, its loudness lighter still. A
    /// light theme's clips are pale, so there both are shades of it instead.
    pub(crate) fn on(t: &Theme, color: Rgba) -> Self {
        let end = match t.mode {
            Mode::Dark => 1.0,
            Mode::Light => 0.0,
        };
        let tint = |amount: f32, alpha: f32| Rgba {
            r: color.r + (end - color.r) * amount,
            g: color.g + (end - color.g) * amount,
            b: color.b + (end - color.b) * amount,
            a: alpha,
        };
        Self {
            fill: tint(0.5, 0.92),
            core: tint(0.85, 0.95),
        }
    }

    /// On a calm clip in the arrangement: the track's colour itself, as its notes are, the
    /// loudness in full. A muted clip's is a faint grey, quieter than any clip that sounds.
    pub(crate) fn on_clip(t: &Theme, color: Rgba, muted: bool) -> Self {
        let of = |color: Rgba, a: f32| Rgba { a, ..color };
        if muted {
            Self {
                fill: of(t.text_muted, 0.3),
                core: of(t.text_muted, 0.45),
            }
        } else {
            Self {
                fill: of(color, 0.6),
                core: of(color, 1.0),
            }
        }
    }
}

/// Draws a waveform in `bounds`: its first column shows `first_frame` of the file, each
/// pixel `frames_per_px` frames. Only the part inside the window's content mask is drawn.
///
/// Zoomed out, each pixel column is the range of its samples (lowest to highest) filled,
/// with the loudness (RMS) as a brighter core: loud and quiet passages and every hit read
/// apart. Zoomed in until a pixel holds a few samples, the wave itself is drawn as a line.
/// The file is scaled so its loudest sample nearly fills the height, in a straight line
/// (quiet parts look quiet).
pub(crate) fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    frames_per_px: f64,
    colors: WaveColors,
) {
    paint_with_gain(
        window,
        bounds,
        peaks,
        first_frame,
        frames_per_px,
        colors,
        &|_| 1.0,
    );
}

/// One-pixel columns of one colour, from the left. Neighbours that cover the same pixels are
/// one quad: a steady sound is a few, not one a pixel.
struct Columns {
    scale: f32,
    /// First column, how many, top and bottom.
    runs: Vec<(usize, usize, f32, f32)>,
}

impl Columns {
    fn new(scale: f32) -> Self {
        Self {
            scale,
            runs: Vec::new(),
        }
    }

    fn push(&mut self, x: usize, top: f32, bottom: f32) {
        let bottom = bottom.max(top + 0.6);
        // A quad fills the pixels whose middle it covers.
        let edge = |y: f32| (y * self.scale - 0.5).ceil();
        if let Some((first, count, above, below)) = self.runs.last_mut()
            && *first + *count == x
            && edge(*above) == edge(top)
            && edge(*below) == edge(bottom)
        {
            *count += 1;
        } else {
            self.runs.push((x, 1, top, bottom));
        }
    }

    fn paint(&self, window: &mut Window, left: f32, color: Rgba) {
        for &(x, count, top, bottom) in &self.runs {
            window.paint_quad(fill(
                Bounds::new(
                    point(px(left + x as f32), px(top)),
                    size(px(count as f32), px(bottom - top)),
                ),
                color,
            ));
        }
    }
}

/// [`paint`], with the levels scaled by `gain` at each pixel column from the left (an audio
/// clip's volume).
pub(crate) fn paint_with_gain(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    frames_per_px: f64,
    colors: WaveColors,
    gain: &dyn Fn(f32) -> f32,
) {
    // One layer: GPUI orders it as a whole, not column by column, every frame it is shown.
    window.paint_layer(bounds, |window| {
        paint_columns(
            window,
            bounds,
            peaks,
            first_frame,
            frames_per_px,
            colors,
            gain,
        );
    });
}

/// A clip's file in `bounds`, whose left edge is the clip's start: `first_frame` of the file
/// is there, `ticks_per_px` the zoom, and `time` where the file runs (`ClipTime`, before
/// `stretch`), a piece at a time when the clip keeps its speed across a tempo change. A file
/// that begins after the clip (a negative first frame) is silent before. `gain` takes x from
/// the clip's start.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_timed(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    (ticks_per_px, stretch): (f64, f64),
    time: &justice_core::ClipTime,
    colors: WaveColors,
    gain: &dyn Fn(f32) -> f32,
) {
    let pieces = time.pieces();
    let left = f32::from(bounds.left());
    for (index, &(tick, frame, per)) in pieces.iter().enumerate() {
        let x0 = left + (tick / ticks_per_px) as f32;
        let x1 = pieces
            .get(index + 1)
            .map_or(f32::from(bounds.right()), |next| {
                left + (next.0 / ticks_per_px) as f32
            });
        let at = first_frame + frame / stretch;
        let frames_per_px = ticks_per_px * per / stretch;
        let skip = ((-at).max(0.0) / frames_per_px) as f32;
        let from = x0 + skip;
        if from >= x1.min(f32::from(bounds.right())) {
            continue;
        }
        let wave = Bounds::from_corners(point(px(from), bounds.top()), bounds.bottom_right());
        let shifted = |x: f32| gain(x + from - left);
        if pieces.len() == 1 {
            paint_with_gain(
                window,
                wave,
                peaks,
                at.max(0.0),
                frames_per_px,
                colors,
                &shifted,
            );
            continue;
        }
        let piece =
            Bounds::from_corners(point(px(x0), bounds.top()), point(px(x1), bounds.bottom()));
        window.with_content_mask(Some(gpui::ContentMask { bounds: piece }), |window| {
            paint_with_gain(
                window,
                wave,
                peaks,
                at.max(0.0),
                frames_per_px,
                colors,
                &shifted,
            );
        });
    }
}

fn paint_columns(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    first_frame: f64,
    frames_per_px: f64,
    colors: WaveColors,
    gain: &dyn Fn(f32) -> f32,
) {
    let height = f32::from(bounds.size.height);
    if height < 2.0 || frames_per_px <= 0.0 || peaks.bins.is_empty() {
        return;
    }
    let middle = f32::from(bounds.origin.y) + height / 2.0;
    let half = height / 2.0 - 1.0;
    let scale = 0.95 / peaks.peak.max(1e-4);
    let y = |level: f32, gain: f32| middle - (level * gain * scale).clamp(-1.0, 1.0) * half;
    let visible = window.content_mask().bounds;
    let left = f32::from(bounds.left().max(visible.left()) - bounds.left()).floor() as usize;
    let right = f32::from(bounds.right().min(visible.right()) - bounds.left()).ceil() as usize;
    let origin = f32::from(bounds.origin.x);
    let mut wave = Columns::new(window.scale_factor());
    let mut body_columns = Columns::new(window.scale_factor());
    // The zero line, faint, under the wave.
    window.paint_quad(fill(
        Bounds::new(
            point(px(origin + left as f32), px(middle - 0.5)),
            size(px(right.saturating_sub(left) as f32), px(1.0)),
        ),
        Rgba {
            a: colors.fill.a * 0.35,
            ..colors.fill
        },
    ));

    // Deep zoom: the wave itself, a line from sample to sample.
    if frames_per_px < LINE_BELOW
        && let Some(samples) = &peaks.samples
    {
        let at = |frame: f64| -> Option<f32> {
            if frame < 0.0 {
                return None;
            }
            let index = frame.floor() as usize;
            let a = *samples.get(index)?;
            let b = samples.get(index + 1).copied().unwrap_or(a);
            let t = (frame - index as f64) as f32;
            Some(a + (b - a) * t)
        };
        let mut last: Option<f32> = None;
        for x in left..right {
            let Some(value) = at(first_frame + x as f64 * frames_per_px) else {
                break;
            };
            let now = y(value, gain(x as f32));
            let (top, bottom) = match last {
                Some(previous) => (previous.min(now), previous.max(now)),
                None => (now, now),
            };
            wave.push(x, top - 0.8, bottom + 0.8);
            last = Some(now);
        }
        wave.paint(window, origin, colors.core);
        return;
    }

    // The finer level once a pixel holds less than a coarse bin.
    let (bins, per_bin) = if frames_per_px < BIN as f64 {
        (&peaks.fine, FINE)
    } else {
        (&peaks.bins, BIN)
    };
    for x in left..right {
        let from = first_frame + x as f64 * frames_per_px;
        let to = from + frames_per_px;
        if from >= peaks.frames as f64 {
            break;
        }
        let first = (from / per_bin as f64).floor().max(0.0) as usize;
        let last = ((to / per_bin as f64).ceil() as usize).clamp(first + 1, bins.len());
        let Some(slice) = bins.get(first..last) else {
            break;
        };
        let (lo, hi) = slice.iter().fold((f32::MAX, f32::MIN), |(l, h), (a, b)| {
            (l.min(*a), h.max(*b))
        });
        let g = gain(x as f32);
        wave.push(x, y(hi, g), y(lo, g));
        // Loudness, from the coarse bins under this column.
        let coarse_from = (from / BIN as f64).floor().max(0.0) as usize;
        let coarse_to = ((to / BIN as f64).ceil() as usize).clamp(coarse_from + 1, peaks.rms.len());
        if let Some(levels) = peaks.rms.get(coarse_from..coarse_to) {
            let body = (levels.iter().map(|r| r * r).sum::<f32>() / levels.len() as f32)
                .sqrt()
                .min(hi.max(-lo));
            if body > 0.0 {
                body_columns.push(x, y(body, g), y(-body, g));
            }
        }
    }
    wave.paint(window, origin, colors.fill);
    body_columns.paint(window, origin, colors.core);
}

/// A file's shape for a small preview (the browser's rows): each of `columns` slices'
/// loudest sample and loudness (RMS), scaled so the loudest is 1.
pub(crate) fn thumbnail(buffer: &justice_engine::SampleBuffer, columns: usize) -> Vec<(f32, f32)> {
    let frames = buffer.len();
    if frames == 0 || columns == 0 {
        return Vec::new();
    }
    let mut out: Vec<(f32, f32)> = (0..columns)
        .map(|column| {
            let from = column * frames / columns;
            let to = ((column + 1) * frames / columns).max(from + 1).min(frames);
            let mut peak = 0.0_f32;
            let mut energy = 0.0_f32;
            let mut count = 0usize;
            let mut take = |channel: &[f32]| {
                for sample in channel.get(from..to).unwrap_or_default() {
                    peak = peak.max(sample.abs());
                    energy += sample * sample;
                    count += 1;
                }
            };
            take(&buffer.left);
            if buffer.is_stereo() {
                take(&buffer.right);
            }
            (peak, (energy / count.max(1) as f32).sqrt())
        })
        .collect();
    let loudest = out.iter().fold(0.0_f32, |m, (peak, _)| m.max(*peak));
    if loudest > 0.0 {
        for (peak, body) in &mut out {
            *peak /= loudest;
            *body /= loudest;
        }
    }
    out
}

/// Draws a [`thumbnail`] across `bounds`, mirrored about the middle.
pub(crate) fn paint_thumbnail(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    columns: &[(f32, f32)],
    colors: WaveColors,
) {
    if columns.is_empty() {
        return;
    }
    let half = f32::from(bounds.size.height) / 2.0;
    let middle = f32::from(bounds.origin.y) + half;
    let pixels = f32::from(bounds.size.width).floor().max(1.0) as usize;
    let mut peaks = Columns::new(window.scale_factor());
    let mut bodies = Columns::new(window.scale_factor());
    for x in 0..pixels {
        let index = (x * columns.len() / pixels).min(columns.len() - 1);
        let (peak, body) = columns[index];
        for (level, bars) in [(peak, &mut peaks), (body, &mut bodies)] {
            let reach = (level * half).max(0.5);
            bars.push(x, middle - reach, middle + reach);
        }
    }
    window.paint_layer(bounds, |window| {
        let left = f32::from(bounds.origin.x);
        peaks.paint(window, left, colors.fill);
        bodies.paint(window, left, colors.core);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_on_the_same_pixels_are_one_quad() {
        let mut columns = Columns::new(1.0);
        columns.push(0, 10.1, 20.0);
        columns.push(1, 10.4, 20.3);
        // Another pixel, then a gap.
        columns.push(2, 10.6, 20.3);
        columns.push(4, 10.6, 20.3);
        let runs: Vec<_> = columns.runs.iter().map(|run| (run.0, run.1)).collect();
        assert_eq!(runs, [(0, 2), (2, 1), (4, 1)]);
        // Sharper displays tell more apart.
        let mut columns = Columns::new(2.0);
        columns.push(0, 10.1, 20.0);
        columns.push(1, 10.4, 20.0);
        assert_eq!(columns.runs.len(), 2);
    }
}
