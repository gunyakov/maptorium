//! POI handler (src/poi.ts). For now the route part: the recorded GPS track,
//! split into named routes. Points are added to the newest route.

use crate::app_database::{AppDatabase, unix_now};
use crate::db::queries::{
    INSERT_ROUTE, INSERT_ROUTE_POINT, SELECT_ALL_ROUTES, SELECT_LAST_ROUTE, SELECT_ROUTE_POINTS,
};
use crate::io::Io;
use rusqlite::params;
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GpsCoords {
    pub lat: f64,
    pub lng: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Route {
    #[serde(rename = "ID")]
    pub id: i64,
    pub name: Option<String>,
    pub distance: Option<i64>,
}

pub struct PoiHandler {
    db: Arc<AppDatabase>,
    io: Arc<Io>,
    route_id: AtomicI64,
}

impl PoiHandler {
    pub fn new(db: Arc<AppDatabase>, io: Arc<Io>) -> Self {
        let poi = Self {
            db,
            io,
            route_id: AtomicI64::new(0),
        };
        poi.route_get_id();
        poi
    }

    /// Starts a new route; later points go to it.
    pub fn route_add_route(&self, name: &str) -> Result<(), String> {
        self.db
            .lock()
            .execute(INSERT_ROUTE, params![name, 0])
            .map_err(|e| e.to_string())?;
        self.route_get_id();
        Ok(())
    }

    /// Adds a point to the current route and tells the UI. `false`: no route
    /// yet, empty coords or a DB error.
    pub async fn route_add_point(&self, lat: f64, lng: f64) -> bool {
        if lat == 0.0 || lng == 0.0 {
            log::warn!("One of coords is empty. Skip adding route point to DB.");
            return false;
        }
        let route_id = self.route_id.load(Ordering::Relaxed);
        if route_id == 0 {
            log::warn!("RouteID is still empty. Skip adding route point to DB.");
            return false;
        }
        let inserted = self
            .db
            .lock()
            .execute(INSERT_ROUTE_POINT, params![route_id, lat, lng, unix_now()]);
        if let Err(e) = inserted {
            log::warn!("route point: {e}");
            return false;
        }
        self.io.send_route_point(lat, lng).await;
        true
    }

    /// Points of a route; `id` 0 is the current route.
    pub fn route_get_history(&self, id: i64) -> Result<Vec<GpsCoords>, String> {
        let route_id = if id > 0 {
            id
        } else {
            self.route_id.load(Ordering::Relaxed)
        };
        let db = self.db.lock();
        let mut query = db.prepare(SELECT_ROUTE_POINTS).map_err(|e| e.to_string())?;
        let points = query
            .query_map(params![route_id], |row| {
                Ok(GpsCoords {
                    lat: row.get(0)?,
                    lng: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?;
        points.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Takes the newest route as the current one.
    pub fn route_get_id(&self) -> i64 {
        let newest: Option<i64> = self
            .db
            .lock()
            .query_row(SELECT_LAST_ROUTE, [], |row| row.get(0))
            .unwrap_or(None);
        if let Some(id) = newest
            && self.route_id.fetch_max(id, Ordering::Relaxed) < id
        {
            log::info!("RouteID was set to {id}.");
        }
        self.route_id.load(Ordering::Relaxed)
    }

    /// Earlier routes, without the current one.
    pub fn route_get_list(&self) -> Result<Vec<Route>, String> {
        let db = self.db.lock();
        let mut query = db.prepare(SELECT_ALL_ROUTES).map_err(|e| e.to_string())?;
        let routes = query
            .query_map([], |row| {
                Ok(Route {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    distance: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut routes: Vec<Route> = routes
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        routes.pop();
        Ok(routes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poi() -> PoiHandler {
        PoiHandler::new(Arc::new(AppDatabase::in_memory()), Arc::new(Io::default()))
    }

    #[tokio::test]
    async fn points_go_to_the_newest_route() {
        let poi = poi();
        assert!(!poi.route_add_point(1.0, 2.0).await, "no route yet");
        poi.route_add_route("first").unwrap();
        assert!(poi.route_add_point(1.0, 2.0).await);
        poi.route_add_route("second").unwrap();
        assert!(poi.route_add_point(3.0, 4.0).await);
        assert!(!poi.route_add_point(0.0, 4.0).await);

        assert_eq!(
            poi.route_get_history(0).unwrap(),
            [GpsCoords { lat: 3.0, lng: 4.0 }]
        );
        assert_eq!(
            poi.route_get_history(1).unwrap(),
            [GpsCoords { lat: 1.0, lng: 2.0 }]
        );
        let list = poi.route_get_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name.as_deref(), Some("first"));
    }
}
