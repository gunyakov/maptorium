//! The shared app database `app.db` (src/appDatabase.ts): routes, user
//! styles, POI. Lives in the data folder; the old name `POI.db3` is renamed.
//!
//! One connection behind a mutex; every query is small, so callers run them
//! directly.

use crate::db::queries::CREATE_DB;
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub const APP_DB_NAME: &str = "app.db";
const LEGACY_POI_DB_NAME: &str = "POI.db3";

pub struct AppDatabase {
    db: Mutex<Connection>,
}

impl AppDatabase {
    /// Opens `app.db` in `data`, migrating `POI.db3`, and creates missing tables.
    pub fn open(data: &Path) -> Result<Self, String> {
        let file = data.join(APP_DB_NAME);
        let legacy = data.join(LEGACY_POI_DB_NAME);
        if !file.exists() && legacy.exists() {
            match std::fs::rename(&legacy, &file) {
                Ok(()) => log::info!("Migrated legacy POI.db3 -> app.db ({})", file.display()),
                Err(e) => log::warn!("Failed to migrate POI.db3 -> app.db: {e}"),
            }
        }
        let fail = |e: rusqlite::Error| format!("{}: {e}", file.display());
        let db = Connection::open(&file).map_err(fail)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(fail)?;
        for create in CREATE_DB {
            db.execute_batch(create).map_err(fail)?;
        }
        Ok(Self { db: Mutex::new(db) })
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        let db = Connection::open_in_memory().unwrap();
        for create in CREATE_DB {
            db.execute_batch(create).unwrap();
        }
        Self { db: Mutex::new(db) }
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().expect("app db lock")
    }
}

/// Unix timestamp in seconds.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_poi_db_is_renamed_and_kept() {
        let dir = std::env::temp_dir().join(format!("maptorium-appdb-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join(LEGACY_POI_DB_NAME)).unwrap();
        old.execute_batch("CREATE TABLE routeList (ID INTEGER PRIMARY KEY, name TEXT, distance INTEGER); INSERT INTO routeList VALUES (5, 'old', 0);").unwrap();
        drop(old);
        let app = AppDatabase::open(&dir).unwrap();
        let name: String = app
            .lock()
            .query_row("SELECT name FROM routeList WHERE ID = 5", [], |r| r.get(0))
            .unwrap();
        assert_eq!(name, "old");
        assert!(!dir.join(LEGACY_POI_DB_NAME).exists());
        // Windows cannot delete a file that is still open.
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
