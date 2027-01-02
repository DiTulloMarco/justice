//! Waveforms: each audio file reduced once to min/max pairs, then drawn at any zoom.

use crate::theme::{Mode, Theme};
use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, size};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Frames per min/max pair.
pub(crate) const BIN: usize = 256;
/// Below this many frames a pixel, the wave is drawn as a line through its samples.
pub(crate) const LINE_BELOW: f64 = 3.0;
/// From this many pixels a sample, each sample is marked with a dot on the line.
const DOTS_FROM: f64 = 8.0;

/// Which of a file's channels a waveform shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    /// Both as one shape (a mono file's only one).
    Both,
    Left,
    Right,
}

/// One channel's min/max pairs, per [`FINE`] and per [`BIN`] frames.
#[derive(Debug, Default)]
struct Levels {
    fine: Vec<(f32, f32)>,
    bins: Vec<(f32, f32)>,
}

impl Levels {
    fn of(peaks: &Peaks, channel: Channel) -> Self {
        let fine: Vec<(f32, f32)> = (0..peaks.frames.div_ceil(FINE))
            .map(|run| peaks.range(run * FINE, (run + 1) * FINE, channel))
            .collect();
        let bins = fine
            .chunks(BIN / FINE)
            .map(|runs| {
                runs.iter()
                    .fold((0.0_f32, 0.0_f32), |(l, h), (a, b)| (l.min(*a), h.max(*b)))
            })
            .collect();
        Self { fine, bins }
    }
}

/// A file's waveform: its samples, shared with the engine that plays them (one copy in
/// memory), and an overview of them for wide views.
#[derive(Debug)]
pub(crate) struct Peaks {
    /// Rate the file was read at: frames are counted at it.
    pub rate: u32,
    /// Frames in the file.
    pub frames: usize,
    /// Lowest and highest sample of each [`BIN`] frames, over both channels.
    pub bins: Vec<(f32, f32)>,
    /// The loudest sample, so quiet files still show their shape.
    pub peak: f32,
    /// Lowest and highest sample of each [`FINE`] frames, over both channels: from 16 to
    /// 256 frames a pixel, so a column never reads hundreds of samples.
    fine: Vec<(f32, f32)>,
    /// The file, both channels: under 16 frames a pixel, each column is read from it.
    buffer: Arc<justice_engine::SampleBuffer>,
    /// A stereo file's channels' own levels (left, right), for an editor that shows them
    /// apart.
    sides: Option<Box<[Levels; 2]>>,
}

/// Frames per pair of the finer level.
const FINE: usize = 16;

impl Peaks {
    /// The level envelope (loudest sample of each run of frames, either channel) and the
    /// run's length, for finding transients.
    pub(crate) fn envelope(&self) -> (Vec<f32>, usize) {
        let levels = self.fine.iter().map(|(lo, hi)| (-lo).max(*hi)).collect();
        (levels, FINE)
    }

    /// Reads a file and reduces it, for a file the engine cannot lend.
    pub(crate) fn load(path: &Path, rate: u32) -> Option<Self> {
        let buffer = justice_engine::load_sample(path, rate).ok()?;
        Some(Self::from_buffer(Arc::new(buffer), rate))
    }

    /// Reduces a decoded sample, keeping it: each bin spans both channels of a stereo file.
    pub(crate) fn from_buffer(buffer: Arc<justice_engine::SampleBuffer>, rate: u32) -> Self {
        let frames = buffer.len();
        let mut peaks = Self {
            rate,
            frames,
            bins: Vec::new(),
            peak: 0.0,
            fine: Vec::new(),
            buffer,
            sides: None,
        };
        let both = Levels::of(&peaks, Channel::Both);
        if peaks.buffer.is_stereo() {
            peaks.sides = Some(Box::new([
                Levels::of(&peaks, Channel::Left),
                Levels::of(&peaks, Channel::Right),
            ]));
        }
        peaks.fine = both.fine;
        peaks.bins = both.bins;
        peaks.peak = peaks
            .bins
            .iter()
            .fold(0.0_f32, |p, (lo, hi)| p.max(-lo).max(*hi));
        peaks
    }

    /// Whether the file has two channels.
    pub(crate) fn is_stereo(&self) -> bool {
        self.buffer.is_stereo()
    }

    /// The lowest and highest sample of frames `from..to` on `channel`; (0, 0) past the end.
    fn range(&self, from: usize, to: usize, channel: Channel) -> (f32, f32) {
        let fold = |channel: &[f32]| {
            let to = to.min(channel.len());
            channel
                .get(from.min(to)..to)
                .unwrap_or_default()
                .iter()
                .fold((0.0_f32, 0.0_f32), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
        };
        if !self.buffer.is_stereo() {
            return fold(&self.buffer.left);
        }
        match channel {
            Channel::Left => fold(&self.buffer.left),
            Channel::Right => fold(&self.buffer.right),
            Channel::Both => {
                let (lo, hi) = fold(&self.buffer.left);
                let (rlo, rhi) = fold(&self.buffer.right);
                (lo.min(rlo), hi.max(rhi))
            }
        }
    }

    /// One channel's sample at whole frame `index`, `None` past the end.
    fn sample(&self, index: usize, channel: Channel) -> Option<f32> {
        let side = match channel {
            Channel::Right if self.buffer.is_stereo() => &self.buffer.right,
            _ => &self.buffer.left,
        };
        side.get(index).copied()
    }

    /// The pairs for a zoom level on `channel`: the coarse ones or the fine ones.
    fn levels(&self, coarse: bool, channel: Channel) -> &[(f32, f32)] {
        let side = match (channel, &self.sides) {
            (Channel::Left, Some(sides)) => &sides[0],
            (Channel::Right, Some(sides)) => &sides[1],
            _ => return if coarse { &self.bins } else { &self.fine },
        };
        if coarse { &side.bins } else { &side.fine }
    }

    /// The sample at a fractional `frame`, between its neighbours, on each channel (the
    /// right one equal to the left for a mono file); `None` past the end.
    fn at(&self, frame: f64) -> Option<(f32, f32)> {
        if frame < 0.0 {
            return None;
        }
        let index = frame.floor() as usize;
        let t = (frame - index as f64) as f32;
        let read = |channel: &[f32]| -> Option<f32> {
            let a = *channel.get(index)?;
            let b = channel.get(index + 1).copied().unwrap_or(a);
            Some(a + (b - a) * t)
        };
        let left = read(&self.buffer.left)?;
        let right = if self.buffer.is_stereo() {
            read(&self.buffer.right)?
        } else {
            left
        };
        Some((left, right))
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
    /// Drawn right to left: a reversed clip, its file read backwards from its start.
    pub flip: bool,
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
            flip: false,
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
            flip: false,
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

/// The wave's pixel columns, from the left, each its true range: the pixels it covers fully at
/// full strength and the one above and below as strong as the part covered, so the outline
/// is smooth without moving anything. Neighbours alike are one quad.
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

    /// The quads, in device pixels: first column, how many, top row, rows, and strength.
    /// Each column is the whole pixels it covers, at full strength, and a pixel above and
    /// below as strong as the part of it the outline covers: its edge falls between pixels,
    /// so a slope does not step. Neighbours alike are one quad.
    fn runs(&self) -> Vec<(usize, usize, f32, f32, f32)> {
        // Edge strengths in eighths: finer is not seen, and alike neighbours merge.
        let eighths = |part: f32| (part * 8.0).round() / 8.0;
        let mut runs: Vec<(usize, usize, f32, f32, f32)> = Vec::new();
        let push = |runs: &mut Vec<(usize, usize, f32, f32, f32)>,
                    x: usize,
                    row: f32,
                    rows: f32,
                    strength: f32| {
            if rows <= 0.0 || strength <= 0.0 {
                return;
            }
            // Runs of the same column interleave (body, top edge, bottom edge): look back
            // for the one this column continues.
            if let Some(run) = runs.iter_mut().rev().take(3).find(|run| {
                run.0 + run.1 == x && run.2 == row && run.3 == rows && run.4 == strength
            }) {
                run.1 += 1;
            } else {
                runs.push((x, 1, row, rows, strength));
            }
        };
        for &(x, top, bottom) in &self.points {
            let (top, bottom) = (top * self.scale, bottom * self.scale);
            let (inner_top, inner_bottom) = (top.ceil(), bottom.floor());
            if inner_bottom > inner_top {
                push(&mut runs, x, inner_top, inner_bottom - inner_top, 1.0);
                push(&mut runs, x, inner_top - 1.0, 1.0, eighths(inner_top - top));
                push(
                    &mut runs,
                    x,
                    inner_bottom,
                    1.0,
                    eighths(bottom - inner_bottom),
                );
            } else {
                // Thinner than a pixel: one pixel, as strong as the line is thick.
                push(
                    &mut runs,
                    x,
                    top.floor(),
                    1.0,
                    eighths((bottom - top).max(0.5)),
                );
            }
        }
        runs
    }

    fn paint(&self, window: &mut Window, left: f32, color: Rgba) {
        for (x, count, row, rows, strength) in self.runs() {
            window.paint_quad(fill(
                Bounds::new(
                    point(px(left + x as f32), px(row / self.scale)),
                    size(px(count as f32), px(rows / self.scale)),
                ),
                Rgba {
                    a: color.a * strength,
                    ..color
                },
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
    paint_channel(
        window,
        bounds,
        peaks,
        (first_frame, frames_per_px),
        Channel::Both,
        colors,
        gain,
    );
}

/// [`paint_with_gain`] for one `channel` of the file.
pub(crate) fn paint_channel(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    (first_frame, frames_per_px): (f64, f64),
    channel: Channel,
    colors: WaveColors,
    gain: &dyn Fn(f32) -> f32,
) {
    // One layer: GPUI orders it as a whole, not column by column, every frame it is shown.
    window.paint_layer(bounds, |window| {
        paint_columns(
            window,
            bounds,
            peaks,
            (first_frame, frames_per_px),
            channel,
            colors,
            gain,
        );
    });
}

/// The wave as a smooth line through `channel`'s samples, for a zoom under
/// [`LINE_BELOW`] frames a pixel: a curve through every sample (Catmull-Rom, so it
/// passes exactly through each), and a dot on each once they are [`DOTS_FROM`] pixels
/// apart, to show which points are real.
pub(crate) fn paint_trace(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    (first_frame, frames_per_px): (f64, f64),
    channel: Channel,
    colors: WaveColors,
    gain: &dyn Fn(f32) -> f32,
) {
    let height = f32::from(bounds.size.height);
    let width = f32::from(bounds.size.width);
    if height < 2.0 || width < 1.0 || frames_per_px <= 0.0 {
        return;
    }
    let scale = 0.95 / peaks.peak.max(1e-4);
    let half = height / 2.0 - 1.0;
    // A fraction of the height, from the top, for a level at x pixels in.
    let fraction = |level: f32, x: f32| {
        (height / 2.0 - (level * gain(x) * scale).clamp(-1.0, 1.0) * half) / height
    };
    let at = |frame: f64| -> Option<f32> {
        let index = frame.floor();
        if index < 0.0 {
            return None;
        }
        let i = index as usize;
        let p1 = peaks.sample(i, channel)?;
        let p0 = i
            .checked_sub(1)
            .and_then(|i| peaks.sample(i, channel))
            .unwrap_or(p1);
        let p2 = peaks.sample(i + 1, channel).unwrap_or(p1);
        let p3 = peaks.sample(i + 2, channel).unwrap_or(p2);
        Some(catmull_rom(p0, p1, p2, p3, (frame - index) as f32))
    };
    let last = (peaks.frames.max(1) - 1) as f64;
    let ys = crate::curve::sample(window, bounds, |f| {
        let x = f * width;
        let frame = (first_frame + f64::from(x) * frames_per_px).min(last);
        fraction(at(frame).unwrap_or(0.0), x)
    });
    window.paint_layer(bounds, |window| {
        crate::curve::line(window, bounds, &ys, 1.5, colors.ink);
        if 1.0 / frames_per_px < DOTS_FROM {
            return;
        }
        let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
        let first = first_frame.ceil().max(0.0) as usize;
        let shown = (f64::from(width) * frames_per_px).ceil() as usize + 1;
        for index in first..(first + shown).min(peaks.frames) {
            let x = ((index as f64 - first_frame) / frames_per_px) as f32;
            let Some(level) = peaks.sample(index, channel) else {
                break;
            };
            let y = top + fraction(level, x) * height;
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(left + x - 2.0), px(y - 2.0)),
                        size(px(4.0), px(4.0)),
                    ),
                    colors.ink,
                )
                .corner_radii(px(2.0)),
            );
        }
    });
}

/// The Catmull-Rom curve between `p1` and `p2` at `t` (0 to 1), shaped by their neighbours.
fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * (2.0 * p1
        + (p2 - p0) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t3)
}

/// A clip's file over `bounds` as the clip plays it: forwards from `start_frame` through
/// `time` ([`paint_timed`]), or, reversed, backwards from it, drawn right to left at the
/// stretch it starts with, as the engine plays it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_played(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    peaks: &Peaks,
    start_frame: f64,
    (ticks_per_px, stretch): (f64, f64),
    time: &justice_core::ClipTime,
    (colors, reversed): (WaveColors, bool),
    gain: &dyn Fn(f32) -> f32,
) {
    if !reversed {
        paint_timed(
            window,
            bounds,
            peaks,
            start_frame,
            (ticks_per_px, stretch),
            time,
            colors,
            gain,
        );
        return;
    }
    let per = time.pieces().first().map_or(1.0, |piece| piece.2);
    let frames_per_px = ticks_per_px * per / stretch;
    let span = f64::from(bounds.size.width) * frames_per_px;
    paint_with_gain(
        window,
        bounds,
        peaks,
        start_frame - span + 1.0,
        frames_per_px,
        WaveColors {
            flip: true,
            ..colors
        },
        gain,
    );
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
    (first_frame, frames_per_px): (f64, f64),
    channel: Channel,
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
    // Flipped, column x shows what column (width - 1 - x) would, read backwards: past the
    // file's end is the left, before its start the right, so both are skipped, not ended.
    let width = f32::from(bounds.size.width).ceil().max(1.0) as usize;
    let flip = colors.flip;
    let column = |x: usize| {
        if flip {
            (width - 1 - x.min(width - 1)) as f64
        } else {
            x as f64
        }
    };

    // Deep zoom: the wave itself, a line from sample to sample, over both channels (a
    // stereo file's two lines as one shape, as wide as the columns either side of it).
    if frames_per_px < LINE_BELOW {
        let mut last: Option<(f32, f32)> = None;
        for x in left..right {
            let Some((l, r)) = peaks.at(first_frame + column(x) * frames_per_px) else {
                if flip {
                    last = None;
                    continue;
                }
                break;
            };
            let (l, r) = match channel {
                Channel::Both => (l, r),
                Channel::Left => (l, l),
                Channel::Right => (r, r),
            };
            let g = gain(x as f32);
            let (now_top, now_bottom) = (y(l.max(r), g), y(l.min(r), g));
            let (top, bottom) = match last {
                Some((above, below)) => (above.min(now_top), below.max(now_bottom)),
                None => (now_top, now_bottom),
            };
            wave.push(x, top - 0.8, bottom + 0.8);
            last = Some((now_top, now_bottom));
        }
        wave.paint(window, origin, colors.ink);
        return;
    }

    // Zoomed in past the finer level: each column straight from the samples it spans, both
    // channels, with the next frame so neighbours join; never a block over several pixels.
    if frames_per_px < FINE as f64 {
        for x in left..right {
            let from = first_frame + column(x) * frames_per_px;
            if flip && (from >= peaks.frames as f64 || from + frames_per_px < 0.0) {
                continue;
            }
            if from >= peaks.frames as f64 {
                break;
            }
            let first = from.floor().max(0.0) as usize;
            let last = (from + frames_per_px).ceil() as usize + 1;
            let (lo, hi) = peaks.range(first, last.max(first + 1), channel);
            let g = gain(x as f32);
            wave.push(x, y(hi, g), y(lo, g));
        }
        wave.paint(window, origin, colors.ink);
        return;
    }

    // The finer level once a pixel holds less than a coarse bin: whole bins per column.
    let (bins, per_bin) = if frames_per_px < BIN as f64 {
        (peaks.levels(false, channel), FINE)
    } else {
        (peaks.levels(true, channel), BIN)
    };
    for x in left..right {
        let from = first_frame + column(x) * frames_per_px;
        let to = from + frames_per_px;
        if flip && (from >= peaks.frames as f64 || to < 0.0) {
            continue;
        }
        if from >= peaks.frames as f64 {
            break;
        }
        let first = (from / per_bin as f64).floor().max(0.0) as usize;
        let last = ((to / per_bin as f64).ceil() as usize).clamp(first + 1, bins.len());
        let Some(slice) = bins.get(first..last) else {
            if flip {
                continue;
            }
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

    fn stereo(left: Vec<f32>, right: Vec<f32>) -> Peaks {
        Peaks::from_buffer(
            Arc::new(justice_engine::SampleBuffer { left, right }),
            48_000,
        )
    }

    #[test]
    fn a_sound_on_one_side_is_as_tall_zoomed_in_as_out() {
        // Loud on the right only.
        let frames = BIN * 4;
        let peaks = stereo(vec![0.0; frames], vec![0.8; frames]);
        // Zoomed out: from the overviews; zoomed in: from the samples. All see the right.
        assert_eq!(peaks.bins[1], (0.0, 0.8));
        assert_eq!(peaks.fine[3], (0.0, 0.8));
        assert_eq!(peaks.range(BIN + 3, BIN + 9, Channel::Both), (0.0, 0.8));
        // The line under 3 frames a pixel reads both channels too.
        assert_eq!(peaks.at(10.5), Some((0.0, 0.8)));
    }

    #[test]
    fn each_channel_keeps_its_own_levels() {
        let frames = BIN * 4;
        let peaks = stereo(vec![0.0; frames], vec![0.8; frames]);
        assert_eq!(peaks.levels(true, Channel::Left)[1], (0.0, 0.0));
        assert_eq!(peaks.levels(false, Channel::Right)[3], (0.0, 0.8));
        assert_eq!(peaks.levels(true, Channel::Both)[1], (0.0, 0.8));
        assert_eq!(peaks.range(5, 9, Channel::Left), (0.0, 0.0));
        // A mono file has one: each side is it.
        let mono = stereo(vec![0.5; frames], Vec::new());
        assert_eq!(mono.levels(true, Channel::Right)[0], (0.0, 0.5));
        assert_eq!(mono.sample(3, Channel::Right), Some(0.5));
    }

    #[test]
    fn the_smooth_line_passes_through_every_sample() {
        let (p0, p1, p2, p3) = (0.1, -0.4, 0.7, 0.9);
        assert!((catmull_rom(p0, p1, p2, p3, 0.0) - p1).abs() < 1e-6);
        assert!((catmull_rom(p0, p1, p2, p3, 1.0) - p2).abs() < 1e-6);
        // Between, it bends rather than running straight.
        let middle = catmull_rom(p0, p1, p2, p3, 0.5);
        assert!((middle - (p1 + p2) / 2.0).abs() > 0.01);
    }

    #[test]
    fn a_long_file_is_read_from_its_samples() {
        // Over 90 seconds: the samples are there to the last frame.
        let frames = 48_000 * 100;
        let mut left = vec![0.0; frames];
        left[frames - 5] = 0.5;
        let peaks = stereo(left, Vec::new());
        assert_eq!(
            peaks.range(frames - 8, frames - 2, Channel::Both),
            (0.0, 0.5)
        );
        assert_eq!(peaks.at((frames - 5) as f64), Some((0.5, 0.5)));
    }

    #[test]
    fn columns_on_the_same_pixels_are_one_quad_and_edges_fall_between_pixels() {
        let mut columns = Columns::new(1.0);
        for x in 0..3 {
            columns.push(x, 10.25, 20.0);
        }
        // A gap: the next column is not a neighbour.
        columns.push(5, 10.25, 20.0);
        let runs = columns.runs();
        // The body, whole pixels 11..20, three columns long, then the one apart.
        assert!(runs.contains(&(0, 3, 11.0, 9.0, 1.0)));
        assert!(runs.contains(&(5, 1, 11.0, 9.0, 1.0)));
        // Row 10, three quarters covered, at three quarters' strength.
        assert!(runs.contains(&(0, 3, 10.0, 1.0, 0.75)));
    }
}
