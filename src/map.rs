//! General map handler (src/map.ts): one per map script. Knows where the
//! map's tiles are cached, how to download them and with which API key.

use crate::db::{Tile, TileStorage};
use crate::http_engine::HttpEngine;
use crate::maps::lua::{MapInfo, TileSource};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

/// `getInfo()`: what the script declares plus the current key and cache folder.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapInfoView {
    #[serde(flatten)]
    pub info: MapInfo,
    /// Only for maps that need a key: the UI asks for one when it is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub storage_path: PathBuf,
}

pub struct MapHandler {
    info: MapInfo,
    source: TileSource,
    /// The map with the heights, for a contour map; set once all maps are loaded.
    dem: OnceLock<Arc<MapHandler>>,
    storage: RwLock<PathBuf>,
    api_key: RwLock<String>,
    tile_storage: Arc<TileStorage>,
    http: HttpEngine,
}

impl MapHandler {
    /// `storage_root`: the cache root; the map's folder name is added to it.
    pub fn new(
        info: MapInfo,
        source: TileSource,
        storage_root: &Path,
        tile_storage: Arc<TileStorage>,
        http: HttpEngine,
    ) -> Self {
        let storage = storage_root.join(&info.storage);
        Self {
            info,
            source,
            dem: OnceLock::new(),
            storage: RwLock::new(storage),
            api_key: RwLock::new(String::new()),
            tile_storage,
            http,
        }
    }

    pub fn info(&self) -> &MapInfo {
        &self.info
    }

    pub fn get_info(&self) -> MapInfoView {
        MapInfoView {
            info: self.info.clone(),
            api_key: self
                .info
                .needs_key
                .then(|| self.api_key.read().expect("api key lock").clone()),
            storage_path: self.get_path(),
        }
    }

    pub fn set_path(&self, storage_path: &Path) -> bool {
        if storage_path.as_os_str().is_empty() {
            return false;
        }
        *self.storage.write().expect("storage lock") = storage_path.to_path_buf();
        true
    }

    pub fn get_path(&self) -> PathBuf {
        self.storage.read().expect("storage lock").clone()
    }

    /// Set API key for maps that require one (MapBox, Maptorium).
    /// The client tile requests use unless a job brings its own.
    pub fn http(&self) -> &HttpEngine {
        &self.http
    }

    pub fn set_api_key(&self, api_key: &str) {
        if !api_key.is_empty() {
            *self.api_key.write().expect("api key lock") = api_key.into();
        }
    }

    /// Tile download link.
    pub async fn get_url(&self, z: u32, x: u32, y: u32) -> Result<String, String> {
        let TileSource::Url(url) = &self.source else {
            return Err(format!("{}: tiles are drawn here, no url", self.info.id));
        };
        let key = self.api_key.read().expect("api key lock").clone();
        url.get_url(z, x, y, &key)
            .await
            .map_err(|e| format!("{}: url: {e}", self.info.id))
    }

    /// The DEM map id a contour map draws from.
    pub fn dem_id(&self) -> Option<&str> {
        match &self.source {
            TileSource::Contour(spec) => Some(&spec.dem),
            TileSource::Url(_) => None,
        }
    }

    /// Gives a contour map its DEM map.
    pub fn set_dem(&self, dem: Arc<MapHandler>) {
        let _ = self.dem.set(dem);
    }

    /// Downloads the tile and saves it. A 404 is saved as "no tile here".
    /// Returns the HTTP code (0: no answer) and the tile.
    pub async fn download(&self, z: u32, x: u32, y: u32) -> (u16, Vec<u8>) {
        self.fetch(&self.http, z, x, y, false).await
    }

    /// Like [`Self::download`], but replaces the cached copy.
    pub async fn update(&self, z: u32, x: u32, y: u32) -> (u16, Vec<u8>) {
        self.fetch(&self.http, z, x, y, true).await
    }

    /// Downloads with another HTTP client (a job's own network settings);
    /// `replace`: replace the cached copy.
    pub async fn fetch(
        &self,
        http: &HttpEngine,
        z: u32,
        x: u32,
        y: u32,
        replace: bool,
    ) -> (u16, Vec<u8>) {
        match &self.source {
            TileSource::Contour(spec) => self.draw(spec, http, z, x, y, replace).await,
            TileSource::Url(_) => self.download_url(http, z, x, y, replace).await,
        }
    }

    /// [`Self::fetch`] for a map with a tile address; a drawn map answers 0.
    pub async fn download_url(
        &self,
        http: &HttpEngine,
        z: u32,
        x: u32,
        y: u32,
        replace: bool,
    ) -> (u16, Vec<u8>) {
        let tile_url = match self.get_url(z, x, y).await {
            Ok(url) => url,
            Err(e) => {
                log::warn!("{e}");
                return (0, Vec::new());
            }
        };
        let http = http.get(&tile_url, &self.info.headers).await;
        let blob = match http.code {
            200 => http.response,
            404 => Vec::new(),
            code => {
                log::warn!("{tile_url}: HTTP {code}");
                return (code, Vec::new());
            }
        };
        let saved = if replace {
            self.rewrite(z, x, y, blob.clone()).await
        } else {
            self.save(z, x, y, blob.clone()).await
        };
        if !saved {
            log::warn!("{}: tile {z}/{x}/{y} not saved", self.info.id);
        }
        (http.code, blob)
    }

    /// Draws a contour tile and saves it; empty (nothing to draw) answers 404.
    async fn draw(
        &self,
        spec: &crate::contour::ContourSpec,
        http: &HttpEngine,
        z: u32,
        x: u32,
        y: u32,
        replace: bool,
    ) -> (u16, Vec<u8>) {
        let Some(dem) = self.dem.get() else {
            log::warn!("{}: no DEM map {:?}", self.info.id, spec.dem);
            return (0, Vec::new());
        };
        let blob = match crate::contour::generate(spec, dem, http, z, x, y).await {
            Ok(blob) => blob,
            Err(e) => {
                log::warn!("{}: tile {z}/{x}/{y}: {e}", self.info.id);
                return (0, Vec::new());
            }
        };
        let saved = if replace {
            self.rewrite(z, x, y, blob.clone()).await
        } else {
            self.save(z, x, y, blob.clone()).await
        };
        if !saved {
            log::warn!("{}: tile {z}/{x}/{y} not saved", self.info.id);
        }
        (if blob.is_empty() { 404 } else { 200 }, blob)
    }

    /// The cached tile, with its bytes when `get_full`.
    pub async fn check_tile(&self, z: u32, x: u32, y: u32, get_full: bool) -> Option<Tile> {
        self.with_storage(move |tiles, storage| tiles.get_tile(z, x, y, storage, get_full))
            .await
            .flatten()
    }

    /// [`Self::check_tile`] for code already off the async threads.
    pub fn check_tile_blocking(
        &self,
        z: u32,
        x: u32,
        y: u32,
        get_full: bool,
    ) -> Result<Option<Tile>, String> {
        self.tile_storage
            .get_tile(z, x, y, &self.get_path(), get_full)
    }

    /// Insert tile (also used by map generation).
    pub async fn save(&self, z: u32, x: u32, y: u32, tile: Vec<u8>) -> bool {
        self.with_storage(move |tiles, storage| tiles.insert(z, x, y, storage, &tile, 0))
            .await
            .unwrap_or(false)
    }

    /// Update tile, inserting it when it is not cached yet.
    pub async fn rewrite(&self, z: u32, x: u32, y: u32, tile: Vec<u8>) -> bool {
        self.with_storage(
            move |tiles, storage| match tiles.update(z, x, y, storage, &tile, 0)? {
                true => Ok(true),
                false => tiles.insert(z, x, y, storage, &tile, 0),
            },
        )
        .await
        .unwrap_or(false)
    }

    /// Runs blocking cache work off the async threads; errors are logged.
    async fn with_storage<T: Send + 'static>(
        &self,
        work: impl FnOnce(&TileStorage, &Path) -> Result<T, String> + Send + 'static,
    ) -> Option<T> {
        let tiles = self.tile_storage.clone();
        let storage = self.get_path();
        let done = tokio::task::spawn_blocking(move || work(&tiles, &storage)).await;
        match done.map_err(|e| e.to_string()).and_then(|r| r) {
            Ok(value) => Some(value),
            Err(e) => {
                log::warn!("{}: cache: {e}", self.info.id);
                None
            }
        }
    }
}
