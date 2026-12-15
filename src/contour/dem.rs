//! Elevation tiles (DEM): decoding, and heights between pixel centres across
//! a block of neighbouring tiles.

use std::collections::HashMap;

/// How a DEM tile packs a height into a pixel's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemEncoding {
    /// Mapzen/AWS terrain tiles: `R * 256 + G + B / 256 - 32768`.
    Terrarium,
    /// Mapbox Terrain-RGB: `-10000 + (R * 65536 + G * 256 + B) / 10`.
    Mapbox,
}

impl DemEncoding {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "terrarium" => Some(Self::Terrarium),
            "mapbox" => Some(Self::Mapbox),
            _ => None,
        }
    }

    fn height(self, [r, g, b]: [u8; 3]) -> f32 {
        let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
        match self {
            Self::Terrarium => r * 256.0 + g + b / 256.0 - 32768.0,
            Self::Mapbox => -10000.0 + (r * 65536.0 + g * 256.0 + b) * 0.1,
        }
    }
}

/// One decoded square DEM tile: heights in metres, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Dem {
    pub size: usize,
    pub heights: Vec<f32>,
}

impl Dem {
    /// A PNG or WebP tile; refuses one that is not square.
    pub fn decode(bytes: &[u8], encoding: DemEncoding) -> Result<Self, String> {
        let image = image::load_from_memory(bytes)
            .map_err(|e| format!("DEM tile: {e}"))?
            .to_rgb8();
        let (width, height) = image.dimensions();
        if width != height || width == 0 {
            return Err(format!("DEM tile is {width}x{height}, not square"));
        }
        let heights = image.pixels().map(|p| encoding.height(p.0)).collect();
        Ok(Self {
            size: width as usize,
            heights,
        })
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.heights[y * self.size + x]
    }
}

/// DEM tiles of one zoom around a centre tile. Heights are read in that
/// zoom's global pixel space; where a neighbour is missing, the centre tile's
/// nearest edge stands in, so no false contour runs along the gap.
pub struct Mosaic {
    centre: (i64, i64),
    size: usize,
    tiles: HashMap<(i64, i64), Dem>,
}

impl Mosaic {
    /// `tiles` holds the centre tile and any neighbours found, all one size.
    pub fn new(centre: (i64, i64), tiles: HashMap<(i64, i64), Dem>) -> Option<Self> {
        let size = tiles.get(&centre)?.size;
        let tiles = tiles
            .into_iter()
            .filter(|(_, dem)| dem.size == size)
            .collect();
        Some(Self {
            centre,
            size,
            tiles,
        })
    }

    pub fn tile_size(&self) -> usize {
        self.size
    }

    /// The height of a pixel by its global pixel column and row.
    fn pixel(&self, px: i64, py: i64) -> f32 {
        let n = self.size as i64;
        let tile = (px.div_euclid(n), py.div_euclid(n));
        if let Some(dem) = self.tiles.get(&tile) {
            return dem.at(px.rem_euclid(n) as usize, py.rem_euclid(n) as usize);
        }
        let (cx, cy) = (self.centre.0 * n, self.centre.1 * n);
        let centre = &self.tiles[&self.centre];
        let x = px.clamp(cx, cx + n - 1) - cx;
        let y = py.clamp(cy, cy + n - 1) - cy;
        centre.at(x as usize, y as usize)
    }

    /// The height at a point in global pixel space (pixel centres at `.5`),
    /// interpolated between the four nearest pixel centres.
    pub fn height(&self, gx: f64, gy: f64) -> f64 {
        let (fx, fy) = (gx - 0.5, gy - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let h = |x: i64, y: i64| f64::from(self.pixel(x, y));
        let top = h(x0, y0) * (1.0 - tx) + h(x0 + 1, y0) * tx;
        let bottom = h(x0, y0 + 1) * (1.0 - tx) + h(x0 + 1, y0 + 1) * tx;
        top * (1.0 - ty) + bottom * ty
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tile whose height is `f(x, y)` at pixel (x, y).
    pub(crate) fn dem(size: usize, f: impl Fn(usize, usize) -> f32) -> Dem {
        let heights = (0..size * size).map(|i| f(i % size, i / size)).collect();
        Dem { size, heights }
    }

    /// A terrarium PNG of `dem`, the way a DEM server sends one.
    pub(crate) fn terrarium_png(dem: &Dem) -> Vec<u8> {
        let size = dem.size as u32;
        let image = image::RgbImage::from_fn(size, size, |x, y| {
            let h = f64::from(dem.at(x as usize, y as usize)) + 32768.0;
            let r = (h / 256.0).floor();
            let g = (h - r * 256.0).floor();
            let b = ((h - r * 256.0 - g) * 256.0).round();
            image::Rgb([r as u8, g as u8, b as u8])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn heights_are_decoded_from_the_colours() {
        assert_eq!(DemEncoding::Terrarium.height([128, 0, 0]), 0.0);
        assert_eq!(DemEncoding::Terrarium.height([130, 88, 128]), 600.5);
        assert_eq!(DemEncoding::Mapbox.height([1, 134, 160]), 0.0);
        let tile = dem(4, |x, y| (x * 10 + y) as f32 - 5.0);
        let decoded = Dem::decode(&terrarium_png(&tile), DemEncoding::Terrarium).unwrap();
        assert_eq!(decoded, tile);
        assert!(Dem::decode(b"not an image", DemEncoding::Terrarium).is_err());
    }

    #[test]
    fn heights_between_pixel_centres_and_across_tiles() {
        // Height grows by 1 per pixel to the east, across the tile border.
        let mut tiles = HashMap::new();
        tiles.insert((5, 5), dem(4, |x, _| (20 + x) as f32));
        tiles.insert((6, 5), dem(4, |x, _| (24 + x) as f32));
        let mosaic = Mosaic::new((5, 5), tiles).unwrap();
        // Pixel 20 of the row is the centre tile's first column: centre at 20.5.
        assert_eq!(mosaic.height(20.5, 21.5), 20.0);
        assert_eq!(mosaic.height(21.0, 21.5), 20.5);
        // The border between the tiles: halfway between 23 and 24.
        assert_eq!(mosaic.height(24.0, 21.5), 23.5);
        // No tile to the west: the centre's edge stands in, flat.
        assert_eq!(mosaic.height(18.0, 21.5), 20.0);
    }
}
