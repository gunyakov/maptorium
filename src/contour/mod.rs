//! Contour lines drawn from elevation tiles (maps/opentopo_contour.ts, which
//! ran maplibre-contour on the server). A map script with a `contour` table
//! instead of `url` gets vector tiles made here from another map's DEM tiles;
//! they are cached like downloaded ones, and so are the DEM tiles, so the
//! lines work offline once fetched.
//!
//! Where the DEM has no tile at a zoom (many regions stop below its maxzoom),
//! the nearest coarser tile is stretched instead.

mod dem;
mod isolines;
mod mvt;

pub use dem::DemEncoding;

use crate::http_engine::HttpEngine;
use crate::map::MapHandler;
use dem::{Dem, Mosaic};
use isolines::{Grid, isolines, thresholds};
use mvt::{EXTENT, LineFeature};
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;
use tokio::sync::Semaphore;

/// What a script's `contour` table declares.
#[derive(Debug, Clone, PartialEq)]
pub struct ContourSpec {
    /// The id of the map whose tiles hold the heights.
    pub dem: String,
    pub encoding: DemEncoding,
    /// The DEM's highest zoom; finer tiles stretch it.
    pub maxzoom: u32,
    /// From a zoom on (until the next entry): metres between lines, the
    /// first entry the thinnest. A line whose height is a multiple of entry
    /// `i` gets `level = i`, so styles draw `level 1` lines thicker.
    pub levels: BTreeMap<u32, Vec<f64>>,
}

impl ContourSpec {
    fn levels_at(&self, z: u32) -> Option<&[f64]> {
        self.levels
            .range(..=z)
            .next_back()
            .map(|(_, l)| l.as_slice())
    }
}

/// The layer the tiles carry, with `ele` and `level` on each line, as
/// maplibre-contour names them.
const LAYER: &str = "contours";
/// How many zooms below the wanted one a missing DEM tile is looked for.
const FALLBACK_ZOOMS: u32 = 5;
/// Grid cells across a tile at least, so stretched DEM gives smooth lines.
const MIN_CELLS: usize = 128;
/// Each tile fetches several DEM tiles; a few at a time keeps the DEM
/// server answering instead of timing out while the map pans.
static GENERATIONS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));

/// The tile `z/x/y`: a vector tile, or empty when there is nothing to draw
/// (below the first zoom with levels, flat ground, no DEM). An error is a
/// failed download, to be tried again later.
pub async fn generate(
    spec: &ContourSpec,
    dem: &MapHandler,
    http: &HttpEngine,
    z: u32,
    x: u32,
    y: u32,
) -> Result<Vec<u8>, String> {
    let Some(levels) = spec.levels_at(z) else {
        return Ok(Vec::new());
    };
    let _turn = GENERATIONS.acquire().await.map_err(|e| e.to_string())?;
    let top = z.min(spec.maxzoom);
    for dem_z in (top.saturating_sub(FALLBACK_ZOOMS)..=top).rev() {
        let shift = z - dem_z;
        let centre = (i64::from(x >> shift), i64::from(y >> shift));
        let Some(bytes) = dem_tile(dem, http, dem_z, centre).await? else {
            continue;
        };
        let mut raw = HashMap::from([(centre, bytes)]);
        for tile in neighbours(centre, dem_z) {
            if let Some(bytes) = dem_tile(dem, http, dem_z, tile).await? {
                raw.insert(tile, bytes);
            }
        }
        let (encoding, levels) = (spec.encoding, levels.to_vec());
        return tokio::task::spawn_blocking(move || {
            let tiles = raw
                .into_iter()
                .map(|(at, bytes)| Dem::decode(&bytes, encoding).map(|dem| (at, dem)))
                .collect::<Result<HashMap<_, _>, _>>()?;
            let mosaic = Mosaic::new(centre, tiles).ok_or("no centre DEM tile")?;
            Ok(contour_tile(&mosaic, shift, (x, y), &levels))
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(Vec::new())
}

/// The 8 tiles around `centre` at zoom `z`; across the date line x wraps,
/// past the poles there is nothing.
fn neighbours(centre: (i64, i64), z: u32) -> impl Iterator<Item = (i64, i64)> {
    let rows = 1i64 << z;
    (-1..=1)
        .flat_map(move |dy| (-1..=1).map(move |dx| (centre.0 + dx, centre.1 + dy)))
        .filter(move |&tile| tile != centre && (0..rows).contains(&tile.1))
}

/// A DEM tile from the DEM map's cache, else downloaded into it; `None` when
/// the source has none. `at.0` may lie past the date line; it is wrapped.
async fn dem_tile(
    dem: &MapHandler,
    http: &HttpEngine,
    z: u32,
    at: (i64, i64),
) -> Result<Option<Vec<u8>>, String> {
    let x = at.0.rem_euclid(1i64 << z) as u32;
    let y = at.1 as u32;
    if let Some(tile) = dem.check_tile(z, x, y, true).await {
        let bytes = tile.b.unwrap_or_default();
        return Ok((!bytes.is_empty()).then_some(bytes));
    }
    match dem.download_url(http, z, x, y, false).await {
        (200, bytes) if !bytes.is_empty() => Ok(Some(bytes)),
        (200 | 404, _) => Ok(None),
        (code, _) => Err(format!("DEM tile {z}/{x}/{y}: HTTP {code}")),
    }
}

/// Draws tile `(x, y)` lying `shift` zooms below the mosaic's zoom.
fn contour_tile(mosaic: &Mosaic, shift: u32, (x, y): (u32, u32), levels: &[f64]) -> Vec<u8> {
    let size = mosaic.tile_size();
    // DEM pixels the tile spans, and its top-left corner in global pixels.
    let span = size as f64 / f64::from(1u32 << shift);
    let (left, top) = (f64::from(x) * span, f64::from(y) * span);
    let cells = (size >> shift).clamp(MIN_CELLS.min(size), size);
    let buffer = 1;
    let side = cells + 1 + 2 * buffer;
    let step = span / cells as f64;
    let heights = (0..side * side)
        .map(|i| {
            let (col, row) = ((i % side) as f64, (i / side) as f64);
            let offset = |n: f64| (n - buffer as f64) * step;
            mosaic.height(left + offset(col), top + offset(row))
        })
        .collect();
    let grid = Grid {
        cells,
        buffer,
        heights,
    };
    let Some(&minor) = levels.first() else {
        return Vec::new();
    };
    let found = isolines(&grid, &thresholds(&grid.heights, minor), f64::from(EXTENT));
    let features: Vec<LineFeature> = found
        .into_iter()
        .map(|line| LineFeature {
            properties: vec![
                ("ele", line.height.round() as i64),
                ("level", level_of(line.height, levels)),
            ],
            lines: line.lines,
        })
        .collect();
    mvt::encode(LAYER, &features)
}

/// The last entry of `levels` that `height` is a multiple of.
fn level_of(height: f64, levels: &[f64]) -> i64 {
    levels
        .iter()
        .rposition(|&level| {
            let times = height / level;
            (times - times.round()).abs() < 1e-6
        })
        .unwrap_or(0) as i64
}

/// Helpers for tests of the maps that use contour tiles.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::dem::tests::{dem, terrarium_png};

    /// A terrarium PNG of a 600 m hill in the middle of a 64 px tile.
    pub(crate) fn hill_png() -> Vec<u8> {
        terrarium_png(&dem(64, |x, y| {
            let (dx, dy) = (x as f32 - 31.5, y as f32 - 31.5);
            600.0 - (dx * dx + dy * dy).sqrt() * 10.0
        }))
    }

    /// The `ele` of every line in a contour tile.
    pub(crate) fn decode_heights(tile: &[u8]) -> Vec<i64> {
        super::mvt::tests::decode(tile)
            .features
            .iter()
            .map(|feature| feature.1[0].1)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::dem::tests::dem;
    use super::*;

    fn spec() -> ContourSpec {
        ContourSpec {
            dem: "dem".into(),
            encoding: DemEncoding::Terrarium,
            maxzoom: 12,
            levels: BTreeMap::from([(10, vec![50.0, 1000.0]), (12, vec![10.0, 100.0])]),
        }
    }

    #[test]
    fn levels_hold_from_their_zoom_until_the_next() {
        let spec = spec();
        assert_eq!(spec.levels_at(9), None);
        assert_eq!(spec.levels_at(11), Some(&[50.0, 1000.0][..]));
        assert_eq!(spec.levels_at(16), Some(&[10.0, 100.0][..]));
        assert_eq!(level_of(1000.0, &[50.0, 1000.0]), 1);
        assert_eq!(level_of(1050.0, &[50.0, 1000.0]), 0);
    }

    #[test]
    fn neighbours_wrap_east_west_but_stop_at_the_poles() {
        let around: Vec<_> = neighbours((0, 0), 2).collect();
        assert_eq!(around, [(-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)]);
        assert_eq!(neighbours((1, 1), 2).count(), 8);
    }

    /// A hill: heights fall from 600 m at the centre of the tile.
    fn hill_mosaic() -> Mosaic {
        let tile = dem(64, |x, y| {
            let (dx, dy) = (x as f32 - 31.5, y as f32 - 31.5);
            600.0 - (dx * dx + dy * dy).sqrt() * 10.0
        });
        Mosaic::new((3, 3), HashMap::from([((3, 3), tile)])).unwrap()
    }

    #[test]
    fn a_hill_gives_rings_with_heights_and_levels() {
        let tile = contour_tile(&hill_mosaic(), 0, (3, 3), &[50.0, 200.0]);
        let layer = mvt::tests::decode(&tile);
        assert_eq!(layer.name, "contours");
        let heights: Vec<i64> = layer.features.iter().map(|f| f.1[0].1).collect();
        // From the rim (about 600 - 450 = 150 m at the corners) up to 550 m.
        assert_eq!(heights, [200, 250, 300, 350, 400, 450, 500, 550]);
        for (kind, props, lines) in &layer.features {
            assert_eq!(*kind, 2);
            let level = if props[0].1 % 200 == 0 { 1 } else { 0 };
            assert_eq!(props[1], ("level".to_owned(), level));
            assert!(
                lines
                    .iter()
                    .flatten()
                    .all(|&(x, y)| (-200..4300).contains(&x) && (-200..4300).contains(&y))
            );
        }
        // The 550 m ring is closed and centred.
        let ring = &layer.features.last().unwrap().2[0];
        let (cx, cy) = ring.iter().fold((0, 0), |(a, b), &(x, y)| (a + x, b + y));
        let n = ring.len() as i64;
        assert!(((cx / n) - 2048).abs() < 40 && ((cy / n) - 2048).abs() < 40);
    }

    #[test]
    fn a_finer_tile_draws_its_part_of_the_stretched_dem() {
        // The top-left quarter of the hill, one zoom finer: the hill's top
        // is its bottom-right corner, and a line of height h lies
        // (600 - h) / 10 DEM pixels from it, 128 tile units per pixel.
        let tile = contour_tile(&hill_mosaic(), 1, (6, 6), &[50.0, 200.0]);
        let layer = mvt::tests::decode(&tile);
        assert!(!layer.features.is_empty());
        for (_, props, lines) in &layer.features {
            let radius = (600.0 - props[0].1 as f64) / 10.0 * 128.0;
            // Within a DEM pixel of the edge the missing neighbour is flat.
            let inside = lines
                .iter()
                .flatten()
                .filter(|&&(x, y)| x >= 128 && y >= 128);
            for &(x, y) in inside {
                let distance = ((x - 4096) as f64).hypot((y - 4096) as f64);
                assert!(
                    (distance - radius).abs() < 40.0,
                    "{props:?}: {distance} vs {radius}"
                );
            }
        }
        // Flat ground: nothing to draw.
        let flat = Mosaic::new((0, 0), HashMap::from([((0, 0), dem(8, |_, _| 120.0))])).unwrap();
        assert!(contour_tile(&flat, 0, (0, 0), &[50.0]).is_empty());
    }
}
