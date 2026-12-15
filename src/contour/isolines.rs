//! Contour lines over a grid of heights, in tile coordinates.

use contour::ContourBuilder;

/// Heights at evenly spaced points: `cells + 1 + 2 * buffer` points a side.
/// Point `(buffer, buffer)` is the tile's top-left corner, point
/// `(buffer + cells, buffer + cells)` its bottom-right one.
pub struct Grid {
    pub cells: usize,
    pub buffer: usize,
    pub heights: Vec<f64>,
}

impl Grid {
    pub fn side(&self) -> usize {
        self.cells + 1 + 2 * self.buffer
    }
}

/// The lines of one height, each a run of points in tile coordinates
/// (`0..extent` across the tile; the buffer lies outside that).
#[derive(Debug, Clone, PartialEq)]
pub struct Isoline {
    pub height: f64,
    pub lines: Vec<Vec<(f64, f64)>>,
}

/// The heights in `0, step, 2 step...` that the grid crosses.
pub fn thresholds(heights: &[f64], step: f64) -> Vec<f64> {
    let (low, high) = heights
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &h| (lo.min(h), hi.max(h)));
    if step <= 0.0 || low > high {
        return Vec::new();
    }
    let first = (low / step).ceil() as i64;
    let last = (high / step).floor() as i64;
    (first..=last).map(|k| k as f64 * step).collect()
}

pub fn isolines(grid: &Grid, thresholds: &[f64], extent: f64) -> Vec<Isoline> {
    let side = grid.side();
    let Ok(lines) = ContourBuilder::new(side, side, true).lines(&grid.heights, thresholds) else {
        return Vec::new();
    };
    // The builder puts point i at i + 0.5 and closes rings along the grid's
    // edge; those edge pieces are not contours and are cut away.
    let scale = extent / grid.cells as f64;
    let shift = 0.5 + grid.buffer as f64;
    let edge = side as f64;
    let on_edge = |x: f64, y: f64| x <= 0.0 || y <= 0.0 || x >= edge || y >= edge;
    lines
        .into_iter()
        .map(|line| {
            let (geometry, height) = line.into_inner();
            let mut runs = Vec::new();
            for ring in geometry.0 {
                let mut run: Vec<(f64, f64)> = Vec::new();
                for point in ring.0 {
                    if on_edge(point.x, point.y) {
                        if run.len() > 1 {
                            runs.push(std::mem::take(&mut run));
                        }
                        run.clear();
                    } else {
                        run.push(((point.x - shift) * scale, (point.y - shift) * scale));
                    }
                }
                if run.len() > 1 {
                    runs.push(run);
                }
            }
            Isoline {
                height,
                lines: runs,
            }
        })
        .filter(|isoline| !isoline.lines.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slope rising 10 m per cell to the east: 0 at the tile's west edge.
    fn slope(cells: usize, buffer: usize) -> Grid {
        let side = cells + 1 + 2 * buffer;
        let heights = (0..side * side)
            .map(|i| ((i % side) as f64 - buffer as f64) * 10.0)
            .collect();
        Grid {
            cells,
            buffer,
            heights,
        }
    }

    #[test]
    fn thresholds_are_the_multiples_the_heights_cross() {
        assert_eq!(
            thresholds(&[-15.0, 7.0, 31.0], 10.0),
            [-10.0, 0.0, 10.0, 20.0, 30.0]
        );
        assert_eq!(thresholds(&[1.0, 9.0], 10.0), Vec::<f64>::new());
        assert_eq!(thresholds(&[], 10.0), Vec::<f64>::new());
    }

    #[test]
    fn a_slope_gives_straight_north_south_lines_where_the_height_is_met() {
        let grid = slope(4, 1);
        let found = isolines(&grid, &[20.0], 4096.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].height, 20.0);
        // 20 m is two cells east of the west edge: x = 2 / 4 of the tile.
        let points: Vec<_> = found[0].lines.iter().flatten().collect();
        assert!(points.len() >= 2);
        assert!(
            points.iter().all(|(x, _)| (x - 2048.0).abs() < 1e-6),
            "{points:?}"
        );
        let (top, bottom) = points.iter().fold((f64::MAX, f64::MIN), |(t, b), (_, y)| {
            (t.min(*y), b.max(*y))
        });
        // The line spans the tile and runs into the buffer, but not along the edge.
        assert!(top < 0.0 && bottom > 4096.0, "{top} {bottom}");
        assert!(found[0].lines.iter().flatten().all(|(x, _)| *x > 0.0));
    }
}
