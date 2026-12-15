//! Server settings (config/config.ts), kept in `server.json` in the data folder.
//! Sections and key names follow the old `config.ts`; `paths` is new.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub service: Service,
    pub db: Db,
    pub network: Network,
    pub paths: PathsConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Service {
    /// `0.0.0.0`: reachable from the local network. A change takes effect after restart.
    pub host: IpAddr,
    pub port: u16,
    /// Tiles a download job fetches at the same time.
    pub threads: usize,
}

impl Default for Service {
    fn default() -> Self {
        Self {
            host: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port: 9009,
            threads: 4,
        }
    }
}

impl Service {
    pub fn bind(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "PascalCase")]
pub struct Db {
    /// Never write any tile to the cache.
    pub read_only: bool,
    /// Seconds a cache file stays open after its last use.
    pub open_time: u64,
}

impl Default for Db {
    fn default() -> Self {
        Self {
            read_only: false,
            open_time: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    pub request: Request,
    /// Carries every request to tile sources; a download job may name its own.
    pub proxy: crate::proxy::ProxySettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub user_agent: String,
    /// Milliseconds.
    pub timeout: u64,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            user_agent: "Mozilla/5.0 (X11; Linux x86_64; rv:134.0) Gecko/20100101 Firefox/134.0"
                .into(),
            timeout: 30000,
        }
    }
}

/// Empty entries fall back to the defaults described in [`Paths`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PathsConfig {
    pub ui: Option<PathBuf>,
    pub maps: Option<PathBuf>,
    pub storage: Option<PathBuf>,
    pub share: Option<PathBuf>,
}

/// Folders the server works with, resolved once at start.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `%APPDATA%\Maptorium` or `~/.config/Maptorium`.
    pub data: PathBuf,
    /// What the package installs: map styles, fonts and the built UI.
    /// Default: `../share/maptorium` from the executable when there is one
    /// (deb, rpm), else the executable's folder (Windows installer, portable).
    pub share: PathBuf,
    /// Built web UI. Default: `public_html` in `share`.
    pub ui: PathBuf,
    /// The user's own map scripts and styles. Default: `maps` in the data folder.
    pub maps: PathBuf,
    /// Cache root for maps without their own folder. Default: `storage` in the data folder.
    pub storage: PathBuf,
}

impl Paths {
    pub fn resolve(data: &Path, config: &PathsConfig) -> Self {
        let next_to_exe = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let share = config
            .share
            .clone()
            .unwrap_or_else(|| installed_share(&next_to_exe));
        Self {
            data: data.to_path_buf(),
            ui: config
                .ui
                .clone()
                .unwrap_or_else(|| share.join("public_html")),
            maps: config.maps.clone().unwrap_or_else(|| data.join("maps")),
            storage: config
                .storage
                .clone()
                .unwrap_or_else(|| data.join("storage")),
            share,
        }
    }

    /// Where map scripts are looked for: the user's maps folder, then the installed `maps`.
    pub fn script_dirs(&self) -> [PathBuf; 2] {
        [self.maps.clone(), self.share.join("maps")]
    }

    /// Where map styles are looked for, the user's own first:
    /// `styles` in the maps folder, then the installed ones.
    pub fn style_dirs(&self) -> [PathBuf; 2] {
        [self.maps.join("styles"), self.share.join("styles")]
    }

    /// Where label fonts are looked for: `fonts` in the data folder, then the installed ones.
    pub fn font_dirs(&self) -> [PathBuf; 2] {
        [self.data.join("fonts"), self.share.join("fonts")]
    }

    pub fn server_config(data: &Path) -> PathBuf {
        data.join("server.json")
    }

    pub fn user_config(&self) -> PathBuf {
        self.data.join("settings.json")
    }
}

/// `/usr/bin/maptorium` → `/usr/share/maptorium`; elsewhere the executable's folder.
fn installed_share(exe_dir: &Path) -> PathBuf {
    exe_dir
        .parent()
        .map(|prefix| prefix.join("share").join("maptorium"))
        .filter(|share| share.is_dir())
        .unwrap_or_else(|| exe_dir.to_path_buf())
}

pub fn default_data_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Maptorium")
}

/// Reads `server.json`, or writes the defaults there on first start.
pub fn load_or_create(path: &Path) -> Result<ServerConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let config = ServerConfig::default();
            write_json(path, &config)?;
            Ok(config)
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes through a temporary file and a rename, so a crash never leaves half a file.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, text).map_err(fail)?;
    std::fs::rename(&temp, path).map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_start_writes_defaults_and_reads_them_back() {
        let dir = std::env::temp_dir().join(format!("maptorium-cfg-{}", fastrand::u64(..)));
        let path = dir.join("server.json");
        let created = load_or_create(&path).unwrap();
        assert_eq!(created, ServerConfig::default());
        assert_eq!(load_or_create(&path).unwrap(), created);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"ReadOnly\"") && text.contains("\"userAgent\""));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_folders_resolve_inside_the_data_folder() {
        let paths = Paths::resolve(Path::new("/data"), &PathsConfig::default());
        assert_eq!(paths.maps, Path::new("/data/maps"));
        assert_eq!(paths.storage, Path::new("/data/storage"));
        assert!(paths.ui.ends_with("public_html"));
    }
}
