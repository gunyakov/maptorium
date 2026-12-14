//! Map scripts. They replace the per-map classes of maps/*.ts: a script
//! returns a table with the old `MapInfo` fields plus `storage` and `url`.
//!
//! `url` is a template with `{z} {x} {y}`, `{s}` (one of `subdomains`) and
//! `{key}` (the map's API key), or a function `url(z, x, y, key)`. Functions
//! may call `http.get(url, headers)`, `cache(name, seconds, fill)`, `now()`
//! and `log(text)`; scripts cannot touch files or start programs.

use crate::http_engine::HttpEngine;
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Lua helpers every script gets. `cache` keeps a value for `ttl` seconds and
/// does not keep a failure, so the next tile tries again.
const PRELUDE: &str = r#"
local stored = {}
function cache(key, ttl, fill)
  local entry = stored[key]
  if entry and now() - entry.at < ttl then return entry.value end
  local value = fill()
  if value ~= nil then stored[key] = { value = value, at = now() } end
  return value
end
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MapType {
    Map,
    Layer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MapFormat {
    Raster,
    Vector,
    Dem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MapEncoding {
    None,
    Gzip,
}

/// What a map script declares (MapInfo in src/interface.ts).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapInfo {
    pub id: String,
    #[serde(rename = "type")]
    pub map_type: MapType,
    pub name: String,
    pub submenu: String,
    pub tile_size: u32,
    pub attribution: String,
    pub content: String,
    pub format: MapFormat,
    pub encoding: MapEncoding,
    pub headers: BTreeMap<String, String>,
    /// Style folders this map can contribute to; the first is the default.
    pub style: Vec<String>,
    /// Maps sharing one tile source (cache folder, API key) share this.
    #[serde(rename = "innerID")]
    pub inner_id: Option<String>,
    /// Cache folder name under the storage root.
    #[serde(skip)]
    pub storage: String,
}

/// How a map builds the address of a tile.
pub enum MapUrl {
    Template {
        template: String,
        subdomains: Vec<String>,
    },
    Script {
        function: Function,
        /// One call at a time, so a token is fetched once, not per waiting tile.
        turn: tokio::sync::Mutex<()>,
        _lua: Lua,
    },
}

impl MapUrl {
    pub async fn get_url(&self, z: u32, x: u32, y: u32, key: &str) -> Result<String, String> {
        match self {
            MapUrl::Template {
                template,
                subdomains,
            } => Ok(fill_template(template, subdomains, z, x, y, key)),
            MapUrl::Script { function, turn, .. } => {
                let _turn = turn.lock().await;
                function
                    .call_async::<String>((z, x, y, key))
                    .await
                    .map_err(|e| e.to_string())
            }
        }
    }
}

fn fill_template(
    template: &str,
    subdomains: &[String],
    z: u32,
    x: u32,
    y: u32,
    key: &str,
) -> String {
    let subdomain = match subdomains.len() {
        0 => "",
        n => &subdomains[fastrand::usize(..n)],
    };
    template
        .replace("{z}", &z.to_string())
        .replace("{x}", &x.to_string())
        .replace("{y}", &y.to_string())
        .replace("{s}", subdomain)
        .replace("{key}", key)
}

/// Runs a map script and reads what it declares.
pub fn load_script(file: &Path, http: &HttpEngine) -> Result<(MapInfo, MapUrl), String> {
    let source = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let lua = sandbox(http, &name).map_err(|e| e.to_string())?;
    let table: Table = lua
        .load(source)
        .set_name(format!("@{name}"))
        .eval()
        .map_err(|e| e.to_string())?;
    let info = parse_info(&table).map_err(|e| e.to_string())?;
    let url = match table.get::<Value>("url").map_err(|e| e.to_string())? {
        Value::String(template) => MapUrl::Template {
            template: template.to_string_lossy(),
            subdomains: table
                .get::<Option<Vec<String>>>("subdomains")
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
        },
        Value::Function(function) => MapUrl::Script {
            function,
            turn: tokio::sync::Mutex::new(()),
            _lua: lua,
        },
        _ => return Err("url must be a string or a function".into()),
    };
    Ok((info, url))
}

/// A Lua state with strings, tables and maths only, plus `http.get`, `now` and `log`.
fn sandbox(http: &HttpEngine, script: &str) -> mlua::Result<Lua> {
    let libs = StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    let globals = lua.globals();
    for unsafe_global in ["dofile", "loadfile", "load", "require", "collectgarbage"] {
        globals.set(unsafe_global, Value::Nil)?;
    }
    globals.set("now", lua.create_function(|_, ()| Ok(unix_now()))?)?;
    let tag = script.to_string();
    globals.set(
        "log",
        lua.create_function(move |_, text: String| {
            log::info!("{tag}: {text}");
            Ok(())
        })?,
    )?;
    let http_table = lua.create_table()?;
    let engine = http.clone();
    http_table.set(
        "get",
        lua.create_async_function(
            move |_, (url, headers): (String, Option<BTreeMap<String, String>>)| {
                let engine = engine.clone();
                async move {
                    let answer = engine.get(&url, &headers.unwrap_or_default()).await;
                    match answer.code {
                        200..=299 => Ok(answer.text()),
                        code => Err(mlua::Error::runtime(format!("{url}: HTTP {code}"))),
                    }
                }
            },
        )?,
    )?;
    globals.set("http", http_table)?;
    lua.load(PRELUDE).set_name("@prelude").exec()?;
    Ok(lua)
}

fn parse_info(table: &Table) -> mlua::Result<MapInfo> {
    let id: String = table.get("id")?;
    let text = |key: &str| -> mlua::Result<String> {
        Ok(table.get::<Option<String>>(key)?.unwrap_or_default())
    };
    let required = |key: &str| -> mlua::Result<String> {
        table
            .get::<Option<String>>(key)?
            .ok_or_else(|| mlua::Error::runtime(format!("`{key}` is required")))
    };
    let map_type = match required("type")?.as_str() {
        "map" => MapType::Map,
        "layer" => MapType::Layer,
        other => return Err(bad("type", other, "map, layer")),
    };
    let format = match required("format")?.as_str() {
        "raster" => MapFormat::Raster,
        "vector" => MapFormat::Vector,
        "dem" => MapFormat::Dem,
        other => return Err(bad("format", other, "raster, vector, dem")),
    };
    let encoding = match text("encoding")?.as_str() {
        "" | "none" => MapEncoding::None,
        "gzip" => MapEncoding::Gzip,
        other => return Err(bad("encoding", other, "none, gzip")),
    };
    Ok(MapInfo {
        map_type,
        name: required("name")?,
        submenu: text("submenu")?,
        tile_size: table.get::<Option<u32>>("tileSize")?.unwrap_or(256),
        attribution: text("attribution")?,
        content: required("content")?,
        format,
        encoding,
        headers: table.get::<Option<_>>("headers")?.unwrap_or_default(),
        style: table.get::<Option<_>>("style")?.unwrap_or_default(),
        inner_id: table.get("innerID")?,
        storage: table
            .get::<Option<String>>("storage")?
            .unwrap_or_else(|| id.clone()),
        id,
    })
}

fn bad(key: &str, value: &str, allowed: &str) -> mlua::Error {
    mlua::Error::runtime(format!("`{key}` is {value:?}, expected one of: {allowed}"))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
