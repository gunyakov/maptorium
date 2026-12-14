//! Saved MapLibre styles (src/userStyles.ts), kept in `app.db`.

use crate::app_database::{AppDatabase, unix_now};
use crate::db::queries::{
    DELETE_STYLE_BY_ID, INSERT_STYLE, SELECT_ALL_STYLES, SELECT_STYLE_BY_ID, SELECT_STYLE_BY_NAME,
    UPDATE_STYLE_BY_NAME,
};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserStyleListItem {
    #[serde(rename = "ID")]
    pub id: i64,
    pub name: String,
    pub created: i64,
    pub updated: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserStyleInfo {
    #[serde(rename = "ID")]
    pub id: i64,
    pub name: String,
    /// The style JSON as text.
    pub style: String,
    pub created: i64,
    pub updated: i64,
}

pub struct UserStylesHandler {
    db: Arc<AppDatabase>,
}

impl UserStylesHandler {
    pub fn new(db: Arc<AppDatabase>) -> Self {
        Self { db }
    }

    pub fn list(&self) -> Result<Vec<UserStyleListItem>, String> {
        let db = self.db.lock();
        let mut query = db.prepare(SELECT_ALL_STYLES).map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |row| {
                Ok(UserStyleListItem {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created: row.get(2)?,
                    updated: row.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn get(&self, id: i64) -> Result<Option<UserStyleInfo>, String> {
        self.db
            .lock()
            .query_row(SELECT_STYLE_BY_ID, params![id], |row| {
                Ok(UserStyleInfo {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    style: row.get(2)?,
                    created: row.get(3)?,
                    updated: row.get(4)?,
                })
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Saves under `name`, replacing a style of the same name. Returns its ID.
    pub fn save(&self, name: &str, style: &str) -> Result<i64, String> {
        let now = unix_now();
        let db = self.db.lock();
        let existing: Option<i64> = db
            .query_row(SELECT_STYLE_BY_NAME, params![name], |row| row.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(id) = existing {
            db.execute(UPDATE_STYLE_BY_NAME, params![style, now, name])
                .map_err(|e| e.to_string())?;
            log::info!("STYLE UPDATE -> {name}");
            return Ok(id);
        }
        db.execute(INSERT_STYLE, params![name, style, now, now])
            .map_err(|e| e.to_string())?;
        log::info!("STYLE INSERT -> {name}");
        Ok(db.last_insert_rowid())
    }

    pub fn delete(&self, id: i64) -> Result<bool, String> {
        self.db
            .lock()
            .execute(DELETE_STYLE_BY_ID, params![id])
            .map(|rows| rows > 0)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_replaces_by_name_and_delete_removes() {
        let styles = UserStylesHandler::new(Arc::new(AppDatabase::in_memory()));
        let id = styles.save("night", "{\"v\":1}").unwrap();
        assert_eq!(styles.save("night", "{\"v\":2}").unwrap(), id);
        assert_eq!(styles.get(id).unwrap().unwrap().style, "{\"v\":2}");
        assert_eq!(styles.list().unwrap().len(), 1);
        assert!(styles.delete(id).unwrap());
        assert_eq!(styles.get(id).unwrap(), None);
    }
}
