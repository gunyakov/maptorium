//! Cached-map view (helpers/cachedMaps.ts): which tiles of a polygon a map
//! has in its cache, at one zoom, drawn over the map in the UI.
//!
//! Each user has at most one view; a new request cancels the user's previous
//! check. Results go only to that user's browser tabs (Socket.IO room per
//! user), and while a download job runs, its tiles update the view live.

use crate::io::Io;
use crate::map::MapHandler;
use crate::tiles_list::{LatLng, TileXYZ, tile_list_by_polygon, tiles_in_bounds};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// More cells than this the browser cannot draw in a usable time.
pub const MAX_TILES: usize = 200_000;
/// Progress goes to the UI this often while checking.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TileInCache {
    Missing,
    Present,
    Empty,
}

/// `{ x: { y: state } }`, as the UI reads it.
pub type CachedTiles = BTreeMap<u32, BTreeMap<u32, TileInCache>>;

struct View {
    map_id: String,
    zoom: u32,
    tiles: HashSet<(u32, u32)>,
    stop: CancellationToken,
}

pub struct CachedMaps {
    io: Arc<Io>,
    /// By user ID.
    views: Mutex<HashMap<i64, View>>,
}

impl CachedMaps {
    pub fn new(io: Arc<Io>) -> Self {
        Self {
            io,
            views: Mutex::new(HashMap::new()),
        }
    }

    /// Starts checking the polygon's tiles for the user, replacing the user's
    /// previous view. The answer comes over Socket.IO; `Err` is a message key.
    pub async fn build(
        self: &Arc<Self>,
        user_id: i64,
        map: Arc<MapHandler>,
        polygon: Vec<LatLng>,
        zoom: u32,
    ) -> Result<(), &'static str> {
        let tile_size = map.info().tile_size;
        if tiles_in_bounds(&polygon, zoom, tile_size) > (MAX_TILES as u64) * 16 {
            return Err("request.map.cached.too_many_tiles");
        }
        let tiles =
            tokio::task::spawn_blocking(move || tile_list_by_polygon(&polygon, zoom, tile_size))
                .await
                .map_err(|_| "request.map.cached.polygon_invalid")?;
        if tiles.len() > MAX_TILES {
            return Err("request.map.cached.too_many_tiles");
        }
        let stop = CancellationToken::new();
        let view = View {
            map_id: map.info().id.clone(),
            zoom,
            tiles: tiles.iter().map(|t| (t.x, t.y)).collect(),
            stop: stop.clone(),
        };
        if let Some(old) = self.lock().insert(user_id, view) {
            old.stop.cancel();
        }
        tokio::spawn(self.clone().send_view(user_id, map, zoom, tiles, stop));
        Ok(())
    }

    /// A job stored a tile: views showing it change that cell.
    pub async fn tile_changed(&self, map_id: &str, tile: TileXYZ, state: TileInCache) {
        let users: Vec<i64> = self
            .lock()
            .iter()
            .filter(|(_, view)| view.shows(map_id, tile))
            .map(|(user_id, _)| *user_id)
            .collect();
        let cell = json!({ "x": tile.x, "y": tile.y, "state": state });
        for user_id in users {
            self.io
                .emit_to_user(user_id, "cachedtile.tile", &cell)
                .await;
        }
    }

    async fn send_view(
        self: Arc<Self>,
        user_id: i64,
        map: Arc<MapHandler>,
        zoom: u32,
        tiles: Vec<TileXYZ>,
        stop: CancellationToken,
    ) {
        let total = tiles.len();
        let done = Arc::new(AtomicUsize::new(0));
        let progress = |n: usize| json!({ "tiles": n, "total": total });
        self.io
            .emit_to_user(user_id, "cachedtile.progress", &progress(0))
            .await;
        let checking = {
            let (map, done, stop) = (map.clone(), done.clone(), stop.clone());
            tokio::task::spawn_blocking(move || check(&map, &tiles, &done, &stop))
        };
        tokio::pin!(checking);
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        let checked = loop {
            tokio::select! {
                checked = &mut checking => break checked.ok().flatten(),
                _ = tick.tick() => {
                    let n = done.load(Ordering::Relaxed);
                    self.io.emit_to_user(user_id, "cachedtile.progress", &progress(n)).await;
                }
            }
        };
        let Some(cells) = checked else {
            return;
        };
        self.io
            .emit_to_user(user_id, "cachedtile.progress", &progress(total))
            .await;
        let view = json!({
            "map": map.info().id,
            "zoom": zoom,
            "tileSize": map.info().tile_size,
            "tiles": cells,
        });
        self.io.emit_to_user(user_id, "cachedtile.map", &view).await;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, View>> {
        self.views.lock().expect("cached map views lock")
    }
}

impl View {
    fn shows(&self, map_id: &str, tile: TileXYZ) -> bool {
        self.map_id == map_id && self.zoom == tile.z && self.tiles.contains(&(tile.x, tile.y))
    }
}

/// Looks every tile up in the cache; `None` when stopped first. Runs off the
/// async threads; `done` counts the tiles checked so far.
fn check(
    map: &MapHandler,
    tiles: &[TileXYZ],
    done: &AtomicUsize,
    stop: &CancellationToken,
) -> Option<CachedTiles> {
    let mut cells = CachedTiles::new();
    for (n, tile) in tiles.iter().enumerate() {
        if stop.is_cancelled() {
            return None;
        }
        let state = match map.check_tile_blocking(tile.z, tile.x, tile.y, false) {
            Ok(Some(found)) if found.s > 0 => TileInCache::Present,
            Ok(Some(_)) => TileInCache::Empty,
            Ok(None) => TileInCache::Missing,
            Err(e) => {
                log::warn!("cached map: {e}");
                TileInCache::Missing
            }
        };
        cells.entry(tile.x).or_default().insert(tile.y, state);
        done.store(n + 1, Ordering::Relaxed);
    }
    Some(cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::tests::{order, test_map};
    use crate::downloader::{Downloader, Refresh};
    use crate::statistics::Statistics;

    #[tokio::test]
    async fn the_check_tells_cached_empty_and_missing_tiles_apart() {
        let t = test_map().await;
        let io = Arc::new(Io::default());
        let cached = Arc::new(CachedMaps::new(io.clone()));
        let stat = Arc::new(Statistics::default());
        let job = Downloader::new(order(Refresh::Never), t.map.clone(), 2, stat, cached).unwrap();
        // The job caches x 600..=603 at zoom 10; the check also covers 604.
        Arc::new(job)
            .run(CancellationToken::new(), io, "j".into())
            .await;
        let tiles: Vec<TileXYZ> = (600..=604).map(|x| TileXYZ { z: 10, x, y: 300 }).collect();
        let (map, done, stop) = (t.map.clone(), AtomicUsize::new(0), CancellationToken::new());
        let cells = tokio::task::spawn_blocking(move || check(&map, &tiles, &done, &stop))
            .await
            .unwrap()
            .unwrap();
        let row: Vec<_> = (600..=604).map(|x| cells[&x][&300]).collect();
        use TileInCache::*;
        assert_eq!(row, [Present, Empty, Present, Empty, Missing]);

        let (map, done, stop) = (t.map.clone(), AtomicUsize::new(0), CancellationToken::new());
        stop.cancel();
        let tiles = [TileXYZ {
            z: 10,
            x: 600,
            y: 300,
        }];
        assert_eq!(check(&map, &tiles, &done, &stop), None);
    }

    #[test]
    fn a_view_shows_only_its_own_tiles() {
        let view = View {
            map_id: "t".into(),
            zoom: 10,
            tiles: HashSet::from([(600, 300)]),
            stop: CancellationToken::new(),
        };
        assert!(view.shows(
            "t",
            TileXYZ {
                z: 10,
                x: 600,
                y: 300
            }
        ));
        assert!(!view.shows(
            "t",
            TileXYZ {
                z: 11,
                x: 600,
                y: 300
            }
        ));
        assert!(!view.shows(
            "t",
            TileXYZ {
                z: 10,
                x: 601,
                y: 300
            }
        ));
        assert!(!view.shows(
            "other",
            TileXYZ {
                z: 10,
                x: 600,
                y: 300
            }
        ));
    }
}
