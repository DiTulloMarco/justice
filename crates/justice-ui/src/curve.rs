//! Smooth curves over a stretch of the window, for shapes that move too freely for a
//! cached SVG (`docs/gpui.md` rule 5): each pixel's opacity is how much of it the shape
//! covers, so edges are antialiased, and pixels alike side by side are one quad.

use gpui::{Bounds, Corners, Pixels, RenderImage, Rgba, Window, fill, point, px, size};
use std::sync::Arc;

/// A run of pixels in one column: the first row, how many, and their opacity in
/// [`LEVELS`]ths.
type Run = (i32, i32, u8);

/// Opacity steps: finer ones do not show, and keep pixels that look alike apart.
const LEVELS: f32 = 32.0;

/// The curve's height at each pixel column's edges, in the window's own pixels from the
/// top of `bounds`; `y_at` gives it, a fraction of the height, from a fraction of the width.
pub(crate) fn sample(
    window: &Window,
    bounds: Bounds<Pixels>,
    y_at: impl Fn(f32) -> f32,
) -> Vec<f32> {
    let scale = window.scale_factor();
    let columns = (f32::from(bounds.size.width) * scale).round().max(0.0) as usize;
    let height = f32::from(bounds.size.height) * scale;
    (0..=columns)
        .map(|x| y_at(x as f32 / columns.max(1) as f32) * height)
        .collect()
}

/// Paints a line `width` thick along `ys` (from [`sample`]); what leaves `bounds` is cut.
pub(crate) fn line(window: &mut Window, bounds: Bounds<Pixels>, ys: &[f32], width: f32, ink: Rgba) {
    let half = width * window.scale_factor() / 2.0;
    let pieces = pieces(ys);
    paint(window, bounds, ys, beside(half), ink, |x, rows, runs| {
        line_runs(&pieces, x, half, rows, runs);
    });
}

/// Fills from the curve `ys` (from [`sample`]) down to the foot of `bounds`.
pub(crate) fn area(window: &mut Window, bounds: Bounds<Pixels>, ys: &[f32], ink: Rgba) {
    paint(window, bounds, ys, 0, ink, |x, rows, runs| {
        area_runs(ys[x], ys[x + 1], rows, runs);
    });
}

/// Fills between the curve and the height `base`, a fraction. Its edge on the curve is not
/// smooth: it goes under a [`line`].
pub(crate) fn fill_to(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ys: &[f32],
    base: f32,
    ink: Rgba,
) {
    let base = (base * f32::from(bounds.size.height) * window.scale_factor()).round() as i32;
    paint(window, bounds, ys, 0, ink, |x, rows, runs| {
        fill_runs(ys, x, base, rows, runs);
    });
}

/// Column `x` of the fill between the curve and the row `base`.
fn fill_runs(ys: &[f32], x: usize, base: i32, rows: i32, runs: &mut Vec<Run>) {
    let y = (0.5 * (ys[x] + ys[x + 1])).round().clamp(0.0, rows as f32) as i32;
    push(runs, y.min(base), (y - base).abs(), 1.0);
}

/// The curve across one pixel column.
#[derive(Clone, Copy)]
struct Piece {
    /// Its height at the column's left edge, and how much lower it is at the right one.
    from: f32,
    rise: f32,
    /// One over its length squared.
    scale: f32,
}

fn pieces(ys: &[f32]) -> Vec<Piece> {
    ys.windows(2)
        .map(|edges| {
            let rise = edges[1] - edges[0];
            Piece {
                from: edges[0],
                rise,
                scale: 1.0 / (1.0 + rise * rise),
            }
        })
        .collect()
}

/// How many columns to each side a line reaches into.
fn beside(half: f32) -> usize {
    (half + 0.5).ceil() as usize
}

/// Column `x` of the line along `pieces`: each pixel by how far its middle is from the curve
/// itself, the columns beside it included, so a sharp turn is round and nothing sticks out.
fn line_runs(pieces: &[Piece], x: usize, half: f32, rows: i32, runs: &mut Vec<Run>) {
    let reach = half + 0.5;
    let first = x.saturating_sub(beside(half));
    let near = &pieces[first..(x + beside(half) + 1).min(pieces.len())];
    let (mut high, mut low) = (f32::MAX, f32::MIN);
    for piece in near {
        let to = piece.from + piece.rise;
        high = high.min(piece.from).min(to);
        low = low.max(piece.from).max(to);
    }
    let from = (high - reach).floor().clamp(0.0, rows as f32) as i32;
    let to = (low + reach).ceil().clamp(0.0, rows as f32) as i32;
    for row in from..to {
        // Squared until the nearest is known: this runs for every pixel of the line.
        let mut nearest = f32::MAX;
        for (piece, column) in near.iter().zip(first..) {
            // From the pixel's middle to the piece of curve across `column`.
            let dx = x as f32 + 0.5 - column as f32;
            let dy = row as f32 + 0.5 - piece.from;
            let along = ((dx + dy * piece.rise) * piece.scale).clamp(0.0, 1.0);
            let (ax, ay) = (dx - along, dy - along * piece.rise);
            nearest = nearest.min(ax * ax + ay * ay);
        }
        push(runs, row, 1, reach - nearest.sqrt());
    }
}

/// Whether column `x` looks like the one before it, because the curve is level across both
/// and the `beside` columns around them.
fn level(ys: &[f32], x: usize, beside: usize) -> bool {
    x > beside
        && ys
            .get(x - beside - 1..=x + beside + 1)
            .is_some_and(|near| near.iter().all(|y| *y == near[0]))
}

/// A column under the edge from `from` to `to`: exactly the share of each pixel below it.
fn area_runs(from: f32, to: f32, rows: i32, runs: &mut Vec<Run>) {
    let (high, low) = (from.min(to), from.max(to));
    // How much of the column lies between the edge and the height `y`.
    let above = |y: f32| {
        if y <= high {
            0.0
        } else if y >= low {
            y - 0.5 * (high + low)
        } else {
            (y - high) * (y - high) / (2.0 * (low - high))
        }
    };
    let first = high.floor().clamp(0.0, rows as f32) as i32;
    let last = low.ceil().clamp(0.0, rows as f32) as i32;
    for row in first..last {
        push(runs, row, 1, above(row as f32 + 1.0) - above(row as f32));
    }
    push(runs, last, rows - last, 1.0);
}

/// Adds rows of one opacity, joining the run above when it is the same.
fn push(runs: &mut Vec<Run>, row: i32, count: i32, opacity: f32) {
    let level = (opacity.clamp(0.0, 1.0) * LEVELS).round() as u8;
    if level == 0 || count <= 0 {
        return;
    }
    match runs.last_mut() {
        Some((first, rows, same)) if *same == level && *first + *rows == row => *rows += count,
        _ => runs.push((row, count, level)),
    }
}

/// Paints the runs `column` gives for each pixel column (which one, and the rows there are);
/// columns alike side by side go down as one. A column depends on the curve across it and
/// `beside` columns to each side.
fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ys: &[f32],
    beside: usize,
    ink: Rgba,
    column: impl Fn(usize, i32, &mut Vec<Run>),
) {
    let scale = window.scale_factor();
    let left = (f32::from(bounds.left()) * scale).round();
    let top = (f32::from(bounds.top()) * scale).round();
    let rows = (f32::from(bounds.size.height) * scale).round() as i32;
    let put = |window: &mut Window, from: usize, to: usize, runs: &[Run]| {
        for &(row, count, level) in runs {
            let at = |x: f32, y: f32| point(px(x / scale), px(y / scale));
            window.paint_quad(fill(
                Bounds::new(
                    at(left + from as f32, top + row as f32),
                    size(px((to - from) as f32 / scale), px(count as f32 / scale)),
                ),
                Rgba {
                    a: ink.a * f32::from(level) / LEVELS,
                    ..ink
                },
            ));
        }
    };
    // One layer: ordered as a whole, not quad by quad.
    window.paint_layer(bounds, |window| {
        let columns = ys.len().saturating_sub(1);
        let (mut since, mut runs, mut next) = (0, Vec::new(), Vec::new());
        for x in 0..columns {
            if level(ys, x, beside) {
                continue;
            }
            next.clear();
            column(x, rows, &mut next);
            if next != runs {
                put(window, since, x, &runs);
                since = x;
                std::mem::swap(&mut runs, &mut next);
            }
        }
        put(window, since, columns, &runs);
    });
}

/// Width of a picture's tiles, in the window's own pixels: they fit GPUI's sprite atlas.
const TILE: usize = 512;

/// A line and the fill under it as pictures: a few sprites each time it is painted, where
/// [`line`] is thousands of quads. For curves that stay as they are for many frames. Give it
/// back with [`Picture::free`], or its sprites stay in the atlas.
pub(crate) struct Picture {
    tiles: Vec<Arc<RenderImage>>,
    rows: usize,
}

impl Picture {
    /// Draws the curve `ys` (from [`sample`] over bounds `height` high): a line `width`
    /// thick in `ink`, over a fill to the height `under.0`, a fraction, in `under.1`.
    pub(crate) fn new(
        window: &Window,
        height: Pixels,
        ys: &[f32],
        width: f32,
        ink: Rgba,
        under: Option<(f32, Rgba)>,
    ) -> Self {
        let scale = window.scale_factor();
        let rows = (f32::from(height) * scale).round().max(0.0) as usize;
        let half = width * scale / 2.0;
        let columns = ys.len().saturating_sub(1);
        let pieces = pieces(ys);
        let tiles = (0..columns)
            .step_by(TILE)
            .filter_map(|from| {
                let to = (from + TILE).min(columns);
                let pixels = draw(ys, &pieces, from..to, rows, half, ink, under);
                let image = image::RgbaImage::from_raw((to - from) as u32, rows as u32, pixels)?;
                Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
            })
            .collect();
        Self { tiles, rows }
    }

    /// Paints it with its top left corner at that of `bounds`.
    pub(crate) fn paint(&self, window: &mut Window, bounds: Bounds<Pixels>) {
        let scale = window.scale_factor();
        let left = (f32::from(bounds.left()) * scale).round();
        let top = (f32::from(bounds.top()) * scale).round();
        // GPUI rounds a sprite's corner down and its size up to whole pixels: a little inside
        // the pixel meant, so that no rounding error lands it on the next.
        let at = |x: f32, y: f32| point(px((x + 0.25) / scale), px((y + 0.25) / scale));
        for (index, tile) in self.tiles.iter().enumerate() {
            let columns = tile.size(0).width.0 as f32;
            let bounds = Bounds::new(
                at(left + (index * TILE) as f32, top),
                size(
                    px((columns - 0.5) / scale),
                    px((self.rows as f32 - 0.5) / scale),
                ),
            );
            window
                .paint_image(bounds, Corners::default(), Arc::clone(tile), 0, false)
                .ok();
        }
    }

    /// Takes its sprites out of the atlas.
    pub(crate) fn free(self, window: &mut Window) {
        for tile in self.tiles {
            window.drop_image(tile).ok();
        }
    }
}

/// The pixels of the curve's `columns`, `rows` high: blue, green, red and alpha, as GPUI
/// takes them.
fn draw(
    ys: &[f32],
    pieces: &[Piece],
    columns: std::ops::Range<usize>,
    rows: usize,
    half: f32,
    ink: Rgba,
    under: Option<(f32, Rgba)>,
) -> Vec<u8> {
    let wide = columns.len();
    let mut pixels = vec![0; wide * rows * 4];
    let mut runs = Vec::new();
    for (place, x) in columns.enumerate() {
        if let Some((base, color)) = under {
            let base = (base * rows as f32).round() as i32;
            runs.clear();
            fill_runs(ys, x, base, rows as i32, &mut runs);
            lay(&mut pixels, wide, place, &runs, color);
        }
        runs.clear();
        line_runs(pieces, x, half, rows as i32, &mut runs);
        lay(&mut pixels, wide, place, &runs, ink);
    }
    pixels
}

/// Lays runs of `color` over what column `place` of `pixels` (`wide` across) holds already.
fn lay(pixels: &mut [u8], wide: usize, place: usize, runs: &[Run], color: Rgba) {
    for &(first, count, level) in runs {
        let over = color.a * f32::from(level) / LEVELS;
        for row in first..first + count {
            let at = (row as usize * wide + place) * 4;
            let Some(pixel) = pixels.get_mut(at..at + 4) else {
                continue;
            };
            let below = f32::from(pixel[3]) / 255.0 * (1.0 - over);
            let alpha = over + below;
            if alpha <= 0.0 {
                continue;
            }
            for (part, value) in pixel.iter_mut().zip([color.b, color.g, color.r]) {
                let mixed = (value * over + f32::from(*part) / 255.0 * below) / alpha;
                *part = (mixed * 255.0).round() as u8;
            }
            pixel[3] = (alpha * 255.0).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(runs: &[Run]) -> f32 {
        runs.iter()
            .map(|(_, rows, level)| *rows as f32 * f32::from(*level) / LEVELS)
            .sum()
    }

    #[test]
    fn a_picture_looks_like_the_quads_it_replaces() {
        let (ink, under) = (
            Rgba {
                r: 0.9,
                g: 0.5,
                b: 0.2,
                a: 1.0,
            },
            Rgba {
                r: 0.3,
                g: 0.6,
                b: 0.9,
                a: 0.16,
            },
        );
        let rows = 40;
        let ys: Vec<f32> = (0..=60)
            .map(|x| {
                if x > 45 {
                    33.0
                } else {
                    20.0 + 12.0 * (x as f32 / 7.0).sin()
                }
            })
            .collect();
        let pieces = pieces(&ys);
        let picture = draw(&ys, &pieces, 10..60, rows, 0.75, ink, Some((0.9, under)));
        for x in 10..60 {
            // The same column as the window blends its quads, on a dark background.
            let back = 0.1;
            let mut quads = vec![[back; 3]; rows];
            let mut blend = |runs: &[Run], color: Rgba| {
                for &(first, count, level) in runs {
                    let a = color.a * f32::from(level) / LEVELS;
                    for row in first..first + count {
                        let pixel = &mut quads[row as usize];
                        for (part, value) in pixel.iter_mut().zip([color.b, color.g, color.r]) {
                            *part = value * a + *part * (1.0 - a);
                        }
                    }
                }
            };
            let mut runs = Vec::new();
            fill_runs(&ys, x, 36, rows as i32, &mut runs);
            blend(&runs, under);
            runs.clear();
            line_runs(&pieces, x, 0.75, rows as i32, &mut runs);
            blend(&runs, ink);
            for (row, wanted) in quads.iter().enumerate() {
                let pixel = &picture[(row * 50 + x - 10) * 4..][..4];
                let a = f32::from(pixel[3]) / 255.0;
                for (part, wanted) in pixel.iter().zip(wanted) {
                    let shown = f32::from(*part) / 255.0 * a + back * (1.0 - a);
                    assert!(
                        (shown - wanted).abs() < 1.6 / 255.0,
                        "{x},{row}: {shown} {wanted}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_column_passed_over_as_level_is_like_the_one_before() {
        // Level, a slope, level again, a jump and level to the end.
        let mut ys = vec![20.25; 12];
        ys.extend((1..=10).map(|x| 20.25 + 0.7 * x as f32));
        ys.extend([27.25; 12]);
        ys.extend([60.0; 12]);
        let pieces = pieces(&ys);
        let runs = |x| {
            let mut runs = Vec::new();
            line_runs(&pieces, x, 0.75, 100, &mut runs);
            runs
        };
        let passed: Vec<usize> = (0..pieces.len())
            .filter(|x| level(&ys, *x, beside(0.75)))
            .collect();
        assert!(passed.len() > 15, "{passed:?}");
        for x in passed {
            assert_eq!(runs(x), runs(x - 1), "column {x}");
        }
        assert!(!level(&ys, 0, 0));
    }

    #[test]
    fn a_line_is_as_heavy_wherever_it_lies_and_heavier_across_when_steep() {
        for y in [20.0, 20.25, 20.5, 20.9] {
            let mut runs = Vec::new();
            line_runs(&pieces(&[y; 12]), 5, 1.0, 100, &mut runs);
            assert!((covered(&runs) - 2.0).abs() < 0.1, "at {y}: {runs:?}");
        }
        let mut runs = Vec::new();
        let steep: Vec<f32> = (0..12).map(|x| 20.0 + 3.0 * x as f32).collect();
        line_runs(&pieces(&steep), 5, 1.0, 100, &mut runs);
        let wanted = 2.0 * 10.0_f32.sqrt();
        assert!((covered(&runs) - wanted).abs() < 0.3, "{runs:?}");
        // Softer at its edges than inside.
        assert!(runs[0].2 < LEVELS as u8 && runs.len() > 2);
    }

    #[test]
    fn a_sharp_peak_does_not_stick_out_above_its_top() {
        // Up 30 pixels and down again within two columns, its top at 40.
        let ys = [70.0, 70.0, 70.0, 40.0, 70.0, 70.0, 70.0];
        for x in 0..6 {
            let mut runs = Vec::new();
            line_runs(&pieces(&ys), x, 1.0, 100, &mut runs);
            assert!(runs.iter().all(|(row, ..)| *row >= 38), "{x}: {runs:?}");
            let mut runs = Vec::new();
            area_runs(ys[x], ys[x + 1], 100, &mut runs);
            assert!(runs.iter().all(|(row, ..)| *row >= 40), "{x}: {runs:?}");
        }
        let mut runs = Vec::new();
        area_runs(40.0, 70.0, 100, &mut runs);
        assert!((covered(&runs) - 45.0).abs() < 0.5, "{runs:?}");
    }

    #[test]
    fn shapes_stay_inside_and_an_area_reaches_the_foot() {
        for y in [-50.0, -0.4, 99.8, 160.0] {
            for area in [false, true] {
                let mut runs = Vec::new();
                if area {
                    area_runs(y, y + 1.0, 100, &mut runs);
                } else {
                    line_runs(&pieces(&[y, y + 1.0]), 0, 1.0, 100, &mut runs);
                }
                assert!(runs.iter().all(|(row, n, _)| *row >= 0 && row + n <= 100));
            }
        }
        let mut runs = Vec::new();
        area_runs(40.25, 40.25, 100, &mut runs);
        assert!((covered(&runs) - 59.75).abs() < 0.05, "{runs:?}");
    }
}
