//! Cached-map view (routes/map.ts): which tiles of a polygon are cached.
//!
//! - POST /map/cached/poi `{ map, zoom, polygon }`: starts the check; the
//!   result comes over Socket.IO (`cachedtile.progress`, `cachedtile.map`)
//!   to the asking user only.
//!
//! The old `/cached/bbox`, `/cached/cancel` and `/cached/clean` are not used
//! by the UI and are not ported; a new request replaces the user's last one.

use super::auth::CurrentUser;
use super::{Shared, answer};
use crate::server::Server;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

/// The zooms the UI offers.
const ZOOMS: std::ops::RangeInclusive<u32> = 4..=20;

pub fn router() -> Router<Arc<Server>> {
    Router::new().route("/cached/poi", post(cached_poi))
}

#[derive(Deserialize)]
struct CachedRequest {
    #[serde(default)]
    map: String,
    zoom: Value,
    polygon: Value,
}

async fn cached_poi(
    State(server): Shared,
    CurrentUser(user): CurrentUser,
    Json(body): Json<Value>,
) -> Json<Value> {
    let Ok(request) = serde_json::from_value::<CachedRequest>(body) else {
        return answer("warning", "request.map.cached.polygon_invalid");
    };
    let Some(zoom) = request.zoom.as_u64().and_then(|z| u32::try_from(z).ok()) else {
        return answer("warning", "request.map.cached.zoom_invalid");
    };
    if !ZOOMS.contains(&zoom) {
        return answer("warning", "request.map.cached.zoom_invalid");
    }
    let Some(polygon) = super::job::polygon_of(request.polygon) else {
        return answer("warning", "request.map.cached.polygon_invalid");
    };
    let Some(map) = server.maps().get_map_handler(&request.map) else {
        return answer("warning", "request.map.cached.map_handler_missing");
    };
    match server.cached.build(user.id, map, polygon, zoom).await {
        Ok(()) => answer("success", "request.map.cached.build_started"),
        Err(message) => answer("warning", message),
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::testing::{call_with, fixture};
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    fn body(zoom: Value) -> Value {
        json!({
            "map": "osm",
            "zoom": zoom,
            "polygon": [
                { "lat": 60.0, "lng": 30.0 },
                { "lat": 60.0, "lng": 30.1 },
                { "lat": 59.9, "lng": 30.1 }
            ]
        })
    }

    #[tokio::test]
    async fn any_logged_in_user_may_check_the_cache() {
        let f = fixture();
        let anna = f.session("anna", false);
        let uri = "/map/cached/poi";
        let (status, _, _) = call_with(&f.server, "POST", uri, body(json!(12)), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (_, answer, _) = call_with(&f.server, "POST", uri, body(json!(12)), Some(&anna)).await;
        assert_eq!(answer["message"], "request.map.cached.build_started");
        let (_, answer, _) = call_with(&f.server, "POST", uri, body(json!(21)), Some(&anna)).await;
        assert_eq!(answer["message"], "request.map.cached.zoom_invalid");
        let mut huge = body(json!(20));
        huge["polygon"] = json!([
            { "lat": 70.0, "lng": 0.0 }, { "lat": 70.0, "lng": 60.0 }, { "lat": 40.0, "lng": 60.0 }
        ]);
        let (_, answer, _) = call_with(&f.server, "POST", uri, huge, Some(&anna)).await;
        assert_eq!(answer["message"], "request.map.cached.too_many_tiles");
    }
}
