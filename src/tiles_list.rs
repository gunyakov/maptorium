//! Tiles covered by a polygon (helpers/tilesList.ts with helpers/EPSG3857.ts).
//!
//! Points are projected the way the old server did (Web Mercator, 256 pixels
//! per tile at zoom 0) and then cut by the map's tile size, so jobs cover the
//! same tiles the old server cached for 256 and 512 pixel maps.
//!
//! A tile is in the list when it touches the polygon at all: a polygon edge
//! crosses it, or it lies inside. The old server checked only the tile
//! corners and missed tiles a thin or small polygon passes through.

use serde::Deserialize;

/// Web Mercator ends here; the poles do not project.
const MAX_LATITUDE: f64 = 85.051_128_779_806_59;
/// Pixels of one tile at zoom 0 in the projection.
const BASE_TILE: f64 = 256.0;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct LatLng {
    pub lat: f64,
    pub lng: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileXYZ {
    pub z: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

/// The polygon's position in pixels at `zoom`.
fn lat_lng_to_point(at: LatLng, zoom: u32) -> Point {
    let scale = BASE_TILE * f64::from(1u32 << zoom);
    let lat = at.lat.clamp(-MAX_LATITUDE, MAX_LATITUDE).to_radians();
    let x = (at.lng + 180.0) / 360.0;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0;
    Point {
        x: x * scale,
        y: y * scale,
    }
}

/// Tiles of `tile_size` pixels at `zoom` that touch the polygon, row by row.
pub fn tile_list_by_polygon(points: &[LatLng], zoom: u32, tile_size: u32) -> Vec<TileXYZ> {
    if points.len() < 3 || tile_size == 0 {
        return Vec::new();
    }
    let size = f64::from(tile_size);
    let polygon: Vec<Point> = points
        .iter()
        .map(|p| {
            let point = lat_lng_to_point(*p, zoom);
            Point {
                x: point.x / size,
                y: point.y / size,
            }
        })
        .collect();
    let last = tiles_per_side(zoom, tile_size) - 1;
    let (min, max) = bounds(&polygon);
    let to_tile = |v: f64| (v.floor().max(0.0) as u32).min(last);
    let mut tiles = Vec::new();
    for y in to_tile(min.y)..=to_tile(max.y) {
        for x in to_tile(min.x)..=to_tile(max.x) {
            if touches(&polygon, f64::from(x), f64::from(y)) {
                tiles.push(TileXYZ { z: zoom, x, y });
            }
        }
    }
    tiles
}

/// How many tiles the polygon's bounding box holds: an upper bound of
/// [`tile_list_by_polygon`]'s length that costs nothing to compute.
pub fn tiles_in_bounds(points: &[LatLng], zoom: u32, tile_size: u32) -> u64 {
    if points.is_empty() || tile_size == 0 {
        return 0;
    }
    let size = f64::from(tile_size);
    let polygon: Vec<Point> = points
        .iter()
        .map(|p| lat_lng_to_point(*p, zoom))
        .map(|p| Point {
            x: p.x / size,
            y: p.y / size,
        })
        .collect();
    let (min, max) = bounds(&polygon);
    let side = |a: f64, b: f64| (b.floor() - a.floor()).max(0.0) as u64 + 1;
    side(min.x, max.x) * side(min.y, max.y)
}

fn tiles_per_side(zoom: u32, tile_size: u32) -> u32 {
    let pixels = 256u64 << zoom;
    (pixels / u64::from(tile_size)).max(1) as u32
}

fn bounds(polygon: &[Point]) -> (Point, Point) {
    let mut min = Point {
        x: f64::INFINITY,
        y: f64::INFINITY,
    };
    let mut max = Point {
        x: f64::NEG_INFINITY,
        y: f64::NEG_INFINITY,
    };
    for p in polygon {
        min.x = min.x.min(p.x);
        min.y = min.y.min(p.y);
        max.x = max.x.max(p.x);
        max.y = max.y.max(p.y);
    }
    (min, max)
}

/// Does the unit square at (x, y) touch the polygon (in tile units)?
fn touches(polygon: &[Point], x: f64, y: f64) -> bool {
    let crossed = edges(polygon).any(|(a, b)| segment_meets_square(a, b, x, y));
    crossed
        || inside(
            polygon,
            Point {
                x: x + 0.5,
                y: y + 0.5,
            },
        )
}

fn edges(polygon: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .map(|(a, b)| (*a, *b))
}

/// Liang–Barsky: does the segment a-b pass through the open square
/// (x, x+1) × (y, y+1)? Merely running along a tile's border does not count.
fn segment_meets_square(a: Point, b: Point, x: f64, y: f64) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let mut t0: f64 = 0.0;
    let mut t1: f64 = 1.0;
    let sides = [
        (-dx, a.x - x),
        (dx, x + 1.0 - a.x),
        (-dy, a.y - y),
        (dy, y + 1.0 - a.y),
    ];
    for (p, q) in sides {
        if p == 0.0 {
            if q <= 0.0 {
                return false;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
    }
    t0 < t1
}

/// Even-odd point in polygon.
fn inside(polygon: &[Point], at: Point) -> bool {
    edges(polygon).fold(false, |inside, (a, b)| {
        let crosses =
            (a.y > at.y) != (b.y > at.y) && at.x < a.x + (at.y - a.y) * (b.x - a.x) / (b.y - a.y);
        inside != crosses
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, lng: f64) -> LatLng {
        LatLng { lat, lng }
    }

    /// The point at tile coordinates (tx, ty) of zoom `zoom`, 256 px tiles.
    fn tile_point(zoom: u32, tx: f64, ty: f64) -> LatLng {
        let n = f64::from(1u32 << zoom);
        let m = std::f64::consts::PI * (1.0 - 2.0 * ty / n);
        at(m.sinh().atan().to_degrees(), tx / n * 360.0 - 180.0)
    }

    /// The corners of tile (x, y), shrunk inward by `inset` (0..0.5).
    fn tile_square(zoom: u32, x: u32, y: u32, inset: f64) -> Vec<LatLng> {
        let (x, y) = (f64::from(x), f64::from(y));
        let (near, far) = (inset, 1.0 - inset);
        vec![
            tile_point(zoom, x + near, y + near),
            tile_point(zoom, x + far, y + near),
            tile_point(zoom, x + far, y + far),
            tile_point(zoom, x + near, y + far),
        ]
    }

    fn xy(tiles: &[TileXYZ]) -> Vec<(u32, u32)> {
        tiles.iter().map(|t| (t.x, t.y)).collect()
    }

    #[test]
    fn a_polygon_inside_one_tile_still_gets_that_tile() {
        let tiles = tile_list_by_polygon(&tile_square(10, 600, 300, 0.4), 10, 256);
        assert_eq!(
            tiles,
            [TileXYZ {
                z: 10,
                x: 600,
                y: 300
            }]
        );
    }

    #[test]
    fn a_polygon_over_two_by_two_tiles_gets_four() {
        let mut points = tile_square(10, 600, 300, 0.5);
        points[1] = tile_square(10, 601, 300, 0.5)[1];
        points[2] = tile_square(10, 601, 301, 0.5)[2];
        points[3] = tile_square(10, 600, 301, 0.5)[3];
        let tiles = tile_list_by_polygon(&points, 10, 256);
        assert_eq!(xy(&tiles), [(600, 300), (601, 300), (600, 301), (601, 301)]);
    }

    #[test]
    fn a_thin_slanted_strip_gets_the_tiles_it_crosses_and_no_others() {
        // Crosses from row 0 to row 1 at x = 2.6.
        let points = [
            tile_point(2, 0.5, 0.3),
            tile_point(2, 3.5, 1.3),
            tile_point(2, 3.5, 1.31),
        ];
        let tiles = tile_list_by_polygon(&points, 2, 256);
        assert_eq!(xy(&tiles), [(0, 0), (1, 0), (2, 0), (2, 1), (3, 1)]);
    }

    #[test]
    fn a_tile_whose_border_the_polygon_only_runs_along_is_left_out() {
        // Exactly tile (600, 300): the neighbours share borders only.
        let tiles = tile_list_by_polygon(&tile_square(10, 600, 300, 0.0), 10, 256);
        assert_eq!(xy(&tiles), [(600, 300)]);
    }

    #[test]
    fn large_tiles_are_counted_in_their_own_grid() {
        // 512 px tiles: zoom 10 has 512 of them per side.
        let tiles = tile_list_by_polygon(&tile_square(10, 600, 300, 0.4), 10, 512);
        assert_eq!(xy(&tiles), [(300, 150)]);
    }

    #[test]
    fn the_bounds_count_every_tile_of_the_box() {
        let mut points = tile_square(10, 600, 300, 0.5);
        points[2] = tile_square(10, 602, 301, 0.5)[2];
        assert_eq!(tiles_in_bounds(&points, 10, 256), 3 * 2);
    }

    #[test]
    fn too_few_points_make_no_tiles() {
        assert!(tile_list_by_polygon(&[at(0.0, 0.0), at(1.0, 1.0)], 5, 256).is_empty());
    }
}
