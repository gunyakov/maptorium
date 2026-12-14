//! Socket.IO channel to the web UI (src/io.ts): answers its keep-alive `ping`
//! and pushes download statistics (`stat`) whenever they change.

use crate::server::Server;
use socketioxide::SocketIo;
use socketioxide::extract::SocketRef;
use socketioxide::layer::SocketIoLayer;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const STAT_EVERY: Duration = Duration::from_millis(200);

pub fn layer(server: Arc<Server>, shutdown: CancellationToken) -> SocketIoLayer {
    let (layer, io) = SocketIo::new_layer();
    io.ns("/", async |socket: SocketRef| {
        log::info!("User connected. Socket ID: {}", socket.id);
        socket.on("ping", async |socket: SocketRef| {
            let _ = socket.emit("pong", &());
        });
    });
    tokio::spawn(send_stat(io, server, shutdown));
    layer
}

async fn send_stat(io: SocketIo, server: Arc<Server>, shutdown: CancellationToken) {
    let mut stat_old = None;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(STAT_EVERY) => {}
        }
        let stat = server.stat.snapshot();
        if stat_old.as_ref() != Some(&stat) {
            let _ = io.emit("stat", &stat).await;
            stat_old = Some(stat);
        }
    }
}
