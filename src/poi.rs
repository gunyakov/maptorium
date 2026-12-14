//! POI handler (src/poi.ts): the recorded GPS track, split into named routes
//! (shared), and each user's own POI set: drawn features and their folders.
//!
//! The UI owns the POI logic (folder moves, names); the server keeps what it
//! is sent. A sync carries only what changed, so two devices of one user do
//! not overwrite each other's untouched items.

use crate::app_database::{AppDatabase, unix_now};
use crate::db::queries::{
    DELETE_POI_FEATURE, DELETE_POI_FOLDER, INSERT_ROUTE, INSERT_ROUTE_POINT, SELECT_ALL_ROUTES,
    SELECT_LAST_ROUTE, SELECT_POI_FEATURES, SELECT_POI_FOLDERS, SELECT_POI_META,
    SELECT_ROUTE_POINTS, UPSERT_POI_FEATURE, UPSERT_POI_FOLDER, UPSERT_POI_META_COUNTERS,
    UPSERT_POI_META_STYLE,
};
use crate::io::Io;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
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

const POI_ID_MAX: usize = 128;

/// ID of a POI feature or folder, made by the UI (a UUID): 1..=128 characters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PoiId(String);

impl TryFrom<String> for PoiId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if (1..=POI_ID_MAX).contains(&id.chars().count()) {
            Ok(Self(id))
        } else {
            Err("POI ID must have 1 to 128 characters")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoiFolder {
    #[serde(rename = "ID")]
    pub id: PoiId,
    pub name: String,
    #[serde(rename = "parentID")]
    pub parent_id: Option<PoiId>,
}

/// A GeoJSON Feature with a string `id`, kept as the UI sent it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Value")]
pub struct PoiFeature {
    id: PoiId,
    feature: Value,
}

impl TryFrom<Value> for PoiFeature {
    type Error = &'static str;

    fn try_from(feature: Value) -> Result<Self, Self::Error> {
        if feature["type"] != "Feature" {
            return Err("POI must be a GeoJSON Feature");
        }
        let Some(id) = feature["id"].as_str() else {
            return Err("POI Feature must have a string id");
        };
        Ok(Self {
            id: PoiId::try_from(id.to_owned())?,
            feature,
        })
    }
}

/// What changed in a user's POI set. Deletes go first, then upserts.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoiSync {
    #[serde(default)]
    pub features: Changes<PoiFeature>,
    #[serde(default)]
    pub folders: Changes<PoiFolder>,
    pub counters: Option<Map<String, Value>>,
    pub style: Option<Map<String, Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes<T> {
    #[serde(default = "Vec::new")]
    pub upsert: Vec<T>,
    #[serde(default)]
    pub delete: Vec<PoiId>,
}

impl<T> Default for Changes<T> {
    fn default() -> Self {
        Self {
            upsert: Vec::new(),
            delete: Vec::new(),
        }
    }
}

/// A user's whole POI set, in the shape of the UI store.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct PoiSet {
    pub folders: Vec<PoiFolder>,
    pub drawings: Vec<Value>,
    pub counters: Option<Value>,
    pub style: Option<Value>,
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

    /// The user's POI set.
    pub fn poi_get(&self, user_id: i64) -> Result<PoiSet, String> {
        let db = self.db.lock();
        let fail = |e: rusqlite::Error| e.to_string();
        let folders = db
            .prepare(SELECT_POI_FOLDERS)
            .map_err(fail)?
            .query_map([user_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(fail)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(fail)?;
        let drawings = db
            .prepare(SELECT_POI_FEATURES)
            .map_err(fail)?
            .query_map([user_id], |row| row.get::<_, String>(0))
            .map_err(fail)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(fail)?;
        let meta: Option<(Option<String>, Option<String>)> = db
            .query_row(SELECT_POI_META, [user_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(fail)?;
        let (counters, style) = meta.unwrap_or_default();
        Ok(PoiSet {
            // Rows were written from checked values; an unreadable one is skipped.
            folders: folders
                .into_iter()
                .filter_map(|(id, name, parent)| {
                    Some(PoiFolder {
                        id: PoiId::try_from(id).ok()?,
                        name,
                        parent_id: parent.and_then(|p| PoiId::try_from(p).ok()),
                    })
                })
                .collect(),
            drawings: drawings.iter().filter_map(|text| json_of(text)).collect(),
            counters: counters.as_deref().and_then(json_of),
            style: style.as_deref().and_then(json_of),
        })
    }

    /// Applies one sync to the user's POI set, all of it or nothing.
    pub fn poi_sync(&self, user_id: i64, sync: &PoiSync) -> Result<(), String> {
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let run = |query: &str, params: &[&dyn rusqlite::ToSql]| {
            tx.execute(query, params)
                .map(drop)
                .map_err(|e| e.to_string())
        };
        for id in &sync.features.delete {
            run(DELETE_POI_FEATURE, params![user_id, id.0])?;
        }
        for id in &sync.folders.delete {
            run(DELETE_POI_FOLDER, params![user_id, id.0])?;
        }
        for item in &sync.features.upsert {
            run(
                UPSERT_POI_FEATURE,
                params![user_id, item.id.0, item.feature.to_string()],
            )?;
        }
        for folder in &sync.folders.upsert {
            let parent = folder.parent_id.as_ref().map(|p| p.0.as_str());
            run(
                UPSERT_POI_FOLDER,
                params![user_id, folder.id.0, folder.name, parent],
            )?;
        }
        if let Some(counters) = &sync.counters {
            run(
                UPSERT_POI_META_COUNTERS,
                params![user_id, Value::from(counters.clone()).to_string()],
            )?;
        }
        if let Some(style) = &sync.style {
            run(
                UPSERT_POI_META_STYLE,
                params![user_id, Value::from(style.clone()).to_string()],
            )?;
        }
        tx.commit().map_err(|e| e.to_string())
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

fn json_of(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

    fn sync(value: Value) -> PoiSync {
        serde_json::from_value(value).unwrap()
    }

    fn point(id: &str, name: &str) -> Value {
        json!({ "type": "Feature", "id": id,
            "geometry": { "type": "Point", "coordinates": [1.0, 2.0] },
            "properties": { "name": name, "folderID": null, "visible": 1 } })
    }

    #[test]
    fn each_user_has_an_own_poi_set() {
        let poi = poi();
        poi.poi_sync(
            1,
            &sync(json!({
                "features": { "upsert": [point("a", "Anna's"), point("b", "second")] },
                "folders": { "upsert": [{ "ID": "f1", "name": "Trips", "parentID": null },
                                         { "ID": "f2", "name": "2026", "parentID": "f1" }] },
                "counters": { "point": 2 },
                "style": { "polygonColor": "#000" },
            })),
        )
        .unwrap();
        poi.poi_sync(
            2,
            &sync(json!({ "features": { "upsert": [point("a", "Ivan's")] } })),
        )
        .unwrap();

        let anna = poi.poi_get(1).unwrap();
        assert_eq!(anna.drawings, [point("a", "Anna's"), point("b", "second")]);
        assert_eq!(anna.folders[1].parent_id, Some(PoiId("f1".into())));
        assert_eq!(anna.counters, Some(json!({ "point": 2 })));
        assert_eq!(anna.style, Some(json!({ "polygonColor": "#000" })));
        let ivan = poi.poi_get(2).unwrap();
        assert_eq!(ivan.drawings, [point("a", "Ivan's")]);
        assert_eq!((ivan.folders.len(), ivan.counters), (0, None));
        assert_eq!(poi.poi_get(3).unwrap(), PoiSet::default());
    }

    #[test]
    fn a_sync_changes_only_what_it_names_and_keeps_the_order() {
        let poi = poi();
        poi.poi_sync(1, &sync(json!({
            "features": { "upsert": [point("a", "one"), point("b", "two"), point("c", "three")] },
            "folders": { "upsert": [{ "ID": "f1", "name": "Old", "parentID": null }] },
        }))).unwrap();
        poi.poi_sync(
            1,
            &sync(json!({
                "features": { "upsert": [point("a", "renamed")], "delete": ["b"] },
                "folders": { "upsert": [{ "ID": "f1", "name": "New", "parentID": null }] },
                "counters": { "point": 3 },
            })),
        )
        .unwrap();
        poi.poi_sync(1, &sync(json!({ "folders": { "delete": ["f1"] } })))
            .unwrap();

        let set = poi.poi_get(1).unwrap();
        assert_eq!(set.drawings, [point("a", "renamed"), point("c", "three")]);
        assert!(set.folders.is_empty());
        assert_eq!(set.counters, Some(json!({ "point": 3 })));
    }

    #[test]
    fn a_sync_with_a_bad_item_is_refused_whole() {
        let bad = [
            json!({ "features": { "upsert": [{ "type": "Feature", "id": 5 }] } }),
            json!({ "features": { "upsert": [{ "type": "Point", "id": "a" }] } }),
            json!({ "folders": { "upsert": [{ "ID": "", "name": "x", "parentID": null }] } }),
            json!({ "drawings": [] }),
        ];
        for value in bad {
            assert!(
                serde_json::from_value::<PoiSync>(value.clone()).is_err(),
                "{value}"
            );
        }
    }
}
