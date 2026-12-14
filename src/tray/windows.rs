//! Win32 notification-area icon. Needs a message pump on the thread that created it,
//! so it runs on the main thread while tokio works on its own threads.

use super::{Actions, ICON_RGBA, ICON_SIZE, OPEN_UI, QUIT, RELOAD_MAPS};
use std::time::Duration;
use tokio::runtime::Runtime;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

const POLL_EVERY: Duration = Duration::from_millis(50);

struct Widgets {
    _tray: TrayIcon,
    open: MenuItem,
    reload: MenuItem,
    quit: MenuItem,
}

/// Blocks until shutdown. Without a tray the server keeps running headless.
pub fn run(runtime: &Runtime, actions: Actions) {
    let widgets = match build(&actions.ui_url) {
        Ok(widgets) => widgets,
        Err(e) => {
            log::warn!("no tray icon: {e}");
            return runtime.block_on(actions.shutdown.cancelled());
        }
    };
    while !actions.shutdown.is_cancelled() {
        pump_messages();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == *widgets.quit.id() {
                actions.shutdown.cancel();
            } else if event.id == *widgets.open.id() {
                actions.open_ui();
            } else if event.id == *widgets.reload.id() {
                (actions.reload_maps)();
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if matches!(event, TrayIconEvent::DoubleClick { .. }) {
                actions.open_ui();
            }
        }
        std::thread::sleep(POLL_EVERY);
    }
}

fn build(ui_url: &str) -> Result<Widgets, String> {
    let open = MenuItem::new(OPEN_UI, true, None);
    let reload = MenuItem::new(RELOAD_MAPS, true, None);
    let quit = MenuItem::new(QUIT, true, None);
    let menu = Menu::new();
    let separator = PredefinedMenuItem::separator();
    menu.append_items(&[&open, &reload, &separator, &quit])
        .map_err(|e| e.to_string())?;
    let icon =
        Icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE).map_err(|e| e.to_string())?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .with_tooltip(format!("Maptorium\n{ui_url}"))
        .build()
        .map_err(|e| e.to_string())?;
    Ok(Widgets {
        _tray: tray,
        open,
        reload,
        quit,
    })
}

fn pump_messages() {
    // SAFETY: plain Win32 message loop on the thread that owns the tray window.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
