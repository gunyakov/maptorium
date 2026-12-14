//! Tray icon. Its menu opens the web UI in the browser, reloads the map
//! scripts, or quits.

use tokio_util::sync::CancellationToken;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::run;

pub const ICON_SIZE: u32 = 32;
/// The app icon scaled to 32×32, raw RGBA.
pub const ICON_RGBA: &[u8] = include_bytes!("../../assets/tray-32.rgba");

pub const OPEN_UI: &str = "Open Maptorium";
pub const RELOAD_MAPS: &str = "Reload maps";
pub const QUIT: &str = "Quit";

/// What the tray menu can do.
#[derive(Clone)]
pub struct Actions {
    pub ui_url: String,
    pub reload_maps: std::sync::Arc<dyn Fn() + Send + Sync>,
    pub shutdown: CancellationToken,
}

impl Actions {
    pub fn open_ui(&self) {
        open_in_browser(&self.ui_url);
    }
}

/// Opens the page in the default browser, without waiting for it.
fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let mut command = {
        let mut c = std::process::Command::new("rundll32.exe");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    match command.spawn() {
        // Reaped on its own thread, so no zombie is left behind.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => log::warn!("cannot open {url}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_one_rgba_pixel_per_square() {
        assert_eq!(ICON_RGBA.len() as u32, ICON_SIZE * ICON_SIZE * 4);
    }
}
