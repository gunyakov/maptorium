//! GPS state and service loop (gps/gps_core.ts): keeps the current position,
//! tells the UI when it moves and records a route point every sample period.

use super::nmea;
use crate::io::Io;
use crate::poi::{GpsCoords, PoiHandler};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpsNow {
    pub lat: f64,
    pub lng: f64,
    pub dir: f64,
}

pub struct GpsCore {
    now: Mutex<GpsNow>,
    last_point: Mutex<GpsCoords>,
    record: AtomicBool,
    sample_rate: Mutex<Duration>,
    poi: Arc<PoiHandler>,
    io: Arc<Io>,
}

impl GpsCore {
    pub fn new(poi: Arc<PoiHandler>, io: Arc<Io>) -> Self {
        Self {
            now: Mutex::new(GpsNow::default()),
            last_point: Mutex::new(GpsCoords { lat: 0.0, lng: 0.0 }),
            record: AtomicBool::new(true),
            sample_rate: Mutex::new(Duration::from_secs(60)),
            poi,
            io,
        }
    }

    pub fn now(&self) -> GpsNow {
        *self.now.lock().expect("gps lock")
    }

    /// Takes the position from one NMEA line; other lines are ignored.
    pub fn parse_nmea(&self, line: &str) {
        let Some(position) = nmea::parse(line) else {
            return;
        };
        let mut now = self.now.lock().expect("gps lock");
        now.lat = position.lat;
        now.lng = position.lng;
        if let Some(course) = position.course {
            now.dir = course;
        }
    }

    pub fn start_record(&self) {
        self.record.store(true, Ordering::Relaxed);
        log::info!("Record service was started by user.");
    }

    pub fn stop_record(&self) {
        self.record.store(false, Ordering::Relaxed);
        log::info!("Record service was stopped by user.");
    }

    pub fn sample_rate(&self, seconds: u64) {
        *self.sample_rate.lock().expect("gps lock") = Duration::from_secs(seconds);
        log::info!("Sample rate changed to {seconds} s.");
    }

    /// The last position sent to the UI.
    pub fn get_last_point(&self) -> GpsCoords {
        *self.last_point.lock().expect("gps lock")
    }

    /// Runs until `stop`: once a second checks the position.
    pub async fn service(self: Arc<Self>, stop: CancellationToken) {
        log::info!("GPS service started.");
        let mut last_record = None;
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(TICK) => {}
            }
            self.tick(&mut last_record, Instant::now()).await;
        }
        log::info!("GPS service stopped.");
    }

    /// A moved position goes to the UI; every sample period it is also recorded.
    async fn tick(&self, last_record: &mut Option<Instant>, at: Instant) {
        let now = self.now();
        let moved = {
            let mut last = self.last_point.lock().expect("gps lock");
            let moved =
                now.lat != 0.0 && now.lng != 0.0 && (last.lat != now.lat || last.lng != now.lng);
            if moved {
                *last = GpsCoords {
                    lat: now.lat,
                    lng: now.lng,
                };
            }
            moved
        };
        if !moved {
            return;
        }
        self.io.send_gps(now.lat, now.lng, now.dir).await;
        let period = *self.sample_rate.lock().expect("gps lock");
        if last_record.is_some_and(|recorded| at.duration_since(recorded) < period) {
            return;
        }
        if self.record.load(Ordering::Relaxed) && self.poi.route_add_point(now.lat, now.lng).await {
            log::info!("GPS data recorded.");
        }
        *last_record = Some(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::AppDatabase;

    const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
    const RMC2: &str = "$GPRMC,123520,A,4807.039,N,01131.000,E,022.4,084.4,230394,003.1,W*61";

    fn core() -> (Arc<PoiHandler>, GpsCore) {
        let poi = Arc::new(PoiHandler::new(
            Arc::new(AppDatabase::in_memory()),
            Arc::new(Io::default()),
        ));
        poi.route_add_route("trip").unwrap();
        (poi.clone(), GpsCore::new(poi, Arc::new(Io::default())))
    }

    #[tokio::test]
    async fn records_a_moved_position_once_per_sample_period() {
        let (poi, gps) = core();
        let start = Instant::now();
        let mut last = None;
        gps.parse_nmea(RMC);
        gps.tick(&mut last, start).await;
        gps.tick(&mut last, start + Duration::from_secs(1)).await; // not moved
        gps.parse_nmea(RMC2);
        gps.tick(&mut last, start + Duration::from_secs(2)).await; // moved, too soon
        assert_eq!(poi.route_get_history(0).unwrap().len(), 1);
        assert!((gps.get_last_point().lat - 48.117_32).abs() < 1e-4);

        gps.parse_nmea(RMC);
        gps.tick(&mut last, start + Duration::from_secs(61)).await;
        assert_eq!(poi.route_get_history(0).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn stopped_recording_still_follows_the_position() {
        let (poi, gps) = core();
        gps.stop_record();
        gps.parse_nmea(RMC);
        gps.tick(&mut None, Instant::now()).await;
        assert!(poi.route_get_history(0).unwrap().is_empty());
        assert_eq!(gps.now().dir, 84.4);
        assert!(gps.get_last_point().lat != 0.0);
    }
}
