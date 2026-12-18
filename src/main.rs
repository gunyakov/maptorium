// Release builds on Windows run without a console window: a splash, then the tray.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Maptorium: offline map tile server with a web UI, sitting in the tray.

mod app_database;
mod cached_map;
mod config;
mod contour;
mod db;
mod downloader;
mod enums;
mod generator;
mod gps;
mod http_engine;
mod io;
mod job_manager;
mod map;
mod maps;
mod platform;
mod poi;
mod proxy;
mod routes;
mod server;
#[cfg(any(target_os = "linux", windows))]
mod splash;
mod statistics;
mod tiles_list;
#[cfg(any(target_os = "linux", windows))]
mod tray;
mod user_styles;
mod users;

use crate::config::{Paths, UserConfigStore};
use crate::server::Server;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage: maptorium [--data DIR] [--headless]

  --data DIR   the data folder; by default %APPDATA%\\Maptorium on Windows,
               ~/.config/Maptorium on Linux
  --headless   no splash and no tray icon, the log in the console: a server for a
               machine without a screen. On Linux it is also the way without
               DISPLAY and WAYLAND_DISPLAY. Ctrl+C or SIGTERM stops it.
  --help       this text";

enum Command {
    Help,
    Serve(Args),
}

struct Args {
    data_dir: PathBuf,
    headless: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut parsed = Args {
        data_dir: config::default_data_dir(),
        headless: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data" => parsed.data_dir = args.next().ok_or(USAGE)?.into(),
            // --no-tray is the older name.
            "--headless" | "--no-tray" => parsed.headless = true,
            "--help" | "-h" => return Ok(Command::Help),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Command::Serve(parsed))
}

/// A server reached over ssh has no screen for a splash or a tray icon.
fn has_screen(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    !cfg!(target_os = "linux")
        || ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|name| var(name).is_some_and(|value| !value.is_empty()))
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Command::Serve(args)) => args,
        Ok(Command::Help) => {
            platform::attach_console();
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(usage) => {
            platform::attach_console();
            eprintln!("{usage}");
            return ExitCode::from(2);
        }
    };
    let headless = args.headless || !has_screen(|name| std::env::var_os(name));
    if headless {
        platform::attach_console();
    }
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn"),
    )
    .init();
    if headless && !args.headless {
        log::info!("no screen: running headless");
    }
    match run(&args.data_dir, headless) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            if !headless {
                platform::tell_failure(&e);
            }
            ExitCode::FAILURE
        }
    }
}

fn run(data_dir: &Path, headless: bool) -> Result<(), String> {
    // Seen until the server listens, or until a failure ends the start.
    let splash = if headless { None } else { splash::show() };
    let config = config::load_or_create(&Paths::server_config(data_dir))?;
    let paths = Paths::resolve(data_dir, &config.paths);
    log::info!("data folder: {}", paths.data.display());
    if !paths.ui.join("index.html").exists() {
        log::warn!("no web UI in {}", paths.ui.display());
    }
    if !paths.share.join("maps").is_dir() {
        log::warn!(
            "no installed maps in {}",
            paths.share.join("maps").display()
        );
    }
    // Where the user's own scripts and styles go.
    let own_styles = paths.maps.join("styles");
    std::fs::create_dir_all(&own_styles).map_err(|e| format!("{}: {e}", own_styles.display()))?;
    let user_config =
        UserConfigStore::open(paths.user_config(), std::slice::from_ref(&paths.data))?;
    let server = Arc::new(Server::new(paths, &config, user_config)?);

    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    // Map scripts and the GPS service need the runtime to start.
    runtime.block_on(async { server.prepare() });
    let shutdown = CancellationToken::new();
    let bind = config.service.bind();
    let listener = runtime.block_on(server::listen(bind))?;
    drop(splash);
    let serving = runtime.spawn(serve(listener, server.clone(), shutdown.clone()));
    if !headless {
        show_tray(&runtime, &server, bind, shutdown.clone());
    }
    runtime.block_on(serving).map_err(|e| e.to_string())?
}

#[cfg(any(target_os = "linux", windows))]
fn show_tray(
    runtime: &Runtime,
    state: &Arc<Server>,
    bind: std::net::SocketAddr,
    shutdown: CancellationToken,
) {
    let reload = state.clone();
    let handle = runtime.handle().clone();
    let actions = tray::Actions {
        ui_url: format!("http://{}/", server::ui_address(bind)),
        reload_maps: Arc::new(move || {
            let state = reload.clone();
            handle.spawn(async move { state.reload_maps() });
        }),
        shutdown,
    };
    tray::run(runtime, actions);
}

#[cfg(not(any(target_os = "linux", windows)))]
mod splash {
    pub fn show() -> Option<()> {
        None
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn show_tray(_: &Runtime, _: &Arc<Server>, _: std::net::SocketAddr, _: CancellationToken) {}

/// Serves until shutdown (signal, tray Quit or a listen failure).
async fn serve(
    listener: tokio::net::TcpListener,
    server: Arc<Server>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let on_signal = shutdown.clone();
    tokio::spawn(async move {
        stop_signal().await;
        on_signal.cancel();
    });
    let served = server::start(listener, server, shutdown.clone()).await;
    shutdown.cancel();
    log::info!("stopped");
    served
}

/// Ctrl+C everywhere, plus SIGTERM on Unix so `kill` and systemd stop cleanly.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Command, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    fn serve(list: &[&str]) -> Args {
        match args(list) {
            Ok(Command::Serve(args)) => args,
            _ => panic!("{list:?} is not a start"),
        }
    }

    #[test]
    fn parses_data_folder_and_headless() {
        let parsed = serve(&["--headless", "--data", "/tmp/m"]);
        assert!(parsed.headless);
        assert_eq!(parsed.data_dir, PathBuf::from("/tmp/m"));
        assert!(!serve(&[]).headless);
        assert!(serve(&["--no-tray"]).headless);
    }

    #[test]
    fn help_is_asked_for() {
        assert!(matches!(
            args(&["--data", "x", "--help"]),
            Ok(Command::Help)
        ));
    }

    #[test]
    fn rejects_unknown_and_incomplete_arguments() {
        assert!(args(&["--data"]).is_err());
        assert!(args(&["--verbose"]).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_has_a_screen_only_with_a_display() {
        let with = |set: &'static [(&str, &str)]| {
            has_screen(move |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()))
        };
        assert!(!with(&[]));
        assert!(!with(&[("DISPLAY", "")]));
        assert!(with(&[("DISPLAY", ":0")]));
        assert!(with(&[("WAYLAND_DISPLAY", "wayland-0")]));
    }
}
