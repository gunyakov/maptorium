//! Saved MapLibre styles (routes/userStyles.ts).

use super::auth::Admin;
use super::{Shared, answer};
use crate::server::Server;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// Styles with inline sprites can be large.
const BODY_LIMIT: usize = 20 * 1024 * 1024;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/", get(list))
        .route("/{id}", get(get_one))
        .route("/save", post(save))
        .route("/delete", post(delete))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

async fn list(State(server): Shared) -> Json<Value> {
    match server.user_styles.list() {
        Ok(list) => super::data(list),
        Err(e) => {
            log::warn!("user styles: {e}");
            answer("error", "request.userStyles.list.empty")
        }
    }
}

async fn get_one(State(server): Shared, Path(id): Path<String>) -> Json<Value> {
    let Some(id) = id.parse::<i64>().ok().filter(|id| *id > 0) else {
        return answer("warning", "request.userStyles.get.id_invalid");
    };
    match server.user_styles.get(id) {
        Ok(Some(style)) => super::data(style),
        _ => answer("error", "request.userStyles.get.not_found"),
    }
}

async fn save(
    State(server): Shared,
    _: Admin,
    Json(body): Json<Map<String, Value>>,
) -> Json<Value> {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if name.is_empty() {
        return answer("warning", "request.userStyles.save.name_invalid");
    }
    let Some(style) = body.get("style").filter(|s| s.is_object()) else {
        return answer("warning", "request.userStyles.save.style_invalid");
    };
    match server.user_styles.save(name, &style.to_string()) {
        Ok(id) => Json(json!({
            "result": "success",
            "message": "request.userStyles.save.success",
            "data": { "ID": id },
        })),
        Err(e) => {
            log::warn!("user styles: {e}");
            answer("error", "request.userStyles.save.failed")
        }
    }
}

async fn delete(
    State(server): Shared,
    _: Admin,
    Json(body): Json<Map<String, Value>>,
) -> Json<Value> {
    let id = match body.get("ID") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    let Some(id) = id.filter(|id| *id > 0) else {
        return answer("warning", "request.userStyles.delete.id_invalid");
    };
    match server.user_styles.delete(id) {
        Ok(true) => answer("success", "request.userStyles.delete.success"),
        _ => answer("error", "request.userStyles.delete.failed"),
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::testing::{call_json, fixture};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn save_get_list_delete() {
        let f = fixture();
        let style = json!({ "version": 8, "layers": [] });
        let saved = call_json(
            &f.server,
            "POST",
            "/userStyles/save",
            json!({ "name": "night", "style": style }),
        )
        .await;
        let id = saved["data"]["ID"].as_i64().unwrap();
        let list = call_json(&f.server, "GET", "/userStyles", Value::Null).await;
        assert_eq!(list["data"][0]["name"], "night");
        let one = call_json(&f.server, "GET", &format!("/userStyles/{id}"), Value::Null).await;
        let text = one["data"]["style"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), style);
        let deleted = call_json(&f.server, "POST", "/userStyles/delete", json!({ "ID": id })).await;
        assert_eq!(deleted["result"], "success");
        let bad = call_json(
            &f.server,
            "POST",
            "/userStyles/save",
            json!({ "name": "x", "style": "no" }),
        )
        .await;
        assert_eq!(bad["message"], "request.userStyles.save.style_invalid");
    }
}
