//! Tile storage (DB/TileStorage.ts). A map's storage is either a folder in
//! the SAS.Planet SQLite layout,
//! `<storage>/z{z+1}/{x/1024}/{y/1024}/{x/256}.{y/256}.sqlitedb` with one table
//! `t`, which keeps a huge cache in many small files; or one `*.mbtiles` file
//! (see [`super::mbtiles`]), which other map programs open.
//!
//! A row with an empty blob marks a tile the source does not have (HTTP 404),
//! so it is not asked for again. Blocking: call from `spawn_blocking`.

use super::mbtiles;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CREATE_STORAGE_TABLE: &str = "CREATE TABLE IF NOT EXISTS t (x INTEGER NOT NULL,\
y INTEGER NOT NULL,v INTEGER DEFAULT 0 NOT NULL,c TEXT,s INTEGER DEFAULT 0 NOT NULL,\
h INTEGER DEFAULT 0 NOT NULL,d INTEGER NOT NULL,b BLOB,constraint PK_TB primary key (x,y,v));";
const CREATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS t_v_idx on t (v);";
const SELECT_TILE_FULL: &str =
    "SELECT s, b, d, h, v FROM t WHERE x = ?1 AND y = ?2 ORDER BY v DESC LIMIT 1;";
const SELECT_TILE_INFO: &str =
    "SELECT s, NULL, d, h, v FROM t WHERE x = ?1 AND y = ?2 ORDER BY v DESC LIMIT 1;";
const INSERT_TILE: &str = "INSERT OR REPLACE INTO t VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, ?7);";
const UPDATE_TILE: &str =
    "UPDATE t SET v = ?1, s = ?2, h = ?3, d = ?4, b = ?5 WHERE x = ?6 AND y = ?7;";

/// A cached tile row. `b` is filled only when asked for the full tile.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// Size in bytes; 0 marks a tile the source does not have.
    pub s: i64,
    pub b: Option<Vec<u8>>,
    /// Unix time it was stored.
    pub d: i64,
    pub h: i64,
    /// Map version.
    pub v: i64,
}

type Db = Arc<Mutex<Connection>>;

/// How a map's storage keeps its tiles; told by the storage path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A folder of SAS.Planet files.
    Sas,
    /// One MBTiles file.
    MbTiles,
}

impl Layout {
    pub fn of(storage: &Path) -> Self {
        let mbtiles = storage
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mbtiles"));
        if mbtiles {
            Layout::MbTiles
        } else {
            Layout::Sas
        }
    }
}

struct OpenDb {
    db: Db,
    last_used: Instant,
}

pub struct TileStorage {
    arr_db: Mutex<HashMap<PathBuf, OpenDb>>,
    read_only: bool,
    /// A file not used for this long is closed.
    open_time: Duration,
}

impl TileStorage {
    pub fn new(read_only: bool, open_time: Duration) -> Self {
        Self {
            arr_db: Mutex::new(HashMap::new()),
            read_only,
            open_time,
        }
    }

    /// Folder of the DB file holding the tile.
    pub fn get_db_path(&self, z: u32, x: u32, y: u32, storage: &Path) -> PathBuf {
        storage
            .join(format!("z{}", z + 1))
            .join((x / 1024).to_string())
            .join((y / 1024).to_string())
    }

    /// Folder and file name of the DB file holding the tile.
    pub fn get_db_name(&self, z: u32, x: u32, y: u32, storage: &Path) -> PathBuf {
        match Layout::of(storage) {
            Layout::MbTiles => storage.to_path_buf(),
            Layout::Sas => {
                self.get_db_path(z, x, y, storage)
                    .join(format!("{}.{}.sqlitedb", x / 256, y / 256))
            }
        }
    }

    /// Opens the DB file holding the tile, creating it with its table when
    /// `create_db` is set. `None`: no such file and none was to be made.
    pub fn get_db(
        &self,
        z: u32,
        x: u32,
        y: u32,
        storage: &Path,
        create_db: bool,
    ) -> Result<Option<Db>, String> {
        let db_name = self.get_db_name(z, x, y, storage);
        let mut arr_db = self.arr_db.lock().expect("tile storage lock");
        let now = Instant::now();
        arr_db.retain(|_, open| now.duration_since(open.last_used) < self.open_time);
        if let Some(open) = arr_db.get_mut(&db_name) {
            open.last_used = now;
            return Ok(Some(open.db.clone()));
        }
        if !create_db && !db_name.exists() {
            return Ok(None);
        }
        let db = Arc::new(Mutex::new(open_file(&db_name, create_db, self.read_only)?));
        log::debug!("OPEN -> {}", db_name.display());
        arr_db.insert(
            db_name,
            OpenDb {
                db: db.clone(),
                last_used: now,
            },
        );
        Ok(Some(db))
    }

    /// The cached tile, with its bytes when `get_full`.
    pub fn get_tile(
        &self,
        z: u32,
        x: u32,
        y: u32,
        storage: &Path,
        get_full: bool,
    ) -> Result<Option<Tile>, String> {
        let Some(db) = self.get_db(z, x, y, storage, false)? else {
            return Ok(None);
        };
        let db = db.lock().expect("tile db lock");
        if Layout::of(storage) == Layout::MbTiles {
            return mbtiles::get(&db, z, x, y, get_full)
                .map_err(|e| self.fail(z, x, y, storage, e));
        }
        let sql = if get_full {
            SELECT_TILE_FULL
        } else {
            SELECT_TILE_INFO
        };
        db.query_row(sql, params![x, y], |row| {
            Ok(Tile {
                s: row.get(0)?,
                b: row.get(1)?,
                d: row.get(2)?,
                h: row.get(3)?,
                v: row.get(4)?,
            })
        })
        .optional()
        .map_err(|e| self.fail(z, x, y, storage, e))
    }

    /// Saves a tile; an existing row of the same version is replaced.
    pub fn insert(
        &self,
        z: u32,
        x: u32,
        y: u32,
        storage: &Path,
        blob: &[u8],
        map_version: i64,
    ) -> Result<bool, String> {
        if self.read_only {
            return Ok(true);
        }
        let db = self
            .get_db(z, x, y, storage, true)?
            .expect("created on demand");
        let mut db = db.lock().expect("tile db lock");
        if Layout::of(storage) == Layout::MbTiles {
            return mbtiles::insert(&mut db, z, x, y, blob, time())
                .map(|()| true)
                .map_err(|e| self.fail(z, x, y, storage, e));
        }
        let values = params![
            x,
            y,
            map_version,
            blob.len() as i64,
            hash(blob),
            time(),
            blob
        ];
        db.execute(INSERT_TILE, values)
            .map(|_| true)
            .map_err(|e| self.fail(z, x, y, storage, e))
    }

    /// Replaces a cached tile. `false`: the tile was not in the cache.
    pub fn update(
        &self,
        z: u32,
        x: u32,
        y: u32,
        storage: &Path,
        blob: &[u8],
        map_version: i64,
    ) -> Result<bool, String> {
        if self.read_only {
            return Ok(true);
        }
        if Layout::of(storage) == Layout::MbTiles {
            return match self.get_tile(z, x, y, storage, false)? {
                Some(_) => self.insert(z, x, y, storage, blob, map_version),
                None => Ok(false),
            };
        }
        let Some(db) = self.get_db(z, x, y, storage, false)? else {
            return Ok(false);
        };
        let db = db.lock().expect("tile db lock");
        let values = params![
            map_version,
            blob.len() as i64,
            hash(blob),
            time(),
            blob,
            x,
            y
        ];
        db.execute(UPDATE_TILE, values)
            .map(|rows| rows > 0)
            .map_err(|e| self.fail(z, x, y, storage, e))
    }

    fn fail(&self, z: u32, x: u32, y: u32, storage: &Path, e: rusqlite::Error) -> String {
        format!("{}: {e}", self.get_db_name(z, x, y, storage).display())
    }
}

/// `read_only`: the storage writes nothing, so neither is the file changed.
fn open_file(file: &Path, create: bool, read_only: bool) -> Result<Connection, String> {
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    if create && let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
    }
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let db = Connection::open_with_flags(file, flags).map_err(|e| fail(&e))?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| fail(&e))?;
    match Layout::of(file) {
        Layout::MbTiles if read_only => mbtiles::prepare_read_only(&db),
        Layout::MbTiles => mbtiles::prepare(&db, &stem(file)),
        Layout::Sas if create => db
            .execute_batch(CREATE_STORAGE_TABLE)
            .and_then(|()| db.execute_batch(CREATE_INDEX)),
        Layout::Sas => Ok(()),
    }
    .map_err(|e| fail(&e))?;
    Ok(db)
}

fn stem(file: &Path) -> String {
    file.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The old server stored a CRC-32 as a positive number; nothing reads it back.
fn hash(bytes: &[u8]) -> i64 {
    i64::from((crc32fast::hash(bytes) as i32).unsigned_abs())
}

/// Unix timestamp in seconds.
fn time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        std::env::temp_dir().join(format!("maptorium-tiles-{}", fastrand::u64(..)))
    }

    fn storage() -> TileStorage {
        TileStorage::new(false, Duration::from_secs(30))
    }

    #[test]
    fn db_name_follows_the_sas_planet_layout() {
        assert_eq!(
            storage().get_db_name(12, 2500, 1300, Path::new("/c")),
            Path::new("/c/z13/2/1/9.5.sqlitedb")
        );
    }

    #[test]
    fn inserts_updates_and_marks_missing_tiles() {
        let root = temp_root();
        let tiles = storage();
        assert_eq!(tiles.get_tile(3, 5, 6, &root, true).unwrap(), None);
        assert!(!tiles.update(3, 5, 6, &root, b"x", 0).unwrap());

        assert!(tiles.insert(3, 5, 6, &root, b"one", 0).unwrap());
        assert!(tiles.update(3, 5, 6, &root, b"two!", 0).unwrap());
        let tile = tiles.get_tile(3, 5, 6, &root, true).unwrap().unwrap();
        assert_eq!((tile.s, tile.b), (4, Some(b"two!".to_vec())));
        let info = tiles.get_tile(3, 5, 6, &root, false).unwrap().unwrap();
        assert_eq!((info.s, info.b), (4, None));

        tiles.insert(3, 5, 6, &root, b"", 0).unwrap();
        assert_eq!(tiles.get_tile(3, 5, 6, &root, true).unwrap().unwrap().s, 0);
        drop(tiles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_mbtiles_storage_keeps_every_tile_in_its_one_file() {
        let root = temp_root();
        let file = root.join("OSM.MBTiles");
        let tiles = storage();
        assert_eq!(tiles.get_tile(3, 5, 6, &file, true).unwrap(), None);
        assert!(!tiles.update(3, 5, 6, &file, b"x", 0).unwrap());

        assert!(tiles.insert(3, 5, 6, &file, b"one", 0).unwrap());
        assert!(tiles.insert(12, 2500, 1300, &file, b"far", 0).unwrap());
        assert!(tiles.update(3, 5, 6, &file, b"two!", 0).unwrap());
        let tile = tiles.get_tile(3, 5, 6, &file, true).unwrap().unwrap();
        assert_eq!((tile.s, tile.b), (4, Some(b"two!".to_vec())));
        assert!(tile.d > 0);

        tiles.insert(3, 5, 6, &file, b"", 0).unwrap();
        assert_eq!(tiles.get_tile(3, 5, 6, &file, true).unwrap().unwrap().s, 0);
        let files: Vec<_> = std::fs::read_dir(&root).unwrap().collect();
        assert_eq!(files.len(), 1);
        assert!(file.is_file());
        drop(tiles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_read_only_storage_reads_an_mbtiles_file_and_leaves_it_be() {
        let root = temp_root();
        let file = root.join("osm.mbtiles");
        storage().insert(2, 1, 1, &file, b"tile", 0).unwrap();
        let reader = TileStorage::new(true, Duration::from_secs(30));
        let tile = reader.get_tile(2, 1, 1, &file, true).unwrap().unwrap();
        assert_eq!(tile.b, Some(b"tile".to_vec()));
        assert!(reader.insert(2, 1, 1, &file, b"new", 0).unwrap());
        let again = reader.get_tile(2, 1, 1, &file, true).unwrap().unwrap();
        assert_eq!(again.b, Some(b"tile".to_vec()));
        drop(reader);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn idle_files_are_closed() {
        let root = temp_root();
        let tiles = TileStorage::new(false, Duration::ZERO);
        tiles.insert(1, 1, 1, &root, b"x", 0).unwrap();
        tiles.get_db(2, 3, 3, &root, true).unwrap();
        assert_eq!(tiles.arr_db.lock().unwrap().len(), 1);
        drop(tiles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_only_storage_writes_nothing() {
        let root = temp_root();
        let tiles = TileStorage::new(true, Duration::from_secs(30));
        tiles.insert(1, 1, 1, &root, b"x", 0).unwrap();
        assert!(!root.exists());
    }
}
