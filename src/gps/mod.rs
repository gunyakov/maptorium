//! GPS service (gps/gps.ts). Reads NMEA over TCP only: serial ports and other
//! sources are maptorium-gps-gate's job, and the gate shares them over TCP.

mod gps_core;
mod gps_tcp;
mod nmea;

pub use gps_core::GpsNow;

use crate::config::UserConfig;
use crate::io::Io;
use crate::poi::{GpsCoords, PoiHandler};
use gps_core::GpsCore;
use gps_tcp::GpsTcp;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

pub struct Gps {
    core: Arc<GpsCore>,
    tcp: Mutex<GpsTcp>,
    /// Set while the service runs.
    running: Mutex<Option<CancellationToken>>,
}

impl Gps {
    pub fn new(poi: Arc<PoiHandler>, io: Arc<Io>) -> Self {
        Self {
            core: Arc::new(GpsCore::new(poi, io)),
            tcp: Mutex::new(GpsTcp::default()),
            running: Mutex::new(None),
        }
    }

    /// Applies `gpsServer` from the UI (`{ type, host, port }`). Only `tcp`
    /// is read here; a running service reconnects to the new address.
    pub fn config(&self, gps_server: &Value) {
        let kind = gps_server["type"].as_str().unwrap_or("tcp");
        if kind != "tcp" {
            log::warn!(
                "GPS type {kind:?}: only tcp is supported; use maptorium-gps-gate for {kind}"
            );
        }
        let mut next = GpsTcp::default();
        if let Some(host) = gps_server["host"].as_str().filter(|h| !h.trim().is_empty()) {
            next.host = host.trim().into();
        }
        if let Some(port) = port_of(&gps_server["port"]) {
            next.port = port;
        }
        let changed = {
            let mut tcp = self.tcp.lock().expect("gps lock");
            let changed = *tcp != next;
            *tcp = next;
            changed
        };
        if changed && self.enable() {
            self.stop();
            self.start();
        }
    }

    /// What prepareConfig did at start: address, recording, sample rate, autostart.
    pub fn apply_user_config(&self, user_config: &UserConfig) {
        let rest = &user_config.rest;
        if let Some(gps_server) = rest.get("gpsServer") {
            self.config(gps_server);
        }
        if rest.get("recordRoute") == Some(&Value::Bool(false)) {
            self.core.stop_record();
        }
        if let Some(seconds) = rest
            .get("gpsSampleTime")
            .and_then(Value::as_u64)
            .filter(|s| *s > 0)
        {
            self.core.sample_rate(seconds);
        }
        if rest.get("gpsServiceRun") == Some(&Value::Bool(true)) {
            self.start();
        }
    }

    /// Starts reading and the service loop; a no-op when running.
    pub fn start(&self) {
        let mut running = self.running.lock().expect("gps lock");
        if running.is_some() {
            return;
        }
        let stop = CancellationToken::new();
        let tcp = self.tcp.lock().expect("gps lock").clone();
        tokio::spawn(tcp.run(self.core.clone(), stop.clone()));
        tokio::spawn(self.core.clone().service(stop.clone()));
        *running = Some(stop);
    }

    pub fn stop(&self) {
        if let Some(stop) = self.running.lock().expect("gps lock").take() {
            stop.cancel();
        }
    }

    pub fn enable(&self) -> bool {
        self.running.lock().expect("gps lock").is_some()
    }

    pub fn now(&self) -> GpsNow {
        self.core.now()
    }

    pub fn get_last_point(&self) -> GpsCoords {
        self.core.get_last_point()
    }

    pub fn start_record(&self) {
        self.core.start_record()
    }

    pub fn stop_record(&self) {
        self.core.stop_record()
    }

    pub fn sample_rate(&self, seconds: u64) {
        self.core.sample_rate(seconds)
    }
}

/// The UI sends the port as a number or as text.
fn port_of(value: &Value) -> Option<u16> {
    match value {
        Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|port| *port > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::AppDatabase;
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    fn gps() -> (Arc<PoiHandler>, Gps) {
        let io = Arc::new(Io::default());
        let poi = Arc::new(PoiHandler::new(
            Arc::new(AppDatabase::in_memory()),
            io.clone(),
        ));
        (poi.clone(), Gps::new(poi, io))
    }

    #[test]
    fn port_comes_as_number_or_text() {
        assert_eq!(port_of(&json!(9010)), Some(9010));
        assert_eq!(port_of(&json!(" 2947 ")), Some(2947));
        assert_eq!(port_of(&json!("")), None);
        assert_eq!(port_of(&json!(70000)), None);
    }

    #[tokio::test]
    async fn reads_position_from_a_tcp_nmea_source() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let rmc = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";
            client.write_all(rmc.as_bytes()).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let (_poi, gps) = gps();
        gps.config(&json!({ "type": "tcp", "host": "127.0.0.1", "port": port }));
        gps.start();
        assert!(gps.enable());
        for _ in 0..50 {
            if gps.now().lat != 0.0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!((gps.now().lat - 48.1173).abs() < 1e-4);
        gps.stop();
        assert!(!gps.enable());
    }
}
