//! Socket.IO channel to the web UI (src/io.ts): answers its keep-alive `ping`,
//! pushes download statistics (`stat`) when they change, job progress and GPS events.

use crate::routes::auth::session_token;
use crate::server::Server;
use serde::Serialize;
use serde_json::json;
use socketioxide::SocketIo;
use socketioxide::extract::SocketRef;
use socketioxide::layer::SocketIoLayer;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const STAT_EVERY: Duration = Duration::from_millis(200);

/// Sends events to every connected UI. Silent until the server is listening.
#[derive(Default)]
pub struct Io {
    socket: OnceLock<SocketIo>,
}

impl Io {
    pub async fn send_gps(&self, lat: f64, lng: f64, dir: f64) {
        self.emit("gps.now", &json!({ "lat": lat, "lng": lng, "dir": dir }))
            .await;
    }

    pub async fn send_route_point(&self, lat: f64, lng: f64) {
        self.emit("gps.routepoint", &json!({ "lat": lat, "lng": lng }))
            .await;
    }

    /// A download job's counters, every second while it runs.
    pub async fn send_job_stat(&self, job_id: &str, stat: &impl Serialize) {
        self.emit("stat.job", &json!({ "ID": job_id, "stat": stat }))
            .await;
    }

    pub async fn send_job_start(&self, job_id: &str) {
        self.emit("job.start", &json!({ "jobID": job_id })).await;
    }

    pub async fn send_job_end(&self, job_id: &str) {
        self.emit("job.end", &json!({ "jobID": job_id })).await;
    }

    /// To the user's browser tabs only.
    pub async fn emit_to_user(&self, user_id: i64, event: &'static str, data: &impl Serialize) {
        if let Some(io) = self.socket.get() {
            let _ = io.to(user_room(user_id)).emit(event, data).await;
        }
    }

    async fn emit(&self, event: &'static str, data: &impl Serialize) {
        if let Some(io) = self.socket.get() {
            let _ = io.emit(event, data).await;
        }
    }
}

fn user_room(user_id: i64) -> String {
    format!("user:{user_id}")
}

pub fn layer(server: Arc<Server>, shutdown: CancellationToken) -> SocketIoLayer {
    let (layer, io) = SocketIo::new_layer();
    let users = server.users.clone();
    io.ns("/", async move |socket: SocketRef| {
        log::info!("User connected. Socket ID: {}", socket.id);
        // The session cookie comes with the handshake; the UI reconnects after login.
        let user = session_token(&socket.req_parts().headers).and_then(|t| users.session_user(t));
        if let Some(user) = user {
            socket.join(user_room(user.id));
        }
        socket.on("ping", async |socket: SocketRef| {
            let _ = socket.emit("pong", &());
        });
    });
    let _ = server.io.socket.set(io);
    tokio::spawn(send_stat(server, shutdown));
    layer
}

async fn send_stat(server: Arc<Server>, shutdown: CancellationToken) {
    let mut stat_old = None;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(STAT_EVERY) => {}
        }
        let stat = server.stat.snapshot();
        if stat_old.as_ref() != Some(&stat) {
            server.io.emit("stat", &stat).await;
            stat_old = Some(stat);
        }
    }
}
