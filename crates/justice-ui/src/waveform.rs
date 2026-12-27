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
    pub peaks: Arc<Vec<f32>>,
    pub seconds: f32,
}

/// Every sample's [`SampleThumbnail`], by path.
pub(crate) type Thumbnails = Arc<std::collections::HashMap<std::path::PathBuf, SampleThumbnail>>;

/// A waveform's colour: one solid shape, as Ableton draws it.
#[derive(Clone, Copy)]
pub(crate) struct WaveColors {
    pub ink: Rgba,
}

impl WaveColors {
    /// On a coloured clip or in an editor: a light tint of `color` in a dark theme, a deep
    /// shade of it in a light one, where clips are pale.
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
            ink: tint(0.55, 0.95),
        }
    }

    /// On a calm clip in the arrangement: the track's colour itself, as its notes are, the
    /// solid. A muted clip's is a faint grey, quieter than any clip that sounds.
    pub(crate) fn on_clip(t: &Theme, color: Rgba, muted: bool) -> Self {
        let of = |color: Rgba, a: f32| Rgba { a, ..color };
        Self {
            ink: if muted {
                of(t.text_muted, 0.35)
            } else {
                of(color, 1.0)
            },
        }
    }
}

/// Draws a waveform in `bounds`: its first column shows `first_frame` of the file, each
/// pixel `frames_per_px` frames. Only the part inside the window's content mask is drawn.
///
/// Zoomed out, each pixel column is the range of its samples (lowest to highest) filled, one
/// solid shape with no middle line. Zoomed in until a pixel holds a few samples, the wave
/// itself is drawn as a line.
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

/// The wave's pixel columns, from the left, painted as one smooth shape: each column reaches
/// as far as its neighbours do, then takes the mean of the three, so a column lower than both
/// neighbours shows no gap of background and the outline slopes instead of stepping. A peak
/// keeps its full height (its neighbours reach it too). Neighbours that cover the same
/// pixels are one quad: a steady sound is a few, not one a pixel.
struct Columns {
    scale: f32,
    /// Column, top and bottom.
    points: Vec<(usize, f32, f32)>,
}

impl Columns {
    fn new(scale: f32) -> Self {
        Self {
            scale,
            points: Vec::new(),
        }
    }

    fn push(&mut self, x: usize, top: f32, bottom: f32) {
        self.points.push((x, top, bottom.max(top + 0.6)));
    }

    /// The smoothed columns: column, top and bottom.
    fn smoothed(&self) -> Vec<(usize, f32, f32)> {
        let points = &self.points;
        // A neighbour counts only if it is the next column over.
        let near = |i: usize, j: Option<usize>| {
            j.and_then(|j| points.get(j))
                .filter(|other| other.0.abs_diff(points[i].0) == 1)
                .copied()
                .unwrap_or(points[i])
        };
        let reach: Vec<(usize, f32, f32)> = (0..points.len())
            .map(|i| {
                let (x, top, bottom) = points[i];
                let (before, after) = (near(i, i.checked_sub(1)), near(i, Some(i + 1)));
                (
                    x,
                    top.min(before.1).min(after.1),
                    bottom.max(before.2).max(after.2),
                )
            })
            .collect();
        (0..reach.len())
            .map(|i| {
                let near = |j: Option<usize>| {
                    j.and_then(|j| reach.get(j))
                        .filter(|other| other.0.abs_diff(reach[i].0) == 1)
                        .copied()
                        .unwrap_or(reach[i])
                };
                let (x, top, bottom) = reach[i];
                let (before, after) = (near(i.checked_sub(1)), near(Some(i + 1)));
                (
                    x,
                    (before.1 + top + after.1) / 3.0,
                    (before.2 + bottom + after.2) / 3.0,
                )
            })
            .collect()
    }

    /// The quads: first column, how many, top and bottom.
    fn runs(&self) -> Vec<(usize, usize, f32, f32)> {
        // A quad fills the pixels whose middle it covers.
        let edge = |y: f32| (y * self.scale - 0.5).ceil();
        let mut runs: Vec<(usize, usize, f32, f32)> = Vec::new();
        for (x, top, bottom) in self.smoothed() {
            if let Some((first, count, above, below)) = runs.last_mut()
                && *first + *count == x
                && edge(*above) == edge(top)
                && edge(*below) == edge(bottom)
            {
                *count += 1;
            } else {
                runs.push((x, 1, top, bottom));
            }
        }
        runs
    }

    fn paint(&self, window: &mut Window, left: f32, color: Rgba) {
        for (x, count, top, bottom) in self.runs() {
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
        wave.paint(window, origin, colors.ink);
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
    }
    wave.paint(window, origin, colors.ink);
}

/// A file's shape for a small preview (the browser's rows): each of `columns` slices'
/// loudest sample, scaled so the loudest is 1.
pub(crate) fn thumbnail(buffer: &justice_engine::SampleBuffer, columns: usize) -> Vec<f32> {
    let frames = buffer.len();
    if frames == 0 || columns == 0 {
        return Vec::new();
    }
    let mut out: Vec<f32> = (0..columns)
        .map(|column| {
            let from = column * frames / columns;
            let to = ((column + 1) * frames / columns).max(from + 1).min(frames);
            let loudest = |channel: &[f32]| {
                channel
                    .get(from..to)
                    .unwrap_or_default()
                    .iter()
                    .fold(0.0_f32, |m, s| m.max(s.abs()))
            };
            let peak = loudest(&buffer.left);
            if buffer.is_stereo() {
                peak.max(loudest(&buffer.right))
            } else {
                peak
            }
        })
        .collect();
    let loudest = out.iter().fold(0.0_f32, |m, peak| m.max(*peak));
    if loudest > 0.0 {
        for peak in &mut out {
            *peak /= loudest;
        }
    }
    out
}

/// Draws a [`thumbnail`] across `bounds`: one solid shape, mirrored about the middle.
pub(crate) fn paint_thumbnail(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    columns: &[f32],
    colors: WaveColors,
) {
    if columns.is_empty() {
        return;
    }
    let half = f32::from(bounds.size.height) / 2.0;
    let middle = f32::from(bounds.origin.y) + half;
    let pixels = f32::from(bounds.size.width).floor().max(1.0) as usize;
    let mut peaks = Columns::new(window.scale_factor());
    for x in 0..pixels {
        let index = (x * columns.len() / pixels).min(columns.len() - 1);
        let reach = (columns[index] * half).max(0.5);
        peaks.push(x, middle - reach, middle + reach);
    }
    window.paint_layer(bounds, |window| {
        peaks.paint(window, f32::from(bounds.origin.x), colors.ink);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dip_between_louder_columns_leaves_no_gap_and_a_peak_keeps_its_height() {
        let mut columns = Columns::new(1.0);
        for (x, top) in [
            (0, 10.0),
            (1, 10.0),
            (2, 18.0),
            (3, 10.0),
            (4, 2.0),
            (5, 10.0),
        ] {
            columns.push(x, top, 20.0);
        }
        let smoothed = columns.smoothed();
        // The dip at 2 reaches at least its neighbours' height: no gap shows.
        assert!(smoothed[2].1 <= 10.0);
        // The peak at 4 stays at its full height.
        assert_eq!(smoothed[4].1, 2.0);
    }

    #[test]
    fn silence_away_from_sound_stays_silent() {
        let mut columns = Columns::new(1.0);
        // Silence (a thin line at the middle), then a loud column.
        for x in 0..6 {
            columns.push(x, 15.0, 15.0);
        }
        columns.push(6, 2.0, 28.0);
        let smoothed = columns.smoothed();
        // Two columns away and further, nothing is added.
        for column in &smoothed[..4] {
            assert!((column.1 - 15.0).abs() < 1e-4 && (column.2 - 15.6).abs() < 1e-4);
        }
        // The loud column keeps its full height.
        assert_eq!((smoothed[6].1, smoothed[6].2), (2.0, 28.0));
    }

    #[test]
    fn columns_on_the_same_pixels_are_one_quad() {
        let mut columns = Columns::new(1.0);
        for x in 0..3 {
            columns.push(x, 10.0, 20.0);
        }
        // A gap: the next column is not a neighbour.
        columns.push(5, 10.0, 20.0);
        let runs: Vec<_> = columns.runs().iter().map(|run| (run.0, run.1)).collect();
        assert_eq!(runs, [(0, 3), (5, 1)]);
    }
}
