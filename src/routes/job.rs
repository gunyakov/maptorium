//! Download jobs (routes/job.ts). Admins only: jobs fill the shared cache.
//!
//! - GET  /job/list            the queue (an empty list is a list, not a warning)
//! - POST /job/download        `{ polygonID, polygon, download, customNetworkConfig, network }`
//! - POST /job/generate        `{ mapID, polygon, zoom, fromZoom, updateTiles, completeTiles, previousZoom }`
//! - GET  /job/{start,stop,up,down,delete}/{jobID}

use super::auth::Admin;
use super::{Shared, answer, data};
use crate::downloader::{DownloadConfig, Downloader, JobNetwork, Refresh};
use crate::generator::{GenerateConfig, Generator};
use crate::maps::lua::MapFormat;
use crate::proxy::ProxySettings;
use crate::server::Server;
use crate::tiles_list::{LatLng, tiles_in_bounds};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// A job's tile list is kept in memory (12 bytes a tile): about 1 GB at most.
const MAX_JOB_TILES: u64 = 100_000_000;
/// Zooms a map can have.
const MAX_ZOOM: u32 = 24;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/list", get(list))
        .route("/download", post(download))
        .route("/generate", post(generate))
        .route("/start/{id}", get(start))
        .route("/stop/{id}", get(stop))
        .route("/up/{id}", get(up))
        .route("/down/{id}", get(down))
        .route("/delete/{id}", get(delete))
}

async fn list(State(server): Shared, _: Admin) -> Json<Value> {
    data(server.jobs.list())
}

async fn download(State(server): Shared, _: Admin, Json(body): Json<Value>) -> Json<Value> {
    let config = match DownloadConfig::try_from(body) {
        Ok(config) => config,
        Err(message) => return answer("warning", message),
    };
    let Some(map) = server.maps().get_map_handler(&config.map_id) else {
        return answer("error", "request.job.validation.map_handler_missing");
    };
    let tile_size = map.info().tile_size;
    let bounds = |zoom: &u32| tiles_in_bounds(&config.polygon, *zoom, tile_size);
    if config.zooms.iter().map(bounds).sum::<u64>() > MAX_JOB_TILES {
        return answer("warning", "request.job.validation.too_many_tiles");
    }
    let (stat, cached) = (server.stat.clone(), server.cached.clone());
    match Downloader::new(config, map, server.job_threads, stat, cached) {
        Ok(work) => {
            server.jobs.add(work);
            answer("success", "request.job.download.added")
        }
        Err(e) => {
            log::warn!("job: {e}");
            answer("error", "request.job.validation.network_invalid")
        }
    }
}

async fn generate(State(server): Shared, _: Admin, Json(body): Json<Value>) -> Json<Value> {
    let config = match GenerateConfig::try_from(body) {
        Ok(config) => config,
        Err(message) => return answer("warning", message),
    };
    let Some(map) = server.maps().get_map_handler(&config.map_id) else {
        return answer("error", "request.job.validation.map_handler_missing");
    };
    if let Err(message) = fits_map(&config, map.info().format, map.info().tile_size) {
        return answer("warning", message);
    }
    server
        .jobs
        .add(Generator::new(config, map, server.cached.clone()));
    answer("success", "request.job.generate.added")
}

/// Only image tiles can be drawn, each source tile at least a pixel big,
/// and the tiles read must fit a job.
fn fits_map(
    config: &GenerateConfig,
    format: MapFormat,
    tile_size: u32,
) -> Result<(), &'static str> {
    if format != MapFormat::Raster {
        return Err("request.job.validation.generate_format_invalid");
    }
    let lowest = config
        .zooms
        .iter()
        .min()
        .copied()
        .unwrap_or(config.from_zoom);
    let span = if config.previous_zoom {
        1
    } else {
        config.from_zoom - lowest
    };
    if 1u64 << span > u64::from(tile_size) {
        return Err("request.job.validation.generate_zoom_too_far");
    }
    let read = tiles_in_bounds(&config.polygon, config.from_zoom, tile_size);
    if read.saturating_mul(config.zooms.len() as u64) > MAX_JOB_TILES {
        return Err("request.job.validation.too_many_tiles");
    }
    Ok(())
}

async fn start(State(server): Shared, _: Admin, Path(id): Path<String>) -> Json<Value> {
    done(server.jobs.start(&id), "request.job.start.success")
}

async fn stop(State(server): Shared, _: Admin, Path(id): Path<String>) -> Json<Value> {
    done(server.jobs.stop(&id), "request.job.stop.success")
}

async fn up(State(server): Shared, _: Admin, Path(id): Path<String>) -> Json<Value> {
    moved(server.jobs.up(&id), "up")
}

async fn down(State(server): Shared, _: Admin, Path(id): Path<String>) -> Json<Value> {
    moved(server.jobs.down(&id), "down")
}

async fn delete(State(server): Shared, _: Admin, Path(id): Path<String>) -> Json<Value> {
    moved(server.jobs.delete(&id), "delete")
}

fn done(found: bool, message: &str) -> Json<Value> {
    if found {
        answer("success", message)
    } else {
        answer("warning", "request.job.queue.job_not_found")
    }
}

fn moved(done: bool, action: &str) -> Json<Value> {
    match done {
        true => answer("success", &format!("request.job.{action}.success")),
        false => answer("error", &format!("request.job.{action}.failed")),
    }
}

//--------------------------------------------------------------------------
// The UI's job order, checked where it comes in.
//--------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Order {
    polygon: Value,
    download: Value,
    #[serde(default)]
    custom_network_config: bool,
    #[serde(default)]
    network: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadSettings {
    #[serde(rename = "mapID")]
    map_id: String,
    #[serde(default)]
    random_download: bool,
    #[serde(default)]
    update_tiles: bool,
    #[serde(default)]
    update_date_tiles: bool,
    #[serde(default)]
    date_tiles: String,
    #[serde(default)]
    check_empty_tiles: bool,
    #[serde(default)]
    update_date_empty: bool,
    #[serde(default)]
    date_empty: String,
    /// `{ "12": true, "13": false }`
    #[serde(default)]
    zoom: BTreeMap<String, bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetworkSettings {
    #[serde(default)]
    request: RequestSettings,
    #[serde(default)]
    proxy: ProxySettings,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RequestSettings {
    #[serde(default)]
    user_agent: String,
    #[serde(default)]
    timeout: u64,
    #[serde(default)]
    delay: u64,
}

impl TryFrom<Value> for DownloadConfig {
    type Error = &'static str;

    fn try_from(body: Value) -> Result<Self, Self::Error> {
        let order: Order =
            serde_json::from_value(body).map_err(|_| "request.job.validation.body_invalid")?;
        let polygon = polygon_of(order.polygon).ok_or("request.job.validation.polygon_invalid")?;
        let download: DownloadSettings = serde_json::from_value(order.download)
            .map_err(|_| "request.job.validation.download_invalid")?;
        let network = match (order.custom_network_config, order.network) {
            (true, Some(network)) => Some(network_of(network)?),
            (true, None) => return Err("request.job.validation.network_invalid"),
            (false, _) => None,
        };
        let map_id = download.map_id.trim().to_owned();
        if map_id.is_empty() {
            return Err("request.job.validation.map_id_invalid");
        }
        Ok(DownloadConfig {
            map_id,
            polygon,
            zooms: zooms_of(&download.zoom)?,
            random: download.random_download,
            tiles: refresh_of(
                download.update_tiles,
                download.update_date_tiles,
                &download.date_tiles,
            )?,
            empty: refresh_of(
                download.check_empty_tiles,
                download.update_date_empty,
                &download.date_empty,
            )?,
            network,
        })
    }
}

/// The old UI sent zooms as strings ("12"); numbers are taken too.
#[derive(Deserialize)]
#[serde(untagged)]
enum ZoomValue {
    Number(u32),
    Text(String),
}

impl ZoomValue {
    fn level(&self) -> Option<u32> {
        let level = match self {
            ZoomValue::Number(level) => *level,
            ZoomValue::Text(text) => text.trim().parse().ok()?,
        };
        (level <= MAX_ZOOM).then_some(level)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GenerateOrder {
    #[serde(rename = "mapID")]
    map_id: String,
    polygon: Value,
    zoom: Vec<ZoomValue>,
    from_zoom: ZoomValue,
    #[serde(default)]
    update_tiles: bool,
    #[serde(default)]
    complete_tiles: bool,
    #[serde(default)]
    previous_zoom: bool,
}

impl TryFrom<Value> for GenerateConfig {
    type Error = &'static str;

    fn try_from(body: Value) -> Result<Self, Self::Error> {
        let order: GenerateOrder =
            serde_json::from_value(body).map_err(|_| "request.job.validation.body_invalid")?;
        let map_id = order.map_id.trim().to_owned();
        if map_id.is_empty() {
            return Err("request.job.validation.map_id_invalid");
        }
        let polygon = polygon_of(order.polygon).ok_or("request.job.validation.polygon_invalid")?;
        let from_zoom = order
            .from_zoom
            .level()
            .ok_or("request.job.validation.from_zoom_invalid")?;
        let mut zooms = order
            .zoom
            .iter()
            .map(ZoomValue::level)
            .collect::<Option<Vec<u32>>>()
            .ok_or("request.job.validation.zoom_invalid")?;
        zooms.sort_unstable();
        zooms.dedup();
        if zooms.is_empty() {
            return Err("request.job.validation.zoom_empty");
        }
        if zooms.iter().any(|zoom| *zoom >= from_zoom) {
            return Err("request.job.validation.generate_zoom_relation_invalid");
        }
        Ok(GenerateConfig {
            map_id,
            polygon,
            zooms,
            from_zoom,
            update_tiles: order.update_tiles,
            complete_tiles: order.complete_tiles,
            previous_zoom: order.previous_zoom,
        })
    }
}

pub fn polygon_of(value: Value) -> Option<Vec<LatLng>> {
    let points: Vec<LatLng> = serde_json::from_value(value).ok()?;
    let fits = |p: &LatLng| (-90.0..=90.0).contains(&p.lat) && (-180.0..=180.0).contains(&p.lng);
    (points.len() >= 3 && points.iter().all(fits)).then_some(points)
}

fn zooms_of(zoom: &BTreeMap<String, bool>) -> Result<Vec<u32>, &'static str> {
    let mut zooms = Vec::new();
    for (key, wanted) in zoom {
        let level: u32 = key
            .parse()
            .map_err(|_| "request.job.validation.zoom_invalid")?;
        if level > MAX_ZOOM {
            return Err("request.job.validation.zoom_invalid");
        }
        if *wanted {
            zooms.push(level);
        }
    }
    zooms.sort_unstable();
    if zooms.is_empty() {
        return Err("request.job.validation.zoom_empty");
    }
    Ok(zooms)
}

fn network_of(value: Value) -> Result<JobNetwork, &'static str> {
    let network: NetworkSettings =
        serde_json::from_value(value).map_err(|_| "request.job.validation.network_invalid")?;
    let proxy = network
        .proxy
        .proxy()
        .map_err(|_| "request.job.validation.proxy_invalid")?;
    Ok(JobNetwork {
        user_agent: network.request.user_agent,
        timeout: network.request.timeout,
        delay: network.request.delay,
        proxy,
    })
}

/// `enabled`: refresh cached tiles; `by_date`: only those stored before `date` (YYYY-MM-DD, UTC).
fn refresh_of(enabled: bool, by_date: bool, date: &str) -> Result<Refresh, &'static str> {
    match (enabled, by_date) {
        (false, _) => Ok(Refresh::Never),
        (true, false) => Ok(Refresh::Always),
        (true, true) => unix_day(date)
            .map(Refresh::Before)
            .ok_or("request.job.validation.date_invalid"),
    }
}

/// Midnight UTC of a `YYYY-MM-DD` (or `YYYY/MM/DD`) date as Unix time.
fn unix_day(date: &str) -> Option<i64> {
    let mut parts = date.trim().split(['-', '/']).map(str::parse::<i64>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::testing::{call_with, fixture};
    use axum::http::StatusCode;
    use serde_json::json;

    fn order() -> Value {
        json!({
            "polygonID": 7,
            "polygon": [
                { "lat": 60.0, "lng": 30.0 },
                { "lat": 60.0, "lng": 30.1 },
                { "lat": 59.9, "lng": 30.1 }
            ],
            "customNetworkConfig": false,
            "download": {
                "mapID": "osm",
                "randomDownload": true,
                "updateTiles": true,
                "updateDateTiles": true,
                "dateTiles": "2024-03-01",
                "checkEmptyTiles": false,
                "zoom": { "12": true, "10": true, "14": false }
            }
        })
    }

    #[test]
    fn a_job_order_is_read_once_where_it_comes_in() {
        let config = DownloadConfig::try_from(order()).unwrap();
        assert_eq!(config.map_id, "osm");
        assert_eq!(config.zooms, [10, 12]);
        assert!(config.random);
        assert_eq!(config.tiles, Refresh::Before(1_709_251_200));
        assert_eq!(config.empty, Refresh::Never);
        assert_eq!(config.network, None);
    }

    #[test]
    fn bad_orders_are_refused_with_the_reason() {
        let refused = |change: fn(&mut Value)| {
            let mut body = order();
            change(&mut body);
            DownloadConfig::try_from(body).unwrap_err()
        };
        assert_eq!(
            refused(|b| b["polygon"] = json!([{ "lat": 1, "lng": 2 }])),
            "request.job.validation.polygon_invalid"
        );
        assert_eq!(
            refused(|b| b["download"]["zoom"] = json!({ "12": false })),
            "request.job.validation.zoom_empty"
        );
        assert_eq!(
            refused(|b| b["download"]["zoom"] = json!({ "x": true })),
            "request.job.validation.zoom_invalid"
        );
        assert_eq!(
            refused(|b| b["download"]["dateTiles"] = json!("")),
            "request.job.validation.date_invalid"
        );
        assert_eq!(
            refused(|b| b["customNetworkConfig"] = json!(true)),
            "request.job.validation.network_invalid"
        );
        assert_eq!(
            refused(|b| {
                b["customNetworkConfig"] = json!(true);
                b["network"] = json!({ "proxy": { "enable": true } });
            }),
            "request.job.validation.proxy_invalid"
        );
    }

    #[test]
    fn a_job_may_name_its_own_proxy() {
        let mut body = order();
        body["customNetworkConfig"] = json!(true);
        // As the UI's job dialog sends it.
        body["network"] = json!({
            "state": "enable",
            "request": { "userAgent": "", "timeout": 30000, "delay": 0 },
            "banTimeMode": false,
            "proxy": {
                "enable": true,
                "server": { "protocol": "socks5", "host": "10.0.0.2", "port": 1080 },
                "authRequired": true,
                "auth": { "username": "me", "password": "pw" }
            }
        });
        let network = DownloadConfig::try_from(body.clone())
            .unwrap()
            .network
            .unwrap();
        let mut expected = crate::proxy::tests::settings("socks5", "10.0.0.2", 1080);
        expected.auth_required = true;
        expected.auth.username = "me".into();
        expected.auth.password = "pw".into();
        assert_eq!(network.proxy, expected.proxy().unwrap());
        assert_eq!(network.timeout, 30000);

        // Proxy off: the job keeps the server's.
        body["network"]["proxy"]["enable"] = json!(false);
        let network = DownloadConfig::try_from(body).unwrap().network.unwrap();
        assert_eq!(network.proxy, None);
    }

    fn generate_order() -> Value {
        json!({
            "mapID": "osm",
            "polygonID": 7,
            "polygon": order()["polygon"],
            "zoom": ["10", 8, "10"],
            "fromZoom": "12",
            "updateTiles": true,
            "previousZoom": false
        })
    }

    #[test]
    fn a_generate_order_takes_zooms_as_text_or_numbers() {
        let config = GenerateConfig::try_from(generate_order()).unwrap();
        assert_eq!((config.zooms, config.from_zoom), (vec![8, 10], 12));
        assert!(config.update_tiles && !config.complete_tiles && !config.previous_zoom);
    }

    #[test]
    fn bad_generate_orders_are_refused_with_the_reason() {
        let refused = |change: fn(&mut Value)| {
            let mut body = generate_order();
            change(&mut body);
            GenerateConfig::try_from(body).unwrap_err()
        };
        assert_eq!(
            refused(|b| b["zoom"] = json!(["12"])),
            "request.job.validation.generate_zoom_relation_invalid"
        );
        assert_eq!(
            refused(|b| b["zoom"] = json!([])),
            "request.job.validation.zoom_empty"
        );
        assert_eq!(
            refused(|b| b["zoom"] = json!(["x"])),
            "request.job.validation.zoom_invalid"
        );
        assert_eq!(
            refused(|b| b["fromZoom"] = json!("25")),
            "request.job.validation.from_zoom_invalid"
        );
        assert_eq!(
            refused(|b| b["mapID"] = json!(" ")),
            "request.job.validation.map_id_invalid"
        );
        assert_eq!(
            refused(|b| b["polygon"] = json!([])),
            "request.job.validation.polygon_invalid"
        );
    }

    #[test]
    fn a_generate_job_must_fit_the_map() {
        let mut config = GenerateConfig::try_from(generate_order()).unwrap();
        assert_eq!(fits_map(&config, MapFormat::Raster, 256), Ok(()));
        assert_eq!(
            fits_map(&config, MapFormat::Vector, 256),
            Err("request.job.validation.generate_format_invalid")
        );
        // 256 px tiles: a tile can be drawn from at most 8 zooms up.
        config.zooms = vec![3];
        assert_eq!(
            fits_map(&config, MapFormat::Raster, 256),
            Err("request.job.validation.generate_zoom_too_far")
        );
        config.zooms = vec![4];
        assert_eq!(fits_map(&config, MapFormat::Raster, 256), Ok(()));
        config.previous_zoom = true;
        config.zooms = vec![0];
        assert_eq!(fits_map(&config, MapFormat::Raster, 256), Ok(()));
    }

    #[test]
    fn dates_are_read_as_utc_days() {
        assert_eq!(unix_day("1970-01-01"), Some(0));
        assert_eq!(unix_day("2000/02/29"), Some(951_782_400));
        assert_eq!(unix_day("2024-13-01"), None);
        assert_eq!(unix_day("soon"), None);
    }

    #[tokio::test]
    async fn only_admins_manage_jobs() {
        let f = fixture();
        let admin = f.session("boss", true);
        let user = f.session("anna", false);
        let (status, _, _) = call_with(&f.server, "GET", "/job/list", Value::Null, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) =
            call_with(&f.server, "POST", "/job/download", order(), Some(&user)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call_with(
            &f.server,
            "POST",
            "/job/generate",
            generate_order(),
            Some(&user),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (_, answer, _) =
            call_with(&f.server, "GET", "/job/list", Value::Null, Some(&admin)).await;
        assert_eq!(answer, json!({ "result": "success", "data": [] }));
        let (_, answer, _) = call_with(
            &f.server,
            "GET",
            "/job/stop/nope",
            Value::Null,
            Some(&admin),
        )
        .await;
        assert_eq!(answer["message"], "request.job.queue.job_not_found");
    }
}
