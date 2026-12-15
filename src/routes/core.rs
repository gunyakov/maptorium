//! Core settings and status (routes/core.ts).

use super::auth::Admin;
use super::{Shared, answer, data};
use crate::db::Layout;
use crate::enums::DownloadMode;
use crate::proxy::{ProxyError, ProxySettings};
use crate::server::{Server, SetProxyError};
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/updates", get(updates))
        .route("/default", get(get_default).post(post_default))
        .route("/maps", get(maps))
        .route("/map-storage", post(map_storage))
        .route("/mode", post(mode))
        .route("/proxy", get(get_proxy).post(post_proxy))
}

async fn updates(State(server): Shared) -> Json<Value> {
    data(json!({ "stat": server.stat.snapshot() }))
}

async fn get_default(State(server): Shared) -> Json<Value> {
    data(server.user_config.user_config())
}

/// Updates the user config. `apiKeys` also go to the map handlers and their siblings.
async fn post_default(
    State(server): Shared,
    _: Admin,
    Json(mut body): Json<Map<String, Value>>,
) -> Json<Value> {
    if let Some(api_keys) = body.get_mut("apiKeys")
        && let Err(message) = set_api_keys(&server, api_keys)
    {
        return answer("error", message);
    }
    if let Some(gps_server) = body.get("gpsServer") {
        server.gps.config(gps_server);
    }
    match server.user_config.set_def_config_many(body) {
        Ok(()) => answer("success", "request.core.default.updated"),
        Err(e) => {
            log::warn!("user config: {e}");
            answer("warning", "request.core.default.updated_with_save_warning")
        }
    }
}

/// Gives each key to its map and the map's siblings; adds the siblings to `api_keys`.
fn set_api_keys(server: &Server, api_keys: &mut Value) -> Result<(), &'static str> {
    let Value::Object(keys) = api_keys else {
        return Err("request.core.default.api_keys.map_id_read_failed");
    };
    if keys.is_empty() {
        return Err("request.core.default.api_keys.map_id_read_failed");
    }
    let maps = server.maps();
    let given: Vec<(String, Value)> = keys.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (map_id, value) in given {
        let Some(handler) = maps.get_map_handler(&map_id) else {
            return Err("request.core.default.api_keys.map_id_missing");
        };
        let api_key = value.as_str().unwrap_or_default();
        handler.set_api_key(api_key);
        for sibling_id in maps.get_sibling_map_ids(&map_id) {
            if let Some(sibling) = maps.get_map_handler(&sibling_id) {
                sibling.set_api_key(api_key);
            }
            keys.insert(sibling_id, value.clone());
        }
    }
    Ok(())
}

async fn maps(State(server): Shared) -> Json<Value> {
    data(server.maps().get_maps_info())
}

#[derive(Deserialize)]
struct MapStorage {
    #[serde(rename = "mapID", default)]
    map_id: String,
    #[serde(default)]
    path: String,
}

async fn map_storage(State(server): Shared, _: Admin, Json(body): Json<MapStorage>) -> Json<Value> {
    let map_id = body.map_id.trim();
    if map_id.is_empty() {
        return answer("error", "request.core.map_storage.map_id_missing");
    }
    let path = PathBuf::from(body.path.trim());
    if body.path.trim().is_empty() {
        return answer("error", "request.core.map_storage.path_missing");
    }
    if !storage_place(&path) {
        return answer("error", "request.core.map_storage.path_invalid");
    }
    match server
        .maps()
        .set_map_storage_path(map_id, &path, Some(&server.user_config))
    {
        Ok(true) => answer("success", "request.core.map_storage.updated"),
        Ok(false) => answer("warning", "request.core.map_storage.update_failed"),
        Err(e) => {
            log::warn!("user config: {e}");
            answer("warning", "request.core.map_storage.update_failed")
        }
    }
}

/// A folder that is there, or an MBTiles file that is there or can be made.
fn storage_place(path: &Path) -> bool {
    match Layout::of(path) {
        Layout::Sas => path.is_dir(),
        Layout::MbTiles => !path.is_dir() && path.parent().is_some_and(Path::is_dir),
    }
}

async fn get_proxy(State(server): Shared, _: Admin) -> Json<Value> {
    data(server.proxy_settings())
}

/// The server's proxy for every download, saved in server.json; no restart needed.
async fn post_proxy(
    State(server): Shared,
    _: Admin,
    body: Result<Json<ProxySettings>, JsonRejection>,
) -> Json<Value> {
    let Ok(Json(settings)) = body else {
        return answer("error", "request.core.proxy.body_invalid");
    };
    match server.set_proxy(settings) {
        Ok(()) => answer("success", "request.core.proxy.updated"),
        Err(SetProxyError::Invalid(reason)) => answer("error", proxy_error_key(reason)),
        Err(SetProxyError::Save(e)) => {
            log::warn!("server config: {e}");
            answer("error", "request.core.proxy.save_failed")
        }
    }
}

fn proxy_error_key(reason: ProxyError) -> &'static str {
    match reason {
        ProxyError::Protocol => "request.core.proxy.protocol_invalid",
        ProxyError::Host => "request.core.proxy.host_invalid",
        ProxyError::Port => "request.core.proxy.port_invalid",
        ProxyError::User => "request.core.proxy.user_invalid",
    }
}

#[derive(Deserialize)]
struct SetMode {
    mode: DownloadMode,
}

async fn mode(State(server): Shared, _: Admin, Json(body): Json<SetMode>) -> Json<Value> {
    let mode = serde_json::to_value(body.mode).unwrap_or_default();
    match server.user_config.set_def_config("mode", mode) {
        Ok(()) => answer("success", "request.core.mode.updated"),
        Err(e) => {
            log::warn!("user config: {e}");
            answer("warning", "request.core.mode.updated_with_save_warning")
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::UserConfigStore;
    use crate::routes::testing::{call_json, fixture};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn lists_maps_in_the_old_shape() {
        let f = fixture();
        let answer = call_json(&f.server, "GET", "/core/maps", Value::Null).await;
        let osm = answer["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "osm")
            .unwrap()
            .clone();
        assert_eq!(osm["type"], "map");
        assert_eq!(osm["tileSize"], 256);
        assert!(osm["storagePath"].as_str().unwrap().ends_with("OSM"));
    }

    #[tokio::test]
    async fn api_key_reaches_sibling_maps_and_survives_restart() {
        let f = fixture();
        let body = json!({ "apiKeys": { "mapbox": "secret" }, "zoom": 11 });
        let answer = call_json(&f.server, "POST", "/core/default", body).await;
        assert_eq!(answer["result"], "success");
        let layer = f.server.maps().get_map_handler("mapbox_layer").unwrap();
        assert_eq!(layer.get_info().api_key.as_deref(), Some("secret"));
        let reopened = UserConfigStore::open(f.server.paths.user_config(), &[]).unwrap();
        let reopened = reopened.user_config();
        assert_eq!(reopened.api_keys["mapbox_layer"], "secret");
        assert_eq!(reopened.rest["zoom"], 11);
    }

    #[tokio::test]
    async fn api_key_for_an_unknown_map_is_refused() {
        let f = fixture();
        let body = json!({ "apiKeys": { "nosuchmap": "k" } });
        let answer = call_json(&f.server, "POST", "/core/default", body).await;
        assert_eq!(
            answer["message"],
            "request.core.default.api_keys.map_id_missing"
        );
    }

    #[tokio::test]
    async fn map_storage_needs_an_existing_folder() {
        let f = fixture();
        let missing = json!({ "mapID": "osm", "path": f.dir.join("nope") });
        let answer = call_json(&f.server, "POST", "/core/map-storage", missing).await;
        assert_eq!(answer["result"], "error");
        let given = json!({ "mapID": "maptorium", "path": f.dir });
        let answer = call_json(&f.server, "POST", "/core/map-storage", given).await;
        assert_eq!(answer["result"], "success");
        let layer = f.server.maps().get_map_handler("maptorium_layer").unwrap();
        assert_eq!(layer.get_path(), f.dir);

        let file = f.dir.join("osm.mbtiles");
        let new_file = json!({ "mapID": "osm", "path": file });
        let answer = call_json(&f.server, "POST", "/core/map-storage", new_file).await;
        assert_eq!(answer["result"], "success");
        let osm = f.server.maps().get_map_handler("osm").unwrap();
        assert!(osm.save(1, 0, 0, b"tile".to_vec()).await);
        assert!(file.is_file());
        let no_folder = json!({ "mapID": "osm", "path": f.dir.join("nope/osm.mbtiles") });
        let answer = call_json(&f.server, "POST", "/core/map-storage", no_folder).await;
        assert_eq!(answer["result"], "error");
    }

    #[tokio::test]
    async fn mode_is_saved() {
        let f = fixture();
        call_json(&f.server, "POST", "/core/mode", json!({ "mode": "force" })).await;
        let answer = call_json(&f.server, "GET", "/core/default", Value::Null).await;
        assert_eq!(answer["data"]["mode"], "force");
    }
}

#[cfg(test)]
mod rights {
    use crate::routes::testing::{call_json, call_with, fixture};
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    #[tokio::test]
    async fn users_read_settings_and_only_admins_change_them() {
        let f = fixture();
        let user = f.session("anna", false);
        let admin = f.session("boss", true);
        let get = |uri: &'static str, who: Option<String>| {
            let server = f.server.clone();
            async move {
                call_with(&server, "GET", uri, Value::Null, who.as_deref())
                    .await
                    .0
            }
        };
        assert_eq!(get("/core/maps", None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(get("/core/maps", Some(user.clone())).await, StatusCode::OK);
        assert_eq!(
            get("/core/default", Some(user.clone())).await,
            StatusCode::OK
        );
        assert_eq!(
            get("/gps/stop", Some(user.clone())).await,
            StatusCode::FORBIDDEN
        );

        let change = json!({ "mode": "disable" });
        let (status, _, _) =
            call_with(&f.server, "POST", "/core/mode", change.clone(), Some(&user)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, answer, _) =
            call_with(&f.server, "POST", "/core/mode", change, Some(&admin)).await;
        assert_eq!(
            (status, answer["result"].clone()),
            (StatusCode::OK, json!("success"))
        );
        let (status, _, _) = call_with(
            &f.server,
            "POST",
            "/userStyles/save",
            json!({ "name": "x", "style": {} }),
            Some(&user),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn the_admin_sets_the_servers_proxy_without_a_restart() {
        let f = fixture();
        let empty = call_json(&f.server, "GET", "/core/proxy", Value::Null).await;
        assert_eq!(empty["data"]["enable"], false);

        let mut settings = json!({
            "enable": true,
            "server": { "protocol": "socks", "host": "127.0.0.1", "port": 9050 },
            "authRequired": false,
            "auth": { "username": "", "password": "" },
            "tor": { "enable": true, "password": "secret", "controlPort": 9051 }
        });
        let answer = call_json(&f.server, "POST", "/core/proxy", settings.clone()).await;
        assert_eq!(answer["message"], "request.core.proxy.updated");
        let read = call_json(&f.server, "GET", "/core/proxy", Value::Null).await;
        assert_eq!(read["data"], settings);
        let saved = crate::config::load_or_create(&crate::config::Paths::server_config(
            &f.server.paths.data,
        ))
        .unwrap();
        assert_eq!(saved.network.proxy.tor.password, "secret");

        // A bad entry is named and changes nothing.
        settings["server"]["port"] = json!(0);
        let answer = call_json(&f.server, "POST", "/core/proxy", settings).await;
        assert_eq!(answer["message"], "request.core.proxy.port_invalid");
        let read = call_json(&f.server, "GET", "/core/proxy", Value::Null).await;
        assert_eq!(read["data"]["server"]["port"], 9050);
        let answer = call_json(&f.server, "POST", "/core/proxy", json!({ "nope": 1 })).await;
        assert_eq!(answer["message"], "request.core.proxy.body_invalid");
    }

    #[tokio::test]
    async fn only_admins_see_the_proxy() {
        let f = fixture();
        let anna = f.session("anna", false);
        let (status, _, _) =
            call_with(&f.server, "GET", "/core/proxy", Value::Null, Some(&anna)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) =
            call_with(&f.server, "POST", "/core/proxy", json!({}), Some(&anna)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
