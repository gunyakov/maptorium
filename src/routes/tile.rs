//! Tile requests (routes/tile.ts): from the cache, or downloaded by mode.

use super::Shared;
use crate::enums::DownloadMode;
use crate::server::Server;
use crate::statistics::Statistics;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/", get(by_query))
        .route("/{map}/{z}/{x}/{y}", get(by_path))
}

/// `/tile/:mapID/:z/:x/:y`; `y` may carry an extension (`6.png`).
async fn by_path(
    State(server): Shared,
    Path((map, z, x, y)): Path<(String, u32, u32, String)>,
) -> Response {
    let Ok(y) = y.split('.').next().unwrap_or_default().parse() else {
        return not_found();
    };
    let mode = server.user_config.user_config().mode;
    tile_request_handler(&server, &map, x, y, z, mode).await
}

#[derive(Deserialize)]
struct TileQuery {
    map: String,
    z: u32,
    x: u32,
    y: u32,
    mode: Option<DownloadMode>,
}

/// `/tile?map=&z=&x=&y=&mode=`
async fn by_query(State(server): Shared, Query(q): Query<TileQuery>) -> Response {
    let mode = q.mode.unwrap_or(server.user_config.user_config().mode);
    tile_request_handler(&server, &q.map, q.x, q.y, q.z, mode).await
}

const MAX_ZOOM: u32 = 24;

/// Tile coords exist on the map: `x` and `y` are below `2^z`.
fn in_range(z: u32, x: u32, y: u32) -> bool {
    z <= MAX_ZOOM && x < (1 << z) && y < (1 << z)
}

pub async fn tile_request_handler(
    server: &Server,
    map: &str,
    x: u32,
    y: u32,
    z: u32,
    mode: DownloadMode,
) -> Response {
    if !in_range(z, x, y) {
        log::warn!("Tile request. Tile coords is out of max limit");
        return not_found();
    }
    let Some(map_handler) = server.maps().get_map_handler(map) else {
        log::warn!("Tile request. Map don't set or wrong map handler: {map}");
        return not_found();
    };
    let info = map_handler.info();
    let stat = &server.stat;
    let tile_info = map_handler.check_tile(z, x, y, true).await;
    let tile_in_db = tile_info.is_some();
    // In the cache and no forced update: answer from the cache.
    if mode != DownloadMode::Force
        && let Some(tile) = tile_info
    {
        Statistics::add(&stat.skip, 1);
        return send(tile.b.unwrap_or_default(), &info.content);
    }
    let _queued = stat.queued();
    let (code, tile) = match (mode, tile_in_db) {
        (DownloadMode::Disable, _) => return not_found(),
        (_, false) => map_handler.download(z, x, y).await,
        (_, true) => map_handler.update(z, x, y).await,
    };
    match code {
        200 => {
            Statistics::add(&stat.download, 1);
            Statistics::add(&stat.size, tile.len() as u64);
            send(tile, &info.content)
        }
        404 => {
            Statistics::add(&stat.empty, 1);
            not_found()
        }
        _ => {
            Statistics::add(&stat.error, 1);
            not_found()
        }
    }
}

/// An empty tile is one the source does not have: 404, so the map shows nothing.
/// Packed tiles go out as they are, marked so the browser unpacks them. The
/// bytes decide, not the map's `encoding`: a source may send the same tiles
/// packed or not, and older caches hold them either way.
fn send(tile: Vec<u8>, content: &str) -> Response {
    if tile.is_empty() {
        return not_found();
    }
    let packed = tile.starts_with(&[0x1f, 0x8b]);
    let mut response = ([(header::CONTENT_TYPE, content.to_string())], tile).into_response();
    if packed {
        response
            .headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::testing::{call, call_json, fixture};
    use serde_json::{Value, json};

    #[test]
    fn coords_must_exist_on_the_map() {
        assert!(in_range(0, 0, 0));
        assert!(!in_range(1, 2, 0));
        assert!(!in_range(25, 0, 0));
    }

    #[tokio::test]
    async fn cache_only_mode_serves_cached_tiles_and_404_otherwise() {
        let f = fixture();
        call_json(
            &f.server,
            "POST",
            "/core/mode",
            json!({ "mode": "disable" }),
        )
        .await;
        let (status, _) = call(&f.server, "GET", "/tile/osm/3/5/6.png", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let osm = f.server.maps().get_map_handler("osm").unwrap();
        assert!(osm.save(3, 5, 6, b"png".to_vec()).await);
        let (status, bytes) =
            call(&f.server, "GET", "/tile?map=osm&z=3&x=5&y=6", Value::Null).await;
        assert_eq!((status, bytes), (StatusCode::OK, b"png".to_vec()));
        assert_eq!(f.server.stat.snapshot().skip, 1);
    }

    #[test]
    fn only_gzip_bytes_are_sent_as_gzip() {
        let encoding = |tile: &[u8]| {
            send(tile.to_vec(), "application/x-protobuf")
                .headers()
                .get(header::CONTENT_ENCODING)
                .cloned()
        };
        assert_eq!(
            encoding(b"\x1f\x8b\x08\0tile"),
            Some(HeaderValue::from_static("gzip"))
        );
        // A source or an old cache may hold the same tile unpacked.
        assert_eq!(encoding(b"\x1a\x02plain pbf"), None);
    }

    #[tokio::test]
    async fn tiles_marked_missing_are_404() {
        let f = fixture();
        let osm = f.server.maps().get_map_handler("osm").unwrap();
        assert!(osm.save(2, 1, 1, Vec::new()).await);
        let (status, _) = call(&f.server, "GET", "/tile/osm/2/1/1", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
