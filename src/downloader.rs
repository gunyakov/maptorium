//! A download job (src/downloader.ts): fetches the tiles of a polygon at the
//! chosen zooms into a map's cache, several tiles at a time.
//!
//! A job can be stopped and started again; it goes on with the tiles it has
//! not done yet. Each run reports its counters every second (`stat.job`).

use crate::cached_map::{CachedMaps, TileInCache};
use crate::http_engine::HttpEngine;
use crate::io::Io;
use crate::map::MapHandler;
use crate::proxy::Proxy;
use crate::statistics::Statistics;
use crate::tiles_list::{LatLng, TileXYZ, tile_list_by_polygon};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// When a tile already in the cache is downloaded again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refresh {
    Never,
    Always,
    /// When it was stored before this Unix time.
    Before(i64),
}

impl Refresh {
    fn covers(self, stored: i64) -> bool {
        match self {
            Refresh::Never => false,
            Refresh::Always => true,
            Refresh::Before(time) => stored < time,
        }
    }
}

/// A checked job order: built only from valid input (see routes/job.rs).
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadConfig {
    pub map_id: String,
    pub polygon: Vec<LatLng>,
    pub zooms: Vec<u32>,
    pub random: bool,
    /// Tiles with an image.
    pub tiles: Refresh,
    /// Tiles the source did not have.
    pub empty: Refresh,
    pub network: Option<JobNetwork>,
}

/// The job's own network settings; empty or zero values keep the server's.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JobNetwork {
    pub user_agent: String,
    /// Milliseconds.
    pub timeout: u64,
    /// Milliseconds each thread waits before each download.
    pub delay: u64,
    /// `None`: the server's proxy, if it has one.
    pub proxy: Option<Proxy>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Skip,
    Download,
    Update,
}

/// What to do with a tile, given its size and store time if it is cached.
fn action(cached: Option<(i64, i64)>, tiles: Refresh, empty: Refresh) -> Action {
    match cached {
        None => Action::Download,
        Some((size, stored)) => {
            let refresh = if size > 0 { tiles } else { empty };
            if refresh.covers(stored) {
                Action::Update
            } else {
                Action::Skip
            }
        }
    }
}

/// The job's counters as the UI reads them (`stat.job`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct JobStat {
    pub download: u64,
    pub error: u64,
    pub empty: u64,
    pub size: u64,
    pub skip: u64,
    /// Seconds the job has run.
    pub time: u64,
    pub total: u64,
    /// Tiles still to do.
    pub queue: u64,
}

/// A job's counters, shared by its workers; read as a [`JobStat`].
#[derive(Default)]
pub(crate) struct Counters {
    pub download: AtomicU64,
    pub error: AtomicU64,
    pub empty: AtomicU64,
    pub size: AtomicU64,
    pub skip: AtomicU64,
    pub time: AtomicU64,
    pub total: AtomicU64,
    pub queue: AtomicU64,
}

impl Counters {
    pub fn stat(&self) -> JobStat {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        JobStat {
            download: read(&self.download),
            error: read(&self.error),
            empty: read(&self.empty),
            size: read(&self.size),
            skip: read(&self.skip),
            time: read(&self.time),
            total: read(&self.total),
            queue: read(&self.queue),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RunEnd {
    /// Every tile is done.
    Done,
    Stopped,
}

pub struct Downloader {
    config: DownloadConfig,
    map: Arc<MapHandler>,
    http: HttpEngine,
    delay: Duration,
    threads: usize,
    stat: Arc<Statistics>,
    /// Cached-map views shown to users, updated as tiles are stored.
    cached: Arc<CachedMaps>,
    /// `None` until the first run lists the tiles.
    tiles: Mutex<Option<VecDeque<TileXYZ>>>,
    counters: Counters,
    /// Held by the running run: a new run waits until a stopped one has ended.
    running: tokio::sync::Mutex<()>,
}

impl Downloader {
    pub fn new(
        config: DownloadConfig,
        map: Arc<MapHandler>,
        threads: usize,
        stat: Arc<Statistics>,
        cached: Arc<CachedMaps>,
    ) -> Result<Self, String> {
        let network = config.network.clone().unwrap_or_default();
        let http = match &config.network {
            Some(own) => map
                .http()
                .tuned(&own.user_agent, own.timeout, own.proxy.as_ref())?,
            None => map.http().clone(),
        };
        Ok(Self {
            config,
            map,
            http,
            delay: Duration::from_millis(network.delay),
            threads: threads.max(1),
            stat,
            cached,
            tiles: Mutex::new(None),
            counters: Counters::default(),
            running: tokio::sync::Mutex::new(()),
        })
    }

    pub fn map_id(&self) -> &str {
        &self.config.map_id
    }

    pub fn stat(&self) -> JobStat {
        self.counters.stat()
    }

    /// Downloads until every tile is done or `stop` is cancelled.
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
        let left = self.left();
        Statistics::add(&self.stat.queue, left);
        log::info!(
            "Job {job_id} started for map {}: {left} tiles to do.",
            self.config.map_id
        );
        let mut workers = JoinSet::new();
        for _ in 0..self.threads.min(left as usize) {
            workers.spawn(self.clone().work(stop.clone()));
        }
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.tick().await;
        loop {
            tokio::select! {
                done = workers.join_next() => if done.is_none() { break },
                _ = second.tick() => {
                    self.counters.time.fetch_add(1, Ordering::Relaxed);
                    io.send_job_stat(&job_id, &self.stat()).await;
                }
            }
        }
        io.send_job_stat(&job_id, &self.stat()).await;
        let left = self.left();
        Statistics::sub(&self.stat.queue, left);
        if left == 0 {
            log::info!("Job {job_id} done.");
            RunEnd::Done
        } else {
            log::info!("Job {job_id} stopped with {left} tiles to do.");
            RunEnd::Stopped
        }
    }

    fn left(&self) -> u64 {
        self.tiles
            .lock()
            .expect("tiles lock")
            .as_ref()
            .map_or(0, |tiles| tiles.len() as u64)
    }

    /// Lists the tiles once, on the first run.
    async fn list_tiles(&self) {
        if self.tiles.lock().expect("tiles lock").is_some() {
            return;
        }
        let polygon = self.config.polygon.clone();
        let zooms = self.config.zooms.clone();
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

    fn next_tile(&self) -> Option<TileXYZ> {
        let mut tiles = self.tiles.lock().expect("tiles lock");
        let tiles = tiles.as_mut()?;
        if self.config.random && !tiles.is_empty() {
            tiles.swap_remove_back(fastrand::usize(..tiles.len()))
        } else {
            tiles.pop_front()
        }
    }

    fn put_back(&self, tile: TileXYZ) {
        if let Some(tiles) = self.tiles.lock().expect("tiles lock").as_mut() {
            tiles.push_front(tile);
        }
    }

    async fn work(self: Arc<Self>, stop: CancellationToken) {
        while !stop.is_cancelled() {
            let Some(tile) = self.next_tile() else {
                return;
            };
            if !self.process(tile, &stop).await {
                self.put_back(tile);
                return;
            }
            self.counters.queue.fetch_sub(1, Ordering::Relaxed);
            Statistics::sub(&self.stat.queue, 1);
        }
    }

    /// Does one tile; `false` when stopped before it was done.
    async fn process(&self, tile: TileXYZ, stop: &CancellationToken) -> bool {
        let TileXYZ { z, x, y } = tile;
        let cached = self.map.check_tile(z, x, y, false).await;
        let action = action(
            cached.map(|t| (t.s, t.d)),
            self.config.tiles,
            self.config.empty,
        );
        if action == Action::Skip {
            self.counters.skip.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        if !self.delay.is_zero() {
            tokio::select! {
                _ = stop.cancelled() => return false,
                _ = tokio::time::sleep(self.delay) => {}
            }
        }
        let replace = action == Action::Update;
        let (code, body) = self.map.fetch(&self.http, z, x, y, replace).await;
        let (c, global) = (&self.counters, &self.stat);
        match code {
            200 => {
                c.download.fetch_add(1, Ordering::Relaxed);
                c.size.fetch_add(body.len() as u64, Ordering::Relaxed);
                Statistics::add(&global.download, 1);
                Statistics::add(&global.size, body.len() as u64);
                self.cached
                    .tile_changed(&self.config.map_id, tile, TileInCache::Present)
                    .await;
            }
            404 => {
                c.empty.fetch_add(1, Ordering::Relaxed);
                Statistics::add(&global.empty, 1);
                self.cached
                    .tile_changed(&self.config.map_id, tile, TileInCache::Empty)
                    .await;
            }
            _ => {
                c.error.fetch_add(1, Ordering::Relaxed);
                Statistics::add(&global.error, 1);
            }
        }
        true
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::ServerConfig;
    use crate::db::TileStorage;
    use crate::maps::lua;
    use axum::Router;
    use axum::extract::Path as UrlPath;
    use axum::http::StatusCode;
    use axum::routing::get;
    use std::path::PathBuf;

    #[test]
    fn cached_tiles_are_fetched_again_only_when_asked() {
        let (old, new) = (Some((10, 100)), Some((10, 300)));
        let empty = Some((0, 100));
        let before = Refresh::Before(200);
        assert_eq!(
            action(None, Refresh::Never, Refresh::Never),
            Action::Download
        );
        assert_eq!(action(old, Refresh::Never, Refresh::Always), Action::Skip);
        assert_eq!(action(old, Refresh::Always, Refresh::Never), Action::Update);
        assert_eq!(action(old, before, Refresh::Never), Action::Update);
        assert_eq!(action(new, before, Refresh::Never), Action::Skip);
        assert_eq!(action(empty, Refresh::Always, Refresh::Never), Action::Skip);
        assert_eq!(action(empty, Refresh::Never, before), Action::Update);
    }

    /// A map whose tiles come from a local server: x even → an image, x odd → 404.
    pub struct TestMap {
        pub map: Arc<MapHandler>,
        pub requests: Arc<AtomicU64>,
        dir: PathBuf,
    }

    impl Drop for TestMap {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub async fn test_map() -> TestMap {
        let requests = Arc::new(AtomicU64::new(0));
        let counted = requests.clone();
        let tiles = Router::new().route(
            "/{z}/{x}/{y}",
            get(async move |UrlPath((_, x, _)): UrlPath<(u32, u32, u32)>| {
                counted.fetch_add(1, Ordering::Relaxed);
                if x % 2 == 0 {
                    (StatusCode::OK, b"tile".to_vec())
                } else {
                    (StatusCode::NOT_FOUND, Vec::new())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, tiles).await });

        let dir = std::env::temp_dir().join(format!("maptorium-job-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("t.lua");
        std::fs::write(
            &script,
            format!(
                r#"return {{ id = "t", type = "map", name = "T", content = "image/png",
                    format = "raster", url = "http://{address}/{{z}}/{{x}}/{{y}}" }}"#
            ),
        )
        .unwrap();
        let http = HttpEngine::new(&ServerConfig::default()).unwrap();
        let (info, url) = lua::load_script(&script, &http).unwrap();
        let storage = Arc::new(TileStorage::new(false, Duration::from_secs(30)));
        let map = Arc::new(MapHandler::new(info, url, &dir, storage, http));
        TestMap { map, requests, dir }
    }

    /// The polygon of tiles x 600..=603, y 300 at zoom 10.
    pub fn four_tiles() -> Vec<LatLng> {
        let n = 1024.0;
        let point = |tx: f64, ty: f64| {
            let m = std::f64::consts::PI * (1.0 - 2.0 * ty / n);
            LatLng {
                lat: m.sinh().atan().to_degrees(),
                lng: tx / n * 360.0 - 180.0,
            }
        };
        vec![
            point(600.2, 300.2),
            point(603.8, 300.2),
            point(603.8, 300.8),
            point(600.2, 300.8),
        ]
    }

    /// No user looks at a cached-map view.
    pub fn no_views() -> Arc<CachedMaps> {
        Arc::new(CachedMaps::new(Arc::new(Io::default())))
    }

    pub fn order(tiles: Refresh) -> DownloadConfig {
        DownloadConfig {
            map_id: "t".into(),
            polygon: four_tiles(),
            zooms: vec![10],
            random: false,
            tiles,
            empty: Refresh::Never,
            network: None,
        }
    }

    async fn run(job: &Arc<Downloader>) -> RunEnd {
        let io = Arc::new(Io::default());
        job.clone()
            .run(CancellationToken::new(), io, "j".into())
            .await
    }

    #[tokio::test]
    async fn a_job_caches_its_tiles_and_skips_them_next_time() {
        let t = test_map().await;
        let stat = Arc::new(Statistics::default());
        let job = Arc::new(
            Downloader::new(
                order(Refresh::Never),
                t.map.clone(),
                2,
                stat.clone(),
                no_views(),
            )
            .unwrap(),
        );
        assert_eq!(run(&job).await, RunEnd::Done);
        let got = job.stat();
        assert_eq!(
            (got.total, got.queue, got.download, got.empty),
            (4, 0, 2, 2)
        );
        assert_eq!(got.size, 8);
        assert_eq!(stat.snapshot().queue, 0);
        assert_eq!(stat.snapshot().download, 2);
        assert!(
            t.map
                .check_tile(10, 600, 300, false)
                .await
                .is_some_and(|tile| tile.s == 4)
        );

        let again = Arc::new(
            Downloader::new(order(Refresh::Never), t.map.clone(), 2, stat, no_views()).unwrap(),
        );
        assert_eq!(run(&again).await, RunEnd::Done);
        assert_eq!(again.stat().skip, 4);
        assert_eq!(t.requests.load(Ordering::Relaxed), 4);
    }

    #[tokio::test]
    async fn a_stopped_job_goes_on_where_it_stopped() {
        let t = test_map().await;
        let stat = Arc::new(Statistics::default());
        let mut config = order(Refresh::Never);
        config.network = Some(JobNetwork {
            delay: 60_000,
            ..JobNetwork::default()
        });
        let job =
            Arc::new(Downloader::new(config, t.map.clone(), 1, stat.clone(), no_views()).unwrap());
        let stop = CancellationToken::new();
        let running = tokio::spawn(job.clone().run(
            stop.clone(),
            Arc::new(Io::default()),
            "j".into(),
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(stat.snapshot().queue, 4);
        stop.cancel();
        assert_eq!(running.await.unwrap(), RunEnd::Stopped);
        assert_eq!((job.stat().queue, stat.snapshot().queue), (4, 0));
        assert_eq!(t.requests.load(Ordering::Relaxed), 0);
    }
}
