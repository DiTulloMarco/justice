//! Smooth curves over a stretch of the window, for shapes that move too freely for a
//! cached SVG (`docs/gpui.md` rule 5): each pixel's opacity is how much of it the shape
//! covers, so edges are antialiased, and pixels alike side by side are one quad.

use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, size};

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
    paint(window, bounds, ys, ink, |x, rows, runs| {
        line_runs(ys, x, half, rows, runs);
    });
}

/// Fills from the curve `ys` (from [`sample`]) down to the foot of `bounds`.
pub(crate) fn area(window: &mut Window, bounds: Bounds<Pixels>, ys: &[f32], ink: Rgba) {
    paint(window, bounds, ys, ink, |x, rows, runs| {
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
    paint(window, bounds, ys, ink, |x, rows, runs| {
        let y = (0.5 * (ys[x] + ys[x + 1])).round().clamp(0.0, rows as f32) as i32;
        push(runs, y.min(base), (y - base).abs(), 1.0);
    });
}

/// Column `x` of the line along `ys`: each pixel by how far its middle is from the curve
/// itself, the columns beside it included, so a sharp turn is round and nothing sticks out.
fn line_runs(ys: &[f32], x: usize, half: f32, rows: i32, runs: &mut Vec<Run>) {
    let reach = half + 0.5;
    let beside = reach.ceil() as usize;
    let first = x.saturating_sub(beside);
    let near = &ys[first..(x + beside + 2).min(ys.len())];
    let high = near.iter().copied().fold(f32::MAX, f32::min);
    let low = near.iter().copied().fold(f32::MIN, f32::max);
    let from = (high - reach).floor().clamp(0.0, rows as f32) as i32;
    let to = (low + reach).ceil().clamp(0.0, rows as f32) as i32;
    for row in from..to {
        let away = near
            .windows(2)
            .zip(first..)
            .map(|(edges, column)| {
                // From the pixel's middle to the piece of curve across `column`.
                let (dx, dy) = (x as f32 + 0.5 - column as f32, row as f32 + 0.5 - edges[0]);
                let rise = edges[1] - edges[0];
                let along = ((dx + dy * rise) / (1.0 + rise * rise)).clamp(0.0, 1.0);
                (dx - along).hypot(dy - along * rise)
            })
            .fold(f32::MAX, f32::min);
        push(runs, row, 1, reach - away);
    }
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

/// Paints the runs `column` gives for each pixel column (which one, and the rows there are); columns alike side by side go down as one.
fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ys: &[f32],
    ink: Rgba,
    column: impl Fn(usize, i32, &mut Vec<Run>),
) {
    let scale = window.scale_factor();
    let left = (f32::from(bounds.left()) * scale).round();
    let top = (f32::from(bounds.top()) * scale).round();
    let rows = (f32::from(bounds.size.height) * scale).round() as i32;
    let mut quads = Vec::new();
    let mut put = |from: usize, to: usize, runs: &[Run]| {
        for &(row, count, level) in runs {
            let at = |x: f32, y: f32| point(px(x / scale), px(y / scale));
            quads.push(fill(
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
    let (mut since, mut runs, mut next) = (0, Vec::new(), Vec::new());
    for x in 0..ys.len().saturating_sub(1) {
        next.clear();
        column(x, rows, &mut next);
        if next != runs {
            put(since, x, &runs);
            since = x;
            std::mem::swap(&mut runs, &mut next);
        }
    }
    put(since, ys.len().saturating_sub(1), &runs);
    // One layer: ordered as a whole, not quad by quad.
    window.paint_layer(bounds, |window| {
        quads.into_iter().for_each(|quad| window.paint_quad(quad));
    });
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
    fn a_line_is_as_heavy_wherever_it_lies_and_heavier_across_when_steep() {
        for y in [20.0, 20.25, 20.5, 20.9] {
            let mut runs = Vec::new();
            line_runs(&[y; 12], 5, 1.0, 100, &mut runs);
            assert!((covered(&runs) - 2.0).abs() < 0.1, "at {y}: {runs:?}");
        }
        let mut runs = Vec::new();
        let steep: Vec<f32> = (0..12).map(|x| 20.0 + 3.0 * x as f32).collect();
        line_runs(&steep, 5, 1.0, 100, &mut runs);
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
            line_runs(&ys, x, 1.0, 100, &mut runs);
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
                    line_runs(&[y, y + 1.0], 0, 1.0, 100, &mut runs);
                }
                assert!(runs.iter().all(|(row, n, _)| *row >= 0 && row + n <= 100));
            }
        }
        let mut runs = Vec::new();
        area_runs(40.25, 40.25, 100, &mut runs);
        assert!((covered(&runs) - 59.75).abs() < 0.05, "{runs:?}");
    }
}
