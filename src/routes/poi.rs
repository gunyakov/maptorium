//! The logged-in user's POI set.
//!
//! - GET  /poi        `{ folders, drawings, counters, style }`
//! - POST /poi/sync   what changed: `{ features: { upsert, delete }, folders: { upsert, delete }, counters?, style? }`

use super::auth::CurrentUser;
use super::{Shared, answer};
use crate::poi::PoiSync;
use crate::server::Server;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Value;
use std::sync::Arc;

/// Imported tracks can be large.
const BODY_LIMIT: usize = 50 * 1024 * 1024;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/", get(list))
        .route("/sync", post(sync))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

async fn list(State(server): Shared, CurrentUser(user): CurrentUser) -> Json<Value> {
    match server.poi.poi_get(user.id) {
        Ok(set) => super::data(set),
        Err(e) => {
            log::warn!("POI of user {}: {e}", user.id);
            answer("error", "request.poi.list.failed")
        }
    }
}

async fn sync(
    State(server): Shared,
    CurrentUser(user): CurrentUser,
    Json(changes): Json<PoiSync>,
) -> Json<Value> {
    match server.poi.poi_sync(user.id, &changes) {
        Ok(()) => answer("success", "request.poi.sync.success"),
        Err(e) => {
            log::warn!("POI of user {}: {e}", user.id);
            answer("error", "request.poi.sync.failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::testing::{call_with, fixture};
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    #[tokio::test]
    async fn poi_needs_a_login_and_stays_with_its_user() {
        let f = fixture();
        let s = &f.server;
        let (status, _, _) = call_with(s, "GET", "/poi", Value::Null, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let admin = json!({ "name": "oleg", "password": "secret" });
        let (_, _, oleg) = call_with(s, "POST", "/auth/setup", admin, None).await;
        let oleg = oleg.unwrap();
        let anna = json!({ "name": "anna", "password": "pass1" });
        call_with(s, "POST", "/auth/users/add", anna.clone(), Some(&oleg)).await;
        let (_, _, anna) = call_with(s, "POST", "/auth/login", anna, None).await;
        let anna = anna.unwrap();

        let point = json!({ "type": "Feature", "id": "p1",
            "geometry": { "type": "Point", "coordinates": [30.3, 59.9] }, "properties": {} });
        let changes = json!({ "features": { "upsert": [point] }, "counters": { "point": 1 } });
        let (_, synced, _) = call_with(s, "POST", "/poi/sync", changes, Some(&oleg)).await;
        assert_eq!(synced["result"], "success");

        let (_, mine, _) = call_with(s, "GET", "/poi", Value::Null, Some(&oleg)).await;
        assert_eq!(mine["data"]["drawings"][0]["id"], "p1");
        assert_eq!(mine["data"]["counters"], json!({ "point": 1 }));
        let (_, hers, _) = call_with(s, "GET", "/poi", Value::Null, Some(&anna)).await;
        assert_eq!(hers["data"]["drawings"], json!([]));

        let bad = json!({ "features": { "upsert": [{ "type": "Feature" }] } });
        let (status, _, _) = call_with(s, "POST", "/poi/sync", bad, Some(&anna)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
