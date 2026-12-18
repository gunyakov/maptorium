//! The HTTP + Socket.IO server (server.ts) and the state its routes share.

use crate::app_database::AppDatabase;
use crate::cached_map::CachedMaps;
use crate::config::{Paths, ServerConfig, UserConfigStore};
use crate::db::TileStorage;
use crate::gps::Gps;
use crate::http_engine::HttpEngine;
use crate::io::Io;
use crate::job_manager::JobManager;
use crate::maps::Maps;
use crate::poi::PoiHandler;
use crate::proxy::{ProxyError, ProxySettings};
use crate::statistics::Statistics;
use crate::user_styles::UserStylesHandler;
use crate::users::UsersHandler;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub struct Server {
    pub paths: Paths,
    pub user_config: UserConfigStore,
    pub stat: Arc<Statistics>,
    pub io: Arc<Io>,
    pub poi: Arc<PoiHandler>,
    pub gps: Gps,
    pub user_styles: UserStylesHandler,
    pub users: Arc<UsersHandler>,
    pub jobs: Arc<JobManager>,
    pub cached: Arc<CachedMaps>,
    /// Tiles a download job fetches at the same time.
    pub job_threads: usize,
    maps: RwLock<Arc<Maps>>,
    tile_storage: Arc<TileStorage>,
    http: HttpEngine,
    /// server.json as it is on disk.
    config: Mutex<ServerConfig>,
}

/// Why the server's proxy was not changed.
#[derive(Debug, PartialEq)]
pub enum SetProxyError {
    Invalid(ProxyError),
    Save(String),
}

impl Server {
    pub fn new(
        paths: Paths,
        config: &ServerConfig,
        user_config: UserConfigStore,
    ) -> Result<Self, String> {
        let open_time = Duration::from_secs(config.db.open_time);
        let app_db = Arc::new(AppDatabase::open(&paths.data)?);
        let io = Arc::new(Io::default());
        let poi = Arc::new(PoiHandler::new(app_db.clone(), io.clone()));
        Ok(Self {
            paths,
            user_config,
            stat: Arc::default(),
            gps: Gps::new(poi.clone(), io.clone()),
            user_styles: UserStylesHandler::new(app_db.clone()),
            users: Arc::new(UsersHandler::new(app_db)),
            jobs: Arc::new(JobManager::new(io.clone())),
            cached: Arc::new(CachedMaps::new(io.clone())),
            job_threads: config.service.threads,
            io,
            poi,
            maps: RwLock::new(Arc::new(Maps::default())),
            tile_storage: Arc::new(TileStorage::new(config.db.read_only, open_time)),
            http: HttpEngine::new(config)?,
            config: Mutex::new(config.clone()),
        })
    }

    pub fn maps(&self) -> Arc<Maps> {
        self.maps.read().expect("maps lock").clone()
    }

    /// Applies the user config at start (prepareConfig): maps, then GPS.
    /// Needs the tokio runtime: GPS may start its service.
    pub fn prepare(&self) {
        self.reload_maps();
        self.gps.apply_user_config(&self.user_config.user_config());
    }

    pub fn proxy_settings(&self) -> ProxySettings {
        self.config
            .lock()
            .expect("config lock")
            .network
            .proxy
            .clone()
    }

    /// Checks the settings, saves them in server.json, then sends every
    /// request through them; jobs with an own proxy keep theirs.
    pub fn set_proxy(&self, settings: ProxySettings) -> Result<(), SetProxyError> {
        let proxy = settings.proxy().map_err(SetProxyError::Invalid)?;
        let tor = settings.tor();
        let mut config = self.config.lock().expect("config lock");
        let mut next = config.clone();
        next.network.proxy = settings;
        crate::config::write_json(&Paths::server_config(&self.paths.data), &next)
            .map_err(SetProxyError::Save)?;
        *config = next;
        self.http.set_proxy(proxy, tor).map_err(SetProxyError::Save)
    }

    /// Reads the maps folder again; requests in progress finish with the old maps.
    pub fn reload_maps(&self) {
        let maps = Maps::load(
            &self.paths.script_dirs(),
            &self.paths.style_dirs(),
            &self.paths.storage,
            &self.tile_storage,
            &self.http,
        );
        maps.apply_user_config(&self.user_config.user_config());
        *self.maps.write().expect("maps lock") = Arc::new(maps);
    }
}

/// Takes the port; a busy one is an error before anything is shown as started.
pub async fn listen(bind: SocketAddr) -> Result<tokio::net::TcpListener, String> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| format!("cannot listen on {bind}: {e}"))?;
    log::info!("User UI -> http://{}", ui_address(bind));
    Ok(listener)
}

/// Serves until `shutdown` is cancelled.
pub async fn start(
    listener: tokio::net::TcpListener,
    server: Arc<Server>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let io = crate::io::layer(server.clone(), shutdown.clone());
    axum::serve(listener, crate::routes::router(server).layer(io))
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await
        .map_err(|e| e.to_string())
}

/// Where a browser on this computer reaches the server.
pub fn ui_address(bind: SocketAddr) -> String {
    if bind.ip().is_unspecified() {
        format!("127.0.0.1:{}", bind.port())
    } else {
        bind.to_string()
    }
}
