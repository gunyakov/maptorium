//! Map registry (maps/index.ts). Maps come from `*.lua` scripts, one per
//! file, instead of compiled classes: the installed ones, and the user's own
//! in the data folder's maps folder, which replace installed ones of the same
//! file name (an empty file hides one).

pub mod lua;

use crate::config::{UserConfig, UserConfigStore};
use crate::db::TileStorage;
use crate::http_engine::HttpEngine;
use crate::map::{MapHandler, MapInfoView};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// All maps, in script file name order.
#[derive(Default)]
pub struct Maps {
    arr_maps: Vec<Arc<MapHandler>>,
}

impl Maps {
    /// Loads every script. A broken script is logged and skipped, so one
    /// mistake does not take the other maps down.
    /// `script_dirs` and `style_dirs`: the user's folder first, then the
    /// installed one. A style name found in no style folder is dropped, so the
    /// UI offers only styles it can draw.
    pub fn load(
        script_dirs: &[PathBuf],
        style_dirs: &[PathBuf],
        storage_root: &Path,
        tile_storage: &Arc<TileStorage>,
        http: &HttpEngine,
    ) -> Self {
        let mut maps = Self::default();
        for file in scripts_in(script_dirs) {
            match lua::load_script(&file, http) {
                Ok((mut info, url)) => {
                    info.style = known_styles(&info.id, info.style, style_dirs);
                    let handler = MapHandler::new(
                        info,
                        url,
                        storage_root,
                        tile_storage.clone(),
                        http.clone(),
                    );
                    if let Err(e) = maps.init_map(handler) {
                        log::warn!("{}: {e}", file.display());
                    }
                }
                Err(e) => log::warn!("{}: {e}", file.display()),
            }
        }
        log::info!("{} maps from {script_dirs:?}", maps.arr_maps.len());
        maps
    }

    fn init_map(&mut self, handler: MapHandler) -> Result<(), String> {
        let id = &handler.info().id;
        if self.check_map_handler(id) {
            return Err(format!("map id {id:?} already taken"));
        }
        self.arr_maps.push(Arc::new(handler));
        Ok(())
    }

    pub fn get_map_handler(&self, map_id: &str) -> Option<Arc<MapHandler>> {
        self.arr_maps
            .iter()
            .find(|m| m.info().id == map_id)
            .cloned()
    }

    pub fn check_map_handler(&self, map_id: &str) -> bool {
        self.get_map_handler(map_id).is_some()
    }

    pub fn get_maps_info(&self) -> Vec<MapInfoView> {
        self.arr_maps.iter().map(|m| m.get_info()).collect()
    }

    /// Other maps sharing the same innerID as `map_id` (e.g. the "map" and
    /// "layer" entries of one provider); they share cache folder and API key.
    pub fn get_sibling_map_ids(&self, map_id: &str) -> Vec<String> {
        let Some(inner_id) = self
            .get_map_handler(map_id)
            .and_then(|m| m.info().inner_id.clone())
        else {
            return Vec::new();
        };
        self.arr_maps
            .iter()
            .map(|m| m.info())
            .filter(|info| info.id != map_id && info.inner_id.as_ref() == Some(&inner_id))
            .map(|info| info.id.clone())
            .collect()
    }

    /// Sets the cache folder of a map and its siblings; saves it when `save` is given.
    pub fn set_map_storage_path(
        &self,
        map_id: &str,
        storage_path: &Path,
        save: Option<&UserConfigStore>,
    ) -> Result<bool, String> {
        let Some(handler) = self.get_map_handler(map_id) else {
            return Ok(false);
        };
        if !handler.set_path(storage_path) {
            return Ok(false);
        }
        let mut ids = self.get_sibling_map_ids(map_id);
        for sibling in &ids {
            if let Some(sibling) = self.get_map_handler(sibling) {
                sibling.set_path(storage_path);
            }
        }
        let Some(store) = save else {
            return Ok(true);
        };
        ids.push(map_id.to_string());
        let mut paths = store.user_config().map_storage_paths;
        for id in ids {
            paths.insert(id, storage_path.to_path_buf());
        }
        let value = serde_json::to_value(paths).map_err(|e| e.to_string())?;
        store.set_def_config("mapStoragePaths", value)?;
        Ok(true)
    }

    /// Cache folders and API keys from the user config (applyMapStoragePaths, _updateApiKey).
    pub fn apply_user_config(&self, user_config: &UserConfig) {
        for (map_id, path) in &user_config.map_storage_paths {
            let _ = self.set_map_storage_path(map_id, path, None);
        }
        for (map_id, key) in &user_config.api_keys {
            if let Some(handler) = self.get_map_handler(map_id) {
                handler.set_api_key(key);
            }
        }
    }
}

/// The styles that have a `<name>/style.json` in one of `dirs`, in their order.
fn known_styles(map_id: &str, names: Vec<String>, dirs: &[PathBuf]) -> Vec<String> {
    names
        .into_iter()
        .filter(|name| {
            let one_folder =
                !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..";
            let found = one_folder
                && dirs
                    .iter()
                    .any(|dir| dir.join(name).join("style.json").is_file());
            if !found {
                log::warn!("map {map_id}: style {name:?} not found in {dirs:?}");
            }
            found
        })
        .collect()
}

/// The scripts to load, by file name: the first folder that has a name wins,
/// so the user's copy replaces the installed one; an empty one hides it.
fn scripts_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut chosen: BTreeMap<std::ffi::OsString, PathBuf> = BTreeMap::new();
    for dir in dirs {
        let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
        for path in files.map(|entry| entry.path()) {
            if path.extension().is_some_and(|ext| ext == "lua")
                && let Some(name) = path.file_name()
            {
                chosen.entry(name.to_owned()).or_insert(path);
            }
        }
    }
    chosen
        .into_values()
        .filter(|path| {
            let hidden = std::fs::read_to_string(path).is_ok_and(|text| text.trim().is_empty());
            if hidden {
                log::info!("{}: empty, the map is hidden", path.display());
            }
            !hidden
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServerConfig;
    use std::time::Duration;

    struct Fixture {
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(files: &[(&str, &str)]) -> (Fixture, Maps) {
        let dir = std::env::temp_dir().join(format!("maptorium-maps-{}", fastrand::u64(..)));
        let scripts = dir.join("maps");
        std::fs::create_dir_all(&scripts).unwrap();
        for (name, source) in files {
            std::fs::write(scripts.join(name), source).unwrap();
        }
        let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("share");
        // Without files of its own a test gets the installed maps.
        let mut script_dirs = vec![scripts.clone()];
        if files.is_empty() {
            script_dirs.push(share.join("maps"));
        }
        let tiles = Arc::new(TileStorage::new(false, Duration::from_secs(30)));
        let http = HttpEngine::new(&ServerConfig::default()).unwrap();
        let maps = Maps::load(
            &script_dirs,
            &[scripts.join("styles"), share.join("styles")],
            &dir.join("storage"),
            &tiles,
            &http,
        );
        (Fixture { dir }, maps)
    }

    #[tokio::test]
    async fn every_bundled_script_loads() {
        let (_f, maps) = fixture(&[]);
        let installed = std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("share/maps"))
            .unwrap()
            .count();
        assert_eq!(maps.get_maps_info().len(), installed);
        // Every style a shipped script names is installed.
        let style_of = |id: &str| maps.get_map_handler(id).unwrap().info().style.clone();
        assert_eq!(style_of("maptorium").len(), 9);
        assert_eq!(style_of("maptorium_layer").len(), 9);
        assert_eq!(style_of("arcgisvector"), ["arcgis"]);
        assert_eq!(style_of("opentopomaphillshade"), ["opentopomap-hillshade"]);
        let hybrid = maps.get_map_handler("googlehyb").unwrap();
        assert_eq!(
            hybrid.get_url(3, 5, 6).await.unwrap(),
            "http://mt.google.com/vt/lyrs=h@169000000&hl=ru&zoom=14&x=5&y=6&s=Gali"
        );
    }

    #[tokio::test]
    async fn template_fills_tile_subdomain_and_key() {
        let (_f, maps) = fixture(&[(
            "a.lua",
            r#"return { id = "a", type = "map", name = "A", content = "image/png", format = "raster",
                url = "https://{s}.t/{z}/{x}/{y}?k={key}", subdomains = { "q" } }"#,
        )]);
        let a = maps.get_map_handler("a").unwrap();
        a.set_api_key("K");
        assert_eq!(a.get_url(3, 5, 6).await.unwrap(), "https://q.t/3/5/6?k=K");
    }

    #[tokio::test]
    async fn script_url_uses_cache_and_keeps_values() {
        let (_f, maps) = fixture(&[(
            "b.lua",
            r#"local calls = 0
               return { id = "b", type = "layer", name = "B", content = "image/png", format = "raster",
                 url = function(z, x, y)
                   local v = cache("v", 60, function() calls = calls + 1; return calls end)
                   return ("%d/%d/%d/%d"):format(z, x, y, v)
                 end }"#,
        )]);
        let b = maps.get_map_handler("b").unwrap();
        assert_eq!(b.get_url(3, 5, 6).await.unwrap(), "3/5/6/1");
        assert_eq!(b.get_url(3, 5, 6).await.unwrap(), "3/5/6/1");
    }

    #[test]
    fn broken_scripts_are_skipped_and_files_cannot_be_read() {
        let (_f, maps) = fixture(&[
            (
                "bad_type.lua",
                r#"return { id = "x", type = "photo", name = "X", content = "c", format = "raster", url = "u" }"#,
            ),
            ("reads_files.lua", r#"return dofile("/etc/passwd")"#),
            (
                "good.lua",
                r#"return { id = "g", type = "map", name = "G", content = "c", format = "raster", url = "u" }"#,
            ),
            (
                "duplicate.lua",
                r#"return { id = "g", type = "map", name = "G2", content = "c", format = "raster", url = "u" }"#,
            ),
        ]);
        let names: Vec<_> = maps
            .get_maps_info()
            .into_iter()
            .map(|m| m.info.name)
            .collect();
        assert_eq!(names, ["G2"]);
    }

    #[test]
    fn siblings_share_inner_id_and_cache_folder() {
        let (f, maps) = fixture(&[]);
        assert_eq!(maps.get_sibling_map_ids("mapbox"), ["mapbox_layer"]);
        assert!(maps.get_sibling_map_ids("osm").is_empty());
        let store = UserConfigStore::open(f.dir.join("settings.json"), &[]).unwrap();
        assert!(
            maps.set_map_storage_path("mapbox", &f.dir, Some(&store))
                .unwrap()
        );
        assert_eq!(
            maps.get_map_handler("mapbox_layer").unwrap().get_path(),
            f.dir
        );
        assert_eq!(store.user_config().map_storage_paths["mapbox_layer"], f.dir);
    }

    #[test]
    fn info_has_the_old_json_shape() {
        let (_f, maps) = fixture(&[]);
        let info =
            serde_json::to_value(maps.get_map_handler("mapbox").unwrap().get_info()).unwrap();
        assert_eq!(info["type"], "map");
        assert_eq!(info["tileSize"], 512);
        assert_eq!(info["innerID"], "mapbox");
        assert_eq!(info["style"][0], "bright");
        assert!(info["storagePath"].as_str().unwrap().ends_with("mapbox"));
        assert!(info.get("storage").is_none());
    }

    #[test]
    fn a_style_counts_when_one_of_the_folders_has_it() {
        let dir = std::env::temp_dir().join(format!("maptorium-styles-{}", fastrand::u64(..)));
        let _cleanup = Fixture { dir: dir.clone() };
        let (own, installed) = (dir.join("own"), dir.join("installed"));
        for (root, name) in [(&own, "mine"), (&installed, "bright")] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("style.json"), "{}").unwrap();
        }
        // A folder without style.json is no style.
        std::fs::create_dir_all(installed.join("empty")).unwrap();
        let names = ["bright", "gone", "mine", "empty", "../installed/bright", ""]
            .map(String::from)
            .to_vec();
        assert_eq!(
            known_styles("m", names, &[own, installed]),
            ["bright", "mine"]
        );
    }

    #[test]
    fn the_users_script_replaces_or_hides_the_installed_one() {
        let dir = std::env::temp_dir().join(format!("maptorium-scripts-{}", fastrand::u64(..)));
        let _cleanup = Fixture { dir: dir.clone() };
        let (own, installed) = (dir.join("own"), dir.join("installed"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        for name in ["a.lua", "b.lua", "c.lua", "notes.txt"] {
            std::fs::write(installed.join(name), "return {}").unwrap();
        }
        std::fs::write(own.join("a.lua"), "return { mine = true }").unwrap();
        std::fs::write(own.join("b.lua"), " \n").unwrap();
        std::fs::write(own.join("d.lua"), "return {}").unwrap();
        assert_eq!(
            scripts_in(&[own.clone(), installed.clone()]),
            [
                own.join("a.lua"),
                installed.join("c.lua"),
                own.join("d.lua")
            ]
        );
    }
}
