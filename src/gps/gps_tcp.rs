//! NMEA over TCP (gps/gps_tcp.ts), normally from maptorium-gps-gate.
//! Reconnects on its own until stopped.

use super::gps_core::GpsCore;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

const RECONNECT_AFTER: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub struct GpsTcp {
    pub host: String,
    pub port: u16,
}

impl Default for GpsTcp {
    /// maptorium-gps-gate's default TCP output.
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 2947,
        }
    }
}

impl GpsTcp {
    pub async fn run(self, core: Arc<GpsCore>, stop: CancellationToken) {
        let address = format!("{}:{}", self.host, self.port);
        while !stop.is_cancelled() {
            tokio::select! {
                _ = stop.cancelled() => return,
                result = read(&address, &core) => match result {
                    Ok(()) => log::warn!("GPS {address}: connection closed"),
                    Err(e) => log::warn!("GPS {address}: {e}"),
                },
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(RECONNECT_AFTER) => {}
            }
        }
    }
}

async fn read(address: &str, core: &GpsCore) -> std::io::Result<()> {
    let stream = TcpStream::connect(address).await?;
    log::info!("GPS connected to {address}");
    let mut lines = BufReader::new(stream).lines();
    while let Some(line) = lines.next_line().await? {
        core.parse_nmea(&line);
    }
    Ok(())
}
