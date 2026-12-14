//! StatusNotifierItem over D-Bus (KDE, XFCE, GNOME with AppIndicator); no GTK needed.

use super::{Actions, ICON_RGBA, ICON_SIZE, OPEN_UI, QUIT, RELOAD_MAPS};
use ksni::TrayMethods;
use tokio::runtime::Runtime;

struct Tray {
    actions: Actions,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        env!("CARGO_PKG_NAME").into()
    }

    fn title(&self) -> String {
        "Maptorium".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.actions.open_ui();
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = ICON_RGBA.to_vec();
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1); // RGBA -> ARGB
        }
        vec![ksni::Icon {
            width: ICON_SIZE as i32,
            height: ICON_SIZE as i32,
            data,
        }]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Maptorium".into(),
            description: self.actions.ui_url.clone(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let item = |label: &str, run: fn(&Actions)| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |tray: &mut Self| run(&tray.actions)),
                ..Default::default()
            }
            .into()
        };
        vec![
            item(OPEN_UI, Actions::open_ui),
            item(RELOAD_MAPS, |a| (a.reload_maps)()),
            ksni::MenuItem::Separator,
            item(QUIT, |a| a.shutdown.cancel()),
        ]
    }
}

/// Blocks until shutdown. Without a tray host the server keeps running headless.
pub fn run(runtime: &Runtime, actions: Actions) {
    let shutdown = actions.shutdown.clone();
    runtime.block_on(async move {
        match (Tray { actions }).spawn().await {
            Ok(handle) => {
                shutdown.cancelled().await;
                handle.shutdown().await;
            }
            Err(e) => {
                log::warn!("no tray icon: {e}");
                shutdown.cancelled().await;
            }
        }
    });
}
