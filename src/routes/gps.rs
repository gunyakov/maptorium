//! GPS and recorded routes (routes/gps.ts).

use super::auth::Admin;
use super::{Shared, answer, data};
use crate::server::Server;
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/now", get(now))
        .route("/route/{route_id}", get(route))
        .route("/point", get(point))
        .route("/stoprecord", get(stop_record))
        .route("/startrecord", get(start_record))
        .route("/routenew", post(route_new))
        .route("/routelist", get(route_list))
        .route("/sample", post(sample))
        .route("/start", get(start))
        .route("/stop", get(stop))
        .route("/list", get(list))
}

async fn now(State(server): Shared) -> Json<Value> {
    let now = server.gps.now();
    data(json!({ "lat": now.lat, "lng": now.lng, "dir": now.dir }))
}

async fn route(State(server): Shared, Path(route_id): Path<i64>) -> Json<Value> {
    match server.poi.route_get_history(route_id) {
        Ok(points) if !points.is_empty() => data(points),
        _ => answer("error", "txt.gps.error.route_not_found"),
    }
}

async fn point(State(server): Shared) -> Json<Value> {
    let point = server.gps.get_last_point();
    if point.lat != 0.0 && point.lng != 0.0 {
        data(point)
    } else {
        answer("success", "txt.gps.error.no_last_point")
    }
}

/// Saves one UI setting; a failed save is logged, the change still applies.
fn remember(server: &Server, key: &str, value: Value) {
    if let Err(e) = server.user_config.set_def_config(key, value) {
        log::warn!("user config: {e}");
    }
}

async fn stop_record(State(server): Shared, _: Admin) -> Json<Value> {
    server.gps.stop_record();
    remember(&server, "recordRoute", Value::Bool(false));
    answer("success", "txt.gps.disable_recording")
}

async fn start_record(State(server): Shared, _: Admin) -> Json<Value> {
    server.gps.start_record();
    remember(&server, "recordRoute", Value::Bool(true));
    answer("success", "txt.gps.enable_recording")
}

async fn route_new(
    State(server): Shared,
    _: Admin,
    Json(body): Json<Map<String, Value>>,
) -> Json<Value> {
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if name.chars().count() <= 4 {
        return answer("error", "txt.gps.error.invalid_route_name");
    }
    match server.poi.route_add_route(name) {
        Ok(()) => answer("success", "txt.gps.new_route_started"),
        Err(e) => {
            log::warn!("new route: {e}");
            answer("error", "txt.gps.error.new_route")
        }
    }
}

async fn route_list(State(server): Shared) -> Json<Value> {
    match server.poi.route_get_list() {
        Ok(list) if !list.is_empty() => data(list),
        _ => answer("error", "txt.gps.error.empty_route_list"),
    }
}

async fn sample(
    State(server): Shared,
    _: Admin,
    Json(body): Json<Map<String, Value>>,
) -> Json<Value> {
    let seconds = match body.get("time") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    let Some(seconds) = seconds.filter(|s| *s > 0) else {
        return answer("warning", "txt.gps.error.invalid_sample_time");
    };
    server.gps.sample_rate(seconds);
    remember(&server, "gpsSampleTime", json!(seconds));
    answer("info", "txt.gps.sample_time_updated")
}

async fn start(State(server): Shared, _: Admin) -> Json<Value> {
    server.gps.start();
    remember(&server, "gpsServiceRun", Value::Bool(true));
    answer("success", "txt.gps.started")
}

async fn stop(State(server): Shared, _: Admin) -> Json<Value> {
    server.gps.stop();
    remember(&server, "gpsServiceRun", Value::Bool(false));
    answer("success", "txt.gps.stopped")
}

/// Serial ports are read by maptorium-gps-gate, not by the server.
async fn list() -> Json<Value> {
    data(Vec::<Value>::new())
}

#[cfg(test)]
mod tests {
    use crate::routes::testing::{call_json, fixture};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn routes_start_list_and_validate_names() {
        let f = fixture();
        let short = call_json(&f.server, "POST", "/gps/routenew", json!({ "name": "abc" })).await;
        assert_eq!(short["message"], "txt.gps.error.invalid_route_name");
        for name in ["Morning", "Evening"] {
            let ok = call_json(&f.server, "POST", "/gps/routenew", json!({ "name": name })).await;
            assert_eq!(ok["result"], "success");
        }
        let list = call_json(&f.server, "GET", "/gps/routelist", Value::Null).await;
        assert_eq!(list["data"][0]["name"], "Morning");
        assert_eq!(list["data"].as_array().unwrap().len(), 1);
        let empty = call_json(&f.server, "GET", "/gps/route/0", Value::Null).await;
        assert_eq!(empty["result"], "error");
    }

    #[tokio::test]
    async fn settings_from_gps_routes_are_remembered() {
        let f = fixture();
        call_json(&f.server, "GET", "/gps/stoprecord", Value::Null).await;
        let answer = call_json(&f.server, "POST", "/gps/sample", json!({ "time": "30" })).await;
        assert_eq!(answer["result"], "info");
        let config = f.server.user_config.user_config();
        assert_eq!(config.rest["recordRoute"], false);
        assert_eq!(config.rest["gpsSampleTime"], 30);
    }
}
