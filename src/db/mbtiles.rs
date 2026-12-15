//! One map's cache in a single MBTiles file (https://github.com/mapbox/mbtiles-spec):
//! tables `metadata` and `tiles`, rows counted from the bottom (TMS).
//!
//! Other programs read the file as it is. What MBTiles has no place for, the
//! date a tile was saved and "the source has no tile here", goes to the extra
//! table `maptorium_tiles`; a row there without a tile is such a mark.
//! Tile bytes are kept as the source sent them, as in the folder layout.

use super::tile_storage::Tile;
use rusqlite::{Connection, OptionalExtension, params};

const CREATE: &str = "CREATE TABLE IF NOT EXISTS metadata (name TEXT, value TEXT);
CREATE TABLE IF NOT EXISTS tiles (zoom_level INTEGER NOT NULL, tile_column INTEGER NOT NULL,
  tile_row INTEGER NOT NULL, tile_data BLOB);
CREATE UNIQUE INDEX IF NOT EXISTS tile_index ON tiles (zoom_level, tile_column, tile_row);";
const CREATE_DATES: &str = "CREATE TABLE IF NOT EXISTS maptorium_tiles (
  zoom_level INTEGER NOT NULL, tile_column INTEGER NOT NULL, tile_row INTEGER NOT NULL,
  d INTEGER NOT NULL, PRIMARY KEY (zoom_level, tile_column, tile_row));";
/// A file someone else made may lack the dates table; while nothing may be
/// written, an empty one in memory stands in for it.
const CREATE_DATES_IN_MEMORY: &str = "CREATE TEMP TABLE maptorium_tiles (
  zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, d INTEGER);";
const HAS_DATES: &str =
    "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'maptorium_tiles';";

const SELECT: &str = "SELECT length(t.tile_data), CASE WHEN ?4 THEN t.tile_data END, m.d
FROM (SELECT ?1 AS z, ?2 AS x, ?3 AS y) AS k
LEFT JOIN tiles AS t ON t.zoom_level = k.z AND t.tile_column = k.x AND t.tile_row = k.y
LEFT JOIN maptorium_tiles AS m ON m.zoom_level = k.z AND m.tile_column = k.x AND m.tile_row = k.y
WHERE t.zoom_level IS NOT NULL OR m.d IS NOT NULL;";
const INSERT_TILE: &str = "INSERT OR REPLACE INTO tiles VALUES (?1, ?2, ?3, ?4);";
const DELETE_TILE: &str =
    "DELETE FROM tiles WHERE zoom_level = ?1 AND tile_column = ?2 AND tile_row = ?3;";
const INSERT_DATE: &str = "INSERT OR REPLACE INTO maptorium_tiles VALUES (?1, ?2, ?3, ?4);";
/// `metadata` has no key in many files: a name is added only when missing.
const ADD_METADATA: &str = "INSERT INTO metadata (name, value)
SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM metadata WHERE name = ?1);";
const WIDEN_ZOOMS: &str = "UPDATE metadata SET value = CASE name
  WHEN 'minzoom' THEN min(CAST(value AS INTEGER), ?1) ELSE max(CAST(value AS INTEGER), ?1) END
WHERE name IN ('minzoom', 'maxzoom');";

/// Makes a new file ready, or a file someone else made writable;
/// `name` goes to the metadata when it has none.
pub fn prepare(db: &Connection, name: &str) -> rusqlite::Result<()> {
    db.execute_batch(CREATE)?;
    db.execute_batch(CREATE_DATES)?;
    db.execute(ADD_METADATA, params!["name", name])?;
    db.execute(ADD_METADATA, params!["type", "baselayer"])?;
    db.execute(ADD_METADATA, params!["version", "1"])?;
    Ok(())
}

/// Opens a file for reading only, keeping it as it is.
pub fn prepare_read_only(db: &Connection) -> rusqlite::Result<()> {
    if db
        .query_row(HAS_DATES, [], |_| Ok(()))
        .optional()?
        .is_none()
    {
        db.execute_batch(CREATE_DATES_IN_MEMORY)?;
    }
    Ok(())
}

/// TMS counts rows from the bottom; the server, from the top.
fn row(z: u32, y: u32) -> u32 {
    (1u32 << z) - 1 - y
}

pub fn get(db: &Connection, z: u32, x: u32, y: u32, full: bool) -> rusqlite::Result<Option<Tile>> {
    db.query_row(SELECT, params![z, x, row(z, y), full], |found| {
        let size: Option<i64> = found.get(0)?;
        Ok(Tile {
            s: size.unwrap_or(0),
            b: full
                .then(|| found.get::<_, Option<Vec<u8>>>(1))
                .transpose()?
                .flatten(),
            d: found.get::<_, Option<i64>>(2)?.unwrap_or(0),
            h: 0,
            v: 0,
        })
    })
    .optional()
}

/// Saves a tile; an empty one marks the place as having none.
pub fn insert(
    db: &mut Connection,
    z: u32,
    x: u32,
    y: u32,
    blob: &[u8],
    now: i64,
) -> rusqlite::Result<()> {
    let at = params![z, x, row(z, y)];
    let save = db.transaction()?;
    if blob.is_empty() {
        save.execute(DELETE_TILE, at)?;
    } else {
        save.execute(INSERT_TILE, params![z, x, row(z, y), blob])?;
        save.execute(ADD_METADATA, params!["format", format_of(blob)])?;
        save.execute(ADD_METADATA, params!["minzoom", z])?;
        save.execute(ADD_METADATA, params!["maxzoom", z])?;
        save.execute(WIDEN_ZOOMS, params![z])?;
    }
    save.execute(INSERT_DATE, params![z, x, row(z, y), now])?;
    save.commit()
}

/// The `format` metadata of a tile's bytes; vector tiles are `pbf`.
fn format_of(blob: &[u8]) -> &'static str {
    match blob {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, ..] => "jpg",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        [b'G', b'I', b'F', ..] => "gif",
        _ => "pbf",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        prepare(&db, "osm").unwrap();
        db
    }

    fn metadata(db: &Connection, name: &str) -> Option<String> {
        db.query_row("SELECT value FROM metadata WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .optional()
        .unwrap()
    }

    #[test]
    fn tiles_are_stored_the_way_other_programs_read_them() {
        let mut db = file();
        let png = b"\x89PNG tile";
        insert(&mut db, 3, 5, 1, png, 100).unwrap();
        let (column, tms_row, data): (u32, u32, Vec<u8>) = db
            .query_row(
                "SELECT tile_column, tile_row, tile_data FROM tiles WHERE zoom_level = 3",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((column, tms_row, data.as_slice()), (5, 6, &png[..]));
        assert_eq!(metadata(&db, "name").as_deref(), Some("osm"));
        assert_eq!(metadata(&db, "format").as_deref(), Some("png"));

        insert(&mut db, 7, 0, 0, png, 100).unwrap();
        insert(&mut db, 5, 0, 0, png, 100).unwrap();
        assert_eq!(metadata(&db, "minzoom").as_deref(), Some("3"));
        assert_eq!(metadata(&db, "maxzoom").as_deref(), Some("7"));
    }

    #[test]
    fn a_tile_comes_back_with_its_date_and_a_missing_mark_has_no_bytes() {
        let mut db = file();
        assert_eq!(get(&db, 3, 5, 1, true).unwrap(), None);
        insert(&mut db, 3, 5, 1, b"tile", 100).unwrap();
        let tile = get(&db, 3, 5, 1, true).unwrap().unwrap();
        assert_eq!((tile.s, tile.b, tile.d), (4, Some(b"tile".to_vec()), 100));
        let info = get(&db, 3, 5, 1, false).unwrap().unwrap();
        assert_eq!((info.s, info.b), (4, None));

        insert(&mut db, 3, 5, 1, b"", 200).unwrap();
        let mark = get(&db, 3, 5, 1, true).unwrap().unwrap();
        assert_eq!((mark.s, mark.b, mark.d), (0, None, 200));
        let tiles: i64 = db
            .query_row("SELECT count(*) FROM tiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tiles, 0);
    }

    #[test]
    fn a_file_from_elsewhere_is_read_without_changes() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE map (zoom_level, tile_column, tile_row, tile_id);
             CREATE TABLE images (tile_id, tile_data);
             CREATE VIEW tiles AS SELECT zoom_level, tile_column, tile_row, tile_data
               FROM map JOIN images USING (tile_id);
             INSERT INTO map VALUES (1, 0, 0, 'a');
             INSERT INTO images VALUES ('a', x'1F8B00');",
        )
        .unwrap();
        prepare_read_only(&db).unwrap();
        let tile = get(&db, 1, 0, 1, true).unwrap().unwrap();
        assert_eq!((tile.s, tile.b, tile.d), (3, Some(vec![0x1F, 0x8B, 0]), 0));
        let main_tables: i64 = db
            .query_row(
                "SELECT count(*) FROM main.sqlite_master WHERE name = 'maptorium_tiles'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(main_tables, 0);
    }

    #[test]
    fn formats_are_told_by_their_bytes() {
        assert_eq!(format_of(b"\xFF\xD8\xFF\xE0"), "jpg");
        assert_eq!(format_of(b"RIFF\0\0\0\0WEBPVP8"), "webp");
        assert_eq!(format_of(b"\x1A\x02"), "pbf");
    }
}
