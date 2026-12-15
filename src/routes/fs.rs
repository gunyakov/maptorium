//! Folder picker for the server's disks (routes/fs.ts): the admin picks a
//! map's cache folder in the UI. Admins only; the router puts the check on.
//!
//! - GET  /fs/current: the folder to open first (the home folder).
//! - POST /fs/list `{ path }`: the folders in `path`; on Windows an empty
//!   path or "/" lists the drives.
//! - POST /fs/create `{ path, name }`: a new folder in `path`.
//! - POST /fs/rename `{ path, newName }`: renames `path` in its folder.
//! - POST /fs/mbtiles `{ path, name }`: a new empty MBTiles file in `path`.
//!
//! Besides folders only MBTiles files are listed: a map's cache is one or the other.

use super::{answer, data};
use crate::db::Layout;
use crate::server::Server;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

const READ_FAILED: &str = "dialog.filesystem_tree.errors.read_folder";
const CREATE_FAILED: &str = "dialog.filesystem_tree.errors.create_folder";
const RENAME_FAILED: &str = "dialog.filesystem_tree.errors.rename_folder";
const MBTILES_FAILED: &str = "dialog.filesystem_tree.errors.create_mbtiles";

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/current", get(current))
        .route("/list", post(list))
        .route("/create", post(create))
        .route("/rename", post(rename))
        .route("/mbtiles", post(mbtiles))
}

#[derive(Debug, PartialEq, Serialize)]
struct Folder {
    name: String,
    path: PathBuf,
    #[serde(rename = "type")]
    kind: &'static str,
}

impl Folder {
    fn new(name: String, path: PathBuf) -> Self {
        Self {
            name,
            path,
            kind: "folder",
        }
    }

    /// A folder, an MBTiles file, or `None` for anything else.
    fn of(entry: &std::fs::DirEntry) -> Option<Self> {
        let path = entry.path();
        let kind = if path.is_dir() {
            "folder"
        } else if Layout::of(&path) == Layout::MbTiles {
            "file"
        } else {
            return None;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        Some(Self { name, path, kind })
    }
}

/// An absolute path from the client with `.` and `..` worked out; `None`
/// for a relative one, which must not end up under the server's own folder.
fn absolute(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw.trim());
    if !path.is_absolute() {
        return None;
    }
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    Some(clean)
}

/// A name for a new or renamed folder: one path part, nothing else.
fn folder_name(raw: &str) -> Option<&str> {
    let name = raw.trim();
    let one_part = !name.contains(['/', '\\']);
    (one_part && !name.is_empty() && name != "." && name != "..").then_some(name)
}

/// Folders, then MBTiles files, each by name ignoring case, the way the tree shows them.
fn folders_in(dir: &Path) -> std::io::Result<Vec<Folder>> {
    let mut folders: Vec<Folder> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| Folder::of(&entry))
        .collect();
    folders.sort_by_cached_key(|folder| {
        let files_last = folder.kind != "folder";
        (files_last, folder.name.to_lowercase(), folder.name.clone())
    });
    Ok(folders)
}

/// Windows has no single root; its tree starts with the drives.
fn drives() -> Vec<Folder> {
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|drive| Path::new(drive).exists())
        .map(|drive| Folder::new(drive.clone(), PathBuf::from(drive)))
        .collect()
}

async fn current() -> Json<Value> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    data(json!({ "path": home }))
}

#[derive(Deserialize)]
struct ListRequest {
    #[serde(default)]
    path: String,
}

async fn list(Json(body): Json<ListRequest>) -> Json<Value> {
    let raw = body.path.trim();
    let root = raw.is_empty() || raw == "/" || raw == "\\";
    if cfg!(windows) && root {
        return data(drives());
    }
    let Some(dir) = absolute(if root { "/" } else { raw }) else {
        return answer("error", READ_FAILED);
    };
    match tokio::task::spawn_blocking(move || folders_in(&dir)).await {
        Ok(Ok(folders)) => data(folders),
        _ => answer("error", READ_FAILED),
    }
}

#[derive(Deserialize)]
struct CreateRequest {
    #[serde(default)]
    path: String,
    #[serde(default)]
    name: String,
}

async fn create(Json(body): Json<CreateRequest>) -> Json<Value> {
    let (Some(parent), Some(name)) = (absolute(&body.path), folder_name(&body.name)) else {
        return answer("error", CREATE_FAILED);
    };
    let path = parent.join(name);
    match tokio::fs::create_dir(&path).await {
        Ok(()) => made(path, "dialog.filesystem_tree.create.title"),
        Err(e) => {
            log::warn!("create folder {}: {e}", path.display());
            answer("error", CREATE_FAILED)
        }
    }
}

#[derive(Deserialize)]
struct RenameRequest {
    #[serde(default)]
    path: String,
    #[serde(default, rename = "newName")]
    new_name: String,
}

async fn rename(Json(body): Json<RenameRequest>) -> Json<Value> {
    let (Some(from), Some(name)) = (absolute(&body.path), folder_name(&body.new_name)) else {
        return answer("error", RENAME_FAILED);
    };
    let Some(parent) = from.parent() else {
        return answer("error", RENAME_FAILED);
    };
    let to = parent.join(name);
    if tokio::fs::try_exists(&to).await.unwrap_or(true) {
        return answer("error", RENAME_FAILED);
    }
    match tokio::fs::rename(&from, &to).await {
        Ok(()) => made(to, "dialog.filesystem_tree.rename.title"),
        Err(e) => {
            log::warn!("rename {}: {e}", from.display());
            answer("error", RENAME_FAILED)
        }
    }
}

/// The new file has the MBTiles tables, so other programs open it at once.
async fn mbtiles(Json(body): Json<CreateRequest>) -> Json<Value> {
    let (Some(parent), Some(name)) = (absolute(&body.path), folder_name(&body.name)) else {
        return answer("error", MBTILES_FAILED);
    };
    let mut path = parent.join(name);
    if Layout::of(&path) != Layout::MbTiles {
        path.set_file_name(format!("{name}.mbtiles"));
    }
    let file = path.clone();
    match tokio::task::spawn_blocking(move || new_mbtiles(&file)).await {
        Ok(Ok(())) => made(path, "dialog.filesystem_tree.mbtiles.title"),
        Ok(Err(e)) => {
            log::warn!("new mbtiles {}: {e}", path.display());
            answer("error", MBTILES_FAILED)
        }
        Err(_) => answer("error", MBTILES_FAILED),
    }
}

fn new_mbtiles(file: &Path) -> Result<(), String> {
    if file.exists() {
        return Err("already there".into());
    }
    let db = rusqlite::Connection::open(file).map_err(|e| e.to_string())?;
    let name = file.file_stem().unwrap_or_default().to_string_lossy();
    crate::db::mbtiles::prepare(&db, &name).map_err(|e| e.to_string())
}

fn made(path: PathBuf, message: &str) -> Json<Value> {
    Json(json!({ "result": "success", "data": { "path": path }, "message": message }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::testing::{call_json, call_with, fixture};
    use axum::http::StatusCode;

    #[test]
    fn only_absolute_paths_pass_with_dots_worked_out() {
        assert_eq!(absolute("relative/dir"), None);
        assert_eq!(absolute(""), None);
        #[cfg(unix)]
        assert_eq!(absolute(" /a/./b/../c "), Some(PathBuf::from("/a/c")));
    }

    #[test]
    fn a_folder_name_is_one_path_part() {
        assert_eq!(folder_name(" tiles "), Some("tiles"));
        for bad in ["", "  ", ".", "..", "a/b", "a\\b"] {
            assert_eq!(folder_name(bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn an_admin_lists_makes_and_renames_folders() {
        let f = fixture();
        let root = f.dir.join("picker");
        std::fs::create_dir_all(root.join("beta")).unwrap();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::write(root.join("file.txt"), "x").unwrap();
        std::fs::write(root.join("Old.MBTiles"), "").unwrap();
        let s = &f.server;

        let listed = call_json(s, "POST", "/fs/list", json!({ "path": root })).await;
        let names: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Alpha", "beta", "Old.MBTiles"]);
        assert_eq!(listed["data"][0]["type"], "folder");
        assert_eq!(listed["data"][2]["type"], "file");

        let file = call_json(
            s,
            "POST",
            "/fs/mbtiles",
            json!({ "path": root, "name": "osm" }),
        )
        .await;
        assert_eq!(file["data"]["path"], json!(root.join("osm.mbtiles")));
        let tiles = crate::db::TileStorage::new(true, std::time::Duration::ZERO);
        assert_eq!(
            tiles.get_tile(1, 0, 0, &root.join("osm.mbtiles"), true),
            Ok(None)
        );
        let twice = call_json(
            s,
            "POST",
            "/fs/mbtiles",
            json!({ "path": root, "name": "osm.mbtiles" }),
        )
        .await;
        assert_eq!(twice["message"], MBTILES_FAILED);

        let made = call_json(
            s,
            "POST",
            "/fs/create",
            json!({ "path": root, "name": "cache" }),
        )
        .await;
        assert_eq!(made["result"], "success");
        assert!(root.join("cache").is_dir());
        let again = call_json(
            s,
            "POST",
            "/fs/create",
            json!({ "path": root, "name": "cache" }),
        )
        .await;
        assert_eq!(again["message"], CREATE_FAILED);

        let from = root.join("cache");
        let renamed = call_json(
            s,
            "POST",
            "/fs/rename",
            json!({ "path": from, "newName": "osm" }),
        )
        .await;
        assert_eq!(renamed["data"]["path"], json!(root.join("osm")));
        assert!(root.join("osm").is_dir() && !from.exists());
        // Renaming onto a folder that is there would replace it on some systems.
        let onto = call_json(
            s,
            "POST",
            "/fs/rename",
            json!({ "path": root.join("osm"), "newName": "beta" }),
        )
        .await;
        assert_eq!(onto["message"], RENAME_FAILED);
        assert!(root.join("osm").is_dir());

        let missing = call_json(s, "POST", "/fs/list", json!({ "path": root.join("none") })).await;
        assert_eq!(missing["message"], READ_FAILED);
        let relative = call_json(s, "POST", "/fs/list", json!({ "path": "picker" })).await;
        assert_eq!(relative["message"], READ_FAILED);
        let home = call_json(s, "GET", "/fs/current", Value::Null).await;
        assert!(home["data"]["path"].is_string());
    }

    #[tokio::test]
    async fn only_admins_see_the_disks() {
        let f = fixture();
        let anna = f.session("anna", false);
        let body = json!({ "path": "/" });
        let (status, _, _) = call_with(&f.server, "POST", "/fs/list", body.clone(), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = call_with(&f.server, "POST", "/fs/list", body, Some(&anna)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) =
            call_with(&f.server, "GET", "/fs/current", Value::Null, Some(&anna)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
