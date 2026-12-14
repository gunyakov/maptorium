//! Configuration (config/index.ts): the server's own settings (`config.rs`) and
//! the UI's user config (`settings.json`, served by `/core/default`).
//!
//! The UI owns the user config's shape. The server reads only the keys it acts
//! on (download mode, API keys, cache folders per map) and keeps the rest as is.

#[allow(clippy::module_inception)]
mod config;

pub use config::{Paths, ServerConfig, default_data_dir, load_or_create, write_json};

use crate::enums::DownloadMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::RwLock;

const DEFAULT_USER_CONFIG: &str = include_str!("../../assets/settings.default.json");

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UserConfig {
    #[serde(default)]
    pub mode: DownloadMode,
    #[serde(default, rename = "apiKeys")]
    pub api_keys: BTreeMap<String, String>,
    #[serde(default, rename = "mapStoragePaths")]
    pub map_storage_paths: BTreeMap<String, PathBuf>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl UserConfig {
    /// Applies a partial update from the UI: each top-level key replaces the
    /// stored one, except `apiKeys`, which is merged key by key.
    pub fn merged(&self, patch: Map<String, Value>) -> Result<UserConfig, String> {
        let mut whole = match serde_json::to_value(self).map_err(|e| e.to_string())? {
            Value::Object(map) => map,
            _ => unreachable!("user config serializes to an object"),
        };
        for (key, value) in patch {
            match (key.as_str(), whole.get_mut(&key), value) {
                ("apiKeys", Some(Value::Object(stored)), Value::Object(added)) => {
                    stored.extend(added)
                }
                (_, _, value) => {
                    whole.insert(key, value);
                }
            }
        }
        serde_json::from_value(Value::Object(whole)).map_err(|e| e.to_string())
    }
}

/// The user config file and its current contents. Every change is saved
/// before it becomes visible, so memory and disk never disagree.
pub struct UserConfigStore {
    path: PathBuf,
    current: RwLock<UserConfig>,
}

impl UserConfigStore {
    /// Reads the user config (prepareConfig). On first start takes the old
    /// Electron app's `config.user.json` from `legacy_dirs` if there is one.
    pub fn open(path: PathBuf, legacy_dirs: &[PathBuf]) -> Result<Self, String> {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => first_user_config(legacy_dirs),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let user_config: UserConfig =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        write_json(&path, &user_config)?;
        Ok(Self {
            path,
            current: RwLock::new(user_config),
        })
    }

    pub fn user_config(&self) -> UserConfig {
        self.current.read().expect("user config lock").clone()
    }

    /// Replaces several keys at once (`POST /core/default`).
    pub fn set_def_config_many(&self, patch: Map<String, Value>) -> Result<(), String> {
        self.change(|current| current.merged(patch))
    }

    /// Replaces one key and saves (setDefConfig).
    pub fn set_def_config(&self, key: &str, value: Value) -> Result<(), String> {
        let mut patch = Map::new();
        patch.insert(key.into(), value);
        self.set_def_config_many(patch)
    }

    /// Runs `change` on a copy, saves the copy (saveDefConfig), then makes it current.
    fn change(
        &self,
        change: impl FnOnce(&UserConfig) -> Result<UserConfig, String>,
    ) -> Result<(), String> {
        let mut current = self.current.write().expect("user config lock");
        let next = change(&current)?;
        write_json(&self.path, &next)?;
        *current = next;
        Ok(())
    }
}

fn first_user_config(legacy_dirs: &[PathBuf]) -> String {
    for dir in legacy_dirs {
        let old = dir.join("config.user.json");
        if let Ok(text) = std::fs::read_to_string(&old) {
            log::info!("user config taken from {}", old.display());
            return text;
        }
    }
    DEFAULT_USER_CONFIG.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn patch(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("maptorium-{tag}-{}", fastrand::u64(..)))
    }

    #[test]
    fn defaults_parse_and_keep_ui_keys() {
        let config: UserConfig = serde_json::from_str(DEFAULT_USER_CONFIG).unwrap();
        assert_eq!(config.mode, DownloadMode::Enable);
        assert_eq!(config.rest["map"], json!("googlesat"));
    }

    #[test]
    fn merge_replaces_keys_and_merges_api_keys() {
        let mut config = UserConfig::default();
        config.api_keys.insert("mapbox".into(), "old".into());
        config.api_keys.insert("maptorium".into(), "kept".into());
        let next = config
            .merged(patch(
                json!({"zoom": 7, "mode": "force", "apiKeys": {"mapbox": "new"}}),
            ))
            .unwrap();
        assert_eq!(next.mode, DownloadMode::Force);
        assert_eq!(next.rest["zoom"], json!(7));
        assert_eq!(next.api_keys["mapbox"], "new");
        assert_eq!(next.api_keys["maptorium"], "kept");
    }

    #[test]
    fn merge_rejects_an_unknown_mode() {
        let error = UserConfig::default().merged(patch(json!({"mode": "sometimes"})));
        assert!(error.is_err());
    }

    #[test]
    fn store_saves_before_showing_and_reopens_the_same() {
        let dir = temp_dir("set");
        let path = dir.join("settings.json");
        let store = UserConfigStore::open(path.clone(), &[]).unwrap();
        store.set_def_config("zoom", json!(9)).unwrap();
        let reopened = UserConfigStore::open(path, &[]).unwrap();
        assert_eq!(reopened.user_config().rest["zoom"], json!(9));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn first_start_takes_the_old_electron_config() {
        let dir = temp_dir("old");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.user.json"),
            r#"{"mode":"disable","zoom":3}"#,
        )
        .unwrap();
        let store =
            UserConfigStore::open(dir.join("settings.json"), std::slice::from_ref(&dir)).unwrap();
        assert_eq!(store.user_config().mode, DownloadMode::Disable);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
