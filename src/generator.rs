//! A generate job (src/generator.ts): draws the tiles of lower zooms from the
//! tiles already cached at a higher one, so a map downloaded at zoom 14 can
//! be looked at from zoom 10 without downloading zooms 10–13.
//!
//! The highest zoom is made first, so with `previous_zoom` each zoom is drawn
//! from the one just made. A job can be stopped and started again; it goes on
//! with the tiles it has not done. It reports `stat.job` like a download job:
//! `download` counts the tiles made, `empty` those with nothing to draw.

use crate::cached_map::{CachedMaps, TileInCache};
use crate::downloader::{Counters, JobStat, RunEnd};
use crate::io::Io;
use crate::map::MapHandler;
use crate::tiles_list::{LatLng, TileXYZ, tile_list_by_polygon};
use image::imageops::{self, FilterType};
use image::{ImageFormat, RgbaImage};
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// A checked generate order: built only from valid input (see routes/job.rs).
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateConfig {
    pub map_id: String,
    pub polygon: Vec<LatLng>,
    /// Zooms to make, each below `from_zoom`.
    pub zooms: Vec<u32>,
    /// The zoom the cached tiles are taken from.
    pub from_zoom: u32,
    /// Draw tiles that are cached already again.
    pub update_tiles: bool,
    /// Make a tile only when every tile it is drawn from is cached.
    pub complete_tiles: bool,
    /// Draw each zoom from the zoom just above it, not from `from_zoom`.
    pub previous_zoom: bool,
}

impl GenerateConfig {
    /// The zoom a tile of `zoom` is drawn from.
    fn source_zoom(&self, zoom: u32) -> u32 {
        if self.previous_zoom {
            zoom + 1
        } else {
            self.from_zoom
        }
    }
}

pub struct Generator {
    config: GenerateConfig,
    map: Arc<MapHandler>,
    cached: Arc<CachedMaps>,
    /// `None` until the first run lists the tiles.
    tiles: Mutex<Option<VecDeque<TileXYZ>>>,
    counters: Counters,
    /// Held by the running run: a new run waits until a stopped one has ended.
    running: tokio::sync::Mutex<()>,
}

impl Generator {
    pub fn new(config: GenerateConfig, map: Arc<MapHandler>, cached: Arc<CachedMaps>) -> Self {
        Self {
            config,
            map,
            cached,
            tiles: Mutex::new(None),
            counters: Counters::default(),
            running: tokio::sync::Mutex::new(()),
        }
    }

    pub fn map_id(&self) -> &str {
        &self.config.map_id
    }

    pub fn stat(&self) -> JobStat {
        self.counters.stat()
    }

    /// Makes tiles until every tile is done or `stop` is cancelled.
    pub async fn run(
        self: Arc<Self>,
        stop: CancellationToken,
        io: Arc<Io>,
        job_id: String,
    ) -> RunEnd {
        let _running = self.running.lock().await;
        if stop.is_cancelled() {
            return RunEnd::Stopped;
        }
        self.list_tiles().await;
        log::info!(
            "Generate job {job_id} started for map {}: {} tiles to do.",
            self.config.map_id,
            self.left()
        );
        let work = self.clone().work(stop);
        tokio::pin!(work);
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.tick().await;
        loop {
            tokio::select! {
                () = &mut work => break,
                _ = second.tick() => {
                    self.counters.time.fetch_add(1, Ordering::Relaxed);
                    io.send_job_stat(&job_id, &self.stat()).await;
                }
            }
        }
        io.send_job_stat(&job_id, &self.stat()).await;
        match self.left() {
            0 => {
                log::info!("Generate job {job_id} done.");
                RunEnd::Done
            }
            left => {
                log::info!("Generate job {job_id} stopped with {left} tiles to do.");
                RunEnd::Stopped
            }
        }
    }

    fn left(&self) -> u64 {
        self.tiles
            .lock()
            .expect("tiles lock")
            .as_ref()
            .map_or(0, |tiles| tiles.len() as u64)
    }

    /// Lists the tiles once, on the first run: the highest zoom first.
    async fn list_tiles(&self) {
        if self.tiles.lock().expect("tiles lock").is_some() {
            return;
        }
        let polygon = self.config.polygon.clone();
        let mut zooms = self.config.zooms.clone();
        zooms.sort_unstable_by(|a, b| b.cmp(a));
        let tile_size = self.map.info().tile_size;
        let listed = tokio::task::spawn_blocking(move || {
            zooms
                .iter()
                .flat_map(|zoom| tile_list_by_polygon(&polygon, *zoom, tile_size))
                .collect::<VecDeque<_>>()
        })
        .await
        .unwrap_or_else(|e| {
            log::warn!("tile list for map {}: {e}", self.config.map_id);
            VecDeque::new()
        });
        let total = listed.len() as u64;
        self.counters.total.store(total, Ordering::Relaxed);
        self.counters.queue.store(total, Ordering::Relaxed);
        *self.tiles.lock().expect("tiles lock") = Some(listed);
    }

    async fn work(self: Arc<Self>, stop: CancellationToken) {
        while !stop.is_cancelled() {
            let next = self
                .tiles
                .lock()
                .expect("tiles lock")
                .as_mut()
                .and_then(VecDeque::pop_front);
            let Some(tile) = next else {
                return;
            };
            self.process(tile).await;
            self.counters.queue.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Makes one tile, unless it is cached and must not be drawn again.
    async fn process(&self, tile: TileXYZ) {
        let c = &self.counters;
        if !self.config.update_tiles {
            let cached = self.map.check_tile(tile.z, tile.x, tile.y, false).await;
            if cached.is_some_and(|found| found.s > 0) {
                c.skip.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
        let map = self.map.clone();
        let source = self.config.source_zoom(tile.z);
        let complete = self.config.complete_tiles;
        let made = tokio::task::spawn_blocking(move || make_tile(&map, tile, source, complete))
            .await
            .map_err(|e| e.to_string())
            .and_then(|made| made);
        match made {
            Ok(Some(bytes)) => {
                let size = bytes.len() as u64;
                if !self.map.rewrite(tile.z, tile.x, tile.y, bytes).await {
                    c.error.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                c.download.fetch_add(1, Ordering::Relaxed);
                c.size.fetch_add(size, Ordering::Relaxed);
                self.cached
                    .tile_changed(&self.config.map_id, tile, TileInCache::Present)
                    .await;
            }
            Ok(None) => {
                c.empty.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                log::warn!("generate {}: {e}", self.config.map_id);
                c.error.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// The tile drawn and encoded the way the map's tiles are; `None` when there
/// is nothing to draw it from.
fn make_tile(
    map: &MapHandler,
    tile: TileXYZ,
    source: u32,
    complete: bool,
) -> Result<Option<Vec<u8>>, String> {
    let read = |x, y| {
        map.check_tile_blocking(source, x, y, true)
            .map(|found| found.and_then(|t| t.b).filter(|bytes| !bytes.is_empty()))
    };
    let Some(drawn) = draw(tile, source, map.info().tile_size, complete, read)? else {
        return Ok(None);
    };
    encode(drawn, &map.info().content).map(Some)
}

/// Draws `tile` from the tiles of `source` zoom that `read` gives, each
/// shrunk into its place. `None` when none could be drawn, or when
/// `complete` and one is missing.
fn draw(
    tile: TileXYZ,
    source: u32,
    tile_size: u32,
    complete: bool,
    mut read: impl FnMut(u32, u32) -> Result<Option<Vec<u8>>, String>,
) -> Result<Option<RgbaImage>, String> {
    let parts = 1u32 << (source - tile.z);
    let part = tile_size / parts;
    let mut canvas = RgbaImage::new(tile_size, tile_size);
    let mut drawn = false;
    for dy in 0..parts {
        for dx in 0..parts {
            let bytes = read(tile.x * parts + dx, tile.y * parts + dy)?;
            let image = bytes.and_then(|bytes| match image::load_from_memory(&bytes) {
                Ok(image) => Some(image),
                Err(e) => {
                    log::warn!("generate: a tile at zoom {source} is not an image: {e}");
                    None
                }
            });
            let Some(image) = image else {
                if complete {
                    return Ok(None);
                }
                continue;
            };
            let small = image
                .resize_exact(part, part, FilterType::Triangle)
                .to_rgba8();
            let (left, top) = (i64::from(dx * part), i64::from(dy * part));
            imageops::overlay(&mut canvas, &small, left, top);
            drawn = true;
        }
    }
    Ok(drawn.then_some(canvas))
}

/// JPEG for maps served as JPEG (on white, as JPEG has no transparency),
/// WebP for WebP maps, PNG otherwise.
fn encode(image: RgbaImage, content: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    let content = content.to_ascii_lowercase();
    let written = if content.contains("jpeg") || content.contains("jpg") {
        on_white(&image).write_to(&mut bytes, ImageFormat::Jpeg)
    } else if content.contains("webp") {
        image.write_to(&mut bytes, ImageFormat::WebP)
    } else {
        image.write_to(&mut bytes, ImageFormat::Png)
    };
    written.map_err(|e| e.to_string())?;
    Ok(bytes.into_inner())
}

fn on_white(image: &RgbaImage) -> image::RgbImage {
    image::RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let blend = |c: u8| {
            let (c, a) = (u16::from(c), u16::from(a));
            ((c * a + 255 * (255 - a)) / 255) as u8
        };
        image::Rgb([blend(r), blend(g), blend(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::tests::{no_views, test_map};
    use image::Rgba;

    fn png(colour: [u8; 4]) -> Vec<u8> {
        let image = RgbaImage::from_pixel(256, 256, Rgba(colour));
        encode(image, "image/png").unwrap()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn four_tiles_make_one_of_the_zoom_below() {
        let tile = TileXYZ {
            z: 9,
            x: 300,
            y: 150,
        };
        // Red on the left half, blue on the right.
        let read = |x: u32, _| Ok(Some(png(if x == 600 { RED } else { BLUE })));
        let drawn = draw(tile, 10, 256, true, read).unwrap().unwrap();
        assert_eq!(drawn.get_pixel(10, 10).0, RED);
        assert_eq!(drawn.get_pixel(10, 200).0, RED);
        assert_eq!(drawn.get_pixel(200, 10).0, BLUE);
        assert_eq!(drawn.get_pixel(200, 200).0, BLUE);
    }

    #[test]
    fn missing_tiles_leave_a_gap_or_stop_a_complete_tile() {
        let tile = TileXYZ {
            z: 9,
            x: 300,
            y: 150,
        };
        let only_top_left = |x: u32, y: u32| Ok((x == 600 && y == 300).then(|| png(RED)));
        let drawn = draw(tile, 10, 256, false, only_top_left).unwrap().unwrap();
        assert_eq!(drawn.get_pixel(10, 10).0, RED);
        assert_eq!(drawn.get_pixel(200, 200).0, [0, 0, 0, 0]);
        assert_eq!(draw(tile, 10, 256, true, only_top_left).unwrap(), None);
        let nothing = |_, _| Ok(None);
        assert_eq!(draw(tile, 10, 256, false, nothing).unwrap(), None);
        let not_an_image = |_, _| Ok(Some(b"tile".to_vec()));
        assert_eq!(draw(tile, 10, 256, false, not_an_image).unwrap(), None);
    }

    #[test]
    fn tiles_two_zooms_up_take_a_quarter_of_a_quarter() {
        let tile = TileXYZ {
            z: 8,
            x: 150,
            y: 75,
        };
        let corner = |x: u32, y: u32| Ok(Some(png(if (x, y) == (603, 303) { RED } else { BLUE })));
        let drawn = draw(tile, 10, 256, true, corner).unwrap().unwrap();
        assert_eq!(drawn.get_pixel(255, 255).0, RED);
        assert_eq!(drawn.get_pixel(191, 191).0, BLUE);
    }

    #[test]
    fn jpeg_maps_get_jpeg_tiles_on_white() {
        let clear = RgbaImage::new(4, 4);
        let jpeg = encode(clear.clone(), "image/jpeg").unwrap();
        assert_eq!(image::guess_format(&jpeg).unwrap(), ImageFormat::Jpeg);
        let back = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert!(back.get_pixel(1, 1).0.iter().all(|c| *c > 250));
        let png = encode(clear, "image/png").unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);
    }

    fn config(previous_zoom: bool, update_tiles: bool) -> GenerateConfig {
        GenerateConfig {
            map_id: "t".into(),
            polygon: crate::downloader::tests::four_tiles(),
            zooms: vec![8, 9],
            from_zoom: 10,
            update_tiles,
            complete_tiles: false,
            previous_zoom,
        }
    }

    async fn run(job: &Arc<Generator>) -> RunEnd {
        let io = Arc::new(Io::default());
        job.clone()
            .run(CancellationToken::new(), io, "g".into())
            .await
    }

    #[tokio::test]
    async fn a_job_makes_the_lower_zooms_from_the_cache() {
        let t = test_map().await;
        // Zoom 10, x 600..=603, y 300: red, nothing, blue, nothing.
        assert!(t.map.save(10, 600, 300, png(RED)).await);
        assert!(t.map.save(10, 602, 300, png(BLUE)).await);
        for previous_zoom in [true, false] {
            let job = Arc::new(Generator::new(
                config(previous_zoom, true),
                t.map.clone(),
                no_views(),
            ));
            assert_eq!(run(&job).await, RunEnd::Done);
            let stat = job.stat();
            // Zoom 9: tiles 300 and 301; zoom 8: tile 150.
            assert_eq!((stat.total, stat.download, stat.queue), (3, 3, 0));
            let left = t.map.check_tile(9, 300, 150, true).await.unwrap();
            let left = image::load_from_memory(&left.b.unwrap())
                .unwrap()
                .to_rgba8();
            assert_eq!(left.get_pixel(10, 10).0, RED);
            let up = t.map.check_tile(8, 150, 75, true).await.unwrap();
            let up = image::load_from_memory(&up.b.unwrap()).unwrap().to_rgba8();
            assert_eq!(up.get_pixel(5, 5).0, RED);
            assert_eq!(up.get_pixel(130, 5).0, BLUE);
            assert_eq!(up.get_pixel(69, 5).0, [0, 0, 0, 0]);
        }

        // Tiles made already are kept unless asked to draw them again.
        let job = Arc::new(Generator::new(
            config(true, false),
            t.map.clone(),
            no_views(),
        ));
        assert_eq!(run(&job).await, RunEnd::Done);
        assert_eq!((job.stat().skip, job.stat().download), (3, 0));
    }
}
