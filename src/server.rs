//! The HTTP + Socket.IO server (server.ts) and the state its routes share.

use crate::config::{Paths, ServerConfig, UserConfigStore};
use crate::db::TileStorage;
use crate::http_engine::HttpEngine;
use crate::maps::Maps;
use crate::statistics::Statistics;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub struct Server {
    pub paths: Paths,
    pub user_config: UserConfigStore,
    pub stat: Statistics,
    maps: RwLock<Arc<Maps>>,
    tile_storage: Arc<TileStorage>,
    http: HttpEngine,
}

impl Server {
    pub fn new(
        paths: Paths,
        config: &ServerConfig,
        user_config: UserConfigStore,
    ) -> Result<Self, String> {
        let open_time = Duration::from_secs(config.db.open_time);
        Ok(Self {
            paths,
            user_config,
            stat: Statistics::default(),
            maps: RwLock::new(Arc::new(Maps::default())),
            tile_storage: Arc::new(TileStorage::new(config.db.read_only, open_time)),
            http: HttpEngine::new(config)?,
        })
    }

    pub fn maps(&self) -> Arc<Maps> {
        self.maps.read().expect("maps lock").clone()
    }

    /// Reads the maps folder again; requests in progress finish with the old maps.
    pub fn reload_maps(&self) {
        let maps = Maps::load(
            &self.paths.maps,
            &self.paths.storage,
            &self.tile_storage,
            &self.http,
        );
        maps.apply_user_config(&self.user_config.user_config());
        *self.maps.write().expect("maps lock") = Arc::new(maps);
    }
}

/// Serves until `shutdown` is cancelled.
pub async fn start(
    bind: SocketAddr,
    server: Arc<Server>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| format!("cannot listen on {bind}: {e}"))?;
    log::info!("User UI -> http://{}", ui_address(bind));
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
