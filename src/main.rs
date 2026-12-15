// Release builds on Windows run without a console window; the server lives in the tray.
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
mod poi;
mod proxy;
mod routes;
mod server;
mod statistics;
mod tiles_list;
#[cfg(any(target_os = "linux", windows))]
mod tray;
mod user_styles;
mod users;

use crate::config::{Paths, UserConfigStore};
use crate::server::Server;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage: maptorium [--data DIR] [--no-tray]";

struct Args {
    data_dir: PathBuf,
    tray: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        data_dir: config::default_data_dir(),
        tray: true,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data" => parsed.data_dir = args.next().ok_or(USAGE)?.into(),
            "--no-tray" => parsed.tray = false,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn"),
    )
    .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse_args(std::env::args().skip(1))?;
    let config = config::load_or_create(&Paths::server_config(&args.data_dir))?;
    let paths = Paths::resolve(&args.data_dir, &config.paths);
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
    let serving = runtime.spawn(serve(bind, server.clone(), shutdown.clone()));
    if args.tray {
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
fn show_tray(_: &Runtime, _: &Arc<Server>, _: std::net::SocketAddr, _: CancellationToken) {}

/// Serves until shutdown (signal, tray Quit or a listen failure).
async fn serve(
    bind: std::net::SocketAddr,
    server: Arc<Server>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let on_signal = shutdown.clone();
    tokio::spawn(async move {
        stop_signal().await;
        on_signal.cancel();
    });
    let served = server::start(bind, server, shutdown.clone()).await;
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

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_data_folder_and_no_tray() {
        let parsed = args(&["--no-tray", "--data", "/tmp/m"]).unwrap();
        assert!(!parsed.tray);
        assert_eq!(parsed.data_dir, PathBuf::from("/tmp/m"));
    }

    #[test]
    fn rejects_unknown_and_incomplete_arguments() {
        assert!(args(&["--data"]).is_err());
        assert!(args(&["--verbose"]).is_err());
    }
}
