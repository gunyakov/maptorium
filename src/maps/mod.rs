//! Map registry (maps/index.ts). Maps come from `*.lua` scripts in the maps
//! folder, one per file, instead of compiled classes.

pub mod lua;

use crate::config::{UserConfig, UserConfigStore};
use crate::db::TileStorage;
use crate::http_engine::HttpEngine;
use crate::map::{MapHandler, MapInfoView};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Shipped scripts, written to the maps folder when it does not exist yet.
const BUNDLED: &[(&str, &str)] = &[
    (
        "arcgis_elevation.lua",
        include_str!("../../maps/arcgis_elevation.lua"),
    ),
    ("arcgis_sat.lua", include_str!("../../maps/arcgis_sat.lua")),
    (
        "arcgis_vector.lua",
        include_str!("../../maps/arcgis_vector.lua"),
    ),
    (
        "garmin_marine.lua",
        include_str!("../../maps/garmin_marine.lua"),
    ),
    ("google.lua", include_str!("../../maps/google.lua")),
    (
        "google_hybrid_gb.lua",
        include_str!("../../maps/google_hybrid_gb.lua"),
    ),
    (
        "google_hybrid_ru.lua",
        include_str!("../../maps/google_hybrid_ru.lua"),
    ),
    (
        "google_topo.lua",
        include_str!("../../maps/google_topo.lua"),
    ),
    ("mapbox.lua", include_str!("../../maps/mapbox.lua")),
    ("mapbox3d.lua", include_str!("../../maps/mapbox3d.lua")),
    (
        "mapbox_hillshade.lua",
        include_str!("../../maps/mapbox_hillshade.lua"),
    ),
    (
        "mapbox_layer.lua",
        include_str!("../../maps/mapbox_layer.lua"),
    ),
    (
        "mapbox_terrain.lua",
        include_str!("../../maps/mapbox_terrain.lua"),
    ),
    ("maptorium.lua", include_str!("../../maps/maptorium.lua")),
    (
        "maptorium_layer.lua",
        include_str!("../../maps/maptorium_layer.lua"),
    ),
    ("navionics.lua", include_str!("../../maps/navionics.lua")),
    (
        "opentopo_colorrelief.lua",
        include_str!("../../maps/opentopo_colorrelief.lua"),
    ),
    (
        "opentopo_hillshade.lua",
        include_str!("../../maps/opentopo_hillshade.lua"),
    ),
    (
        "opentopo_raster.lua",
        include_str!("../../maps/opentopo_raster.lua"),
    ),
    (
        "opentopo_vector.lua",
        include_str!("../../maps/opentopo_vector.lua"),
    ),
    ("osm.lua", include_str!("../../maps/osm.lua")),
    ("osm_marine.lua", include_str!("../../maps/osm_marine.lua")),
    ("yandex.lua", include_str!("../../maps/yandex.lua")),
    (
        "yandex_hybrid.lua",
        include_str!("../../maps/yandex_hybrid.lua"),
    ),
];

/// All maps, in script file name order.
#[derive(Default)]
pub struct Maps {
    arr_maps: Vec<Arc<MapHandler>>,
}

impl Maps {
    /// Loads every script. A broken script is logged and skipped, so one
    /// mistake does not take the other maps down.
    /// `style_dirs`: where the styles the scripts name are looked for; a
    /// name found in none of them is dropped, so the UI offers only styles it can draw.
    pub fn load(
        dir: &Path,
        style_dirs: &[PathBuf],
        storage_root: &Path,
        tile_storage: &Arc<TileStorage>,
        http: &HttpEngine,
    ) -> Self {
        let mut maps = Self::default();
        for file in scripts_in(dir) {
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
        log::info!("{} maps from {}", maps.arr_maps.len(), dir.display());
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

/// Writes the shipped scripts on first start. Later the folder is the user's:
/// deleted or edited scripts stay that way.
pub fn seed(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, source) in BUNDLED {
        let path = dir.join(name);
        std::fs::write(&path, source).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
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

fn scripts_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lua"))
        .collect();
    files.sort();
    files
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
        if files.is_empty() {
            seed(&scripts).unwrap();
        } else {
            std::fs::create_dir_all(&scripts).unwrap();
            for (name, source) in files {
                std::fs::write(scripts.join(name), source).unwrap();
            }
        }
        let tiles = Arc::new(TileStorage::new(false, Duration::from_secs(30)));
        let http = HttpEngine::new(&ServerConfig::default()).unwrap();
        let installed = Path::new(env!("CARGO_MANIFEST_DIR")).join("share/styles");
        let maps = Maps::load(
            &scripts,
            &[scripts.join("styles"), installed],
            &dir.join("storage"),
            &tiles,
            &http,
        );
        (Fixture { dir }, maps)
    }

    #[tokio::test]
    async fn every_bundled_script_loads() {
        let (_f, maps) = fixture(&[]);
        assert_eq!(maps.get_maps_info().len(), BUNDLED.len());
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
}
