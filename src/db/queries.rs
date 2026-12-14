//! SQL for `app.db` (DB/queries.ts), same names and tables as the old server.

pub const INSERT_ROUTE: &str = "INSERT INTO routeList('name', 'distance') VALUES(?1, ?2);";
pub const INSERT_ROUTE_POINT: &str =
    "INSERT INTO routeCoords('routeID', 'lat', 'lng', 'date') VALUES(?1, ?2, ?3, ?4);";
pub const SELECT_ROUTE_POINTS: &str =
    "SELECT lat, lng FROM routeCoords WHERE routeID = ?1 ORDER BY date, ID ASC;";
pub const SELECT_LAST_ROUTE: &str = "SELECT MAX(ID) as IDMAX FROM routeList;";
pub const SELECT_ALL_ROUTES: &str = "SELECT ID, name, distance FROM routeList ORDER BY ID;";

pub const SELECT_ALL_STYLES: &str =
    "SELECT ID, name, created, updated FROM styles ORDER BY name COLLATE NOCASE;";
pub const SELECT_STYLE_BY_ID: &str =
    "SELECT ID, name, style, created, updated FROM styles WHERE ID = ?1;";
pub const SELECT_STYLE_BY_NAME: &str = "SELECT ID FROM styles WHERE name = ?1;";
pub const INSERT_STYLE: &str =
    "INSERT INTO styles('name', 'style', 'created', 'updated') VALUES(?1, ?2, ?3, ?4);";
pub const UPDATE_STYLE_BY_NAME: &str =
    "UPDATE styles SET style = ?1, updated = ?2 WHERE name = ?3;";
pub const DELETE_STYLE_BY_ID: &str = "DELETE FROM styles WHERE ID = ?1;";

pub const COUNT_USERS: &str = "SELECT COUNT(*) FROM users;";
/// Inserts only while there are no users: the first user, made at setup.
pub const INSERT_FIRST_USER: &str = "INSERT INTO users('name', 'password', 'admin', 'created') SELECT ?1, ?2, 1, ?3 WHERE NOT EXISTS (SELECT 1 FROM users);";
pub const INSERT_USER: &str =
    "INSERT INTO users('name', 'password', 'admin', 'created') VALUES(?1, ?2, ?3, ?4);";
pub const SELECT_USER_BY_NAME: &str =
    "SELECT ID, name, admin, password FROM users WHERE name = ?1;";
pub const SELECT_USER_BY_ID: &str = "SELECT ID, name, admin, password FROM users WHERE ID = ?1;";
pub const SELECT_ALL_USERS: &str =
    "SELECT ID, name, admin FROM users ORDER BY name COLLATE NOCASE;";
pub const UPDATE_USER_PASSWORD: &str = "UPDATE users SET password = ?1 WHERE ID = ?2;";
pub const DELETE_USER: &str = "DELETE FROM users WHERE ID = ?1;";
pub const INSERT_SESSION: &str =
    "INSERT INTO sessions('token', 'userID', 'created') VALUES(?1, ?2, ?3);";
pub const SELECT_SESSION_USER: &str = "SELECT u.ID, u.name, u.admin FROM sessions s JOIN users u ON u.ID = s.userID WHERE s.token = ?1;";
pub const DELETE_SESSION: &str = "DELETE FROM sessions WHERE token = ?1;";
pub const DELETE_USER_SESSIONS: &str = "DELETE FROM sessions WHERE userID = ?1;";

pub const SELECT_POI_FOLDERS: &str =
    "SELECT ID, name, parentID FROM poiFolder WHERE userID = ?1 ORDER BY rowid;";
pub const UPSERT_POI_FOLDER: &str = "INSERT INTO poiFolder('userID', 'ID', 'name', 'parentID') VALUES(?1, ?2, ?3, ?4) ON CONFLICT(userID, ID) DO UPDATE SET name = excluded.name, parentID = excluded.parentID;";
pub const DELETE_POI_FOLDER: &str = "DELETE FROM poiFolder WHERE userID = ?1 AND ID = ?2;";
pub const SELECT_POI_FEATURES: &str =
    "SELECT feature FROM poiFeature WHERE userID = ?1 ORDER BY rowid;";
/// Keeps the row (and so the order) of a feature that is changed.
pub const UPSERT_POI_FEATURE: &str = "INSERT INTO poiFeature('userID', 'ID', 'feature') VALUES(?1, ?2, ?3) ON CONFLICT(userID, ID) DO UPDATE SET feature = excluded.feature;";
pub const DELETE_POI_FEATURE: &str = "DELETE FROM poiFeature WHERE userID = ?1 AND ID = ?2;";
pub const SELECT_POI_META: &str = "SELECT counters, style FROM poiMeta WHERE userID = ?1;";
pub const UPSERT_POI_META_COUNTERS: &str = "INSERT INTO poiMeta('userID', 'counters') VALUES(?1, ?2) ON CONFLICT(userID) DO UPDATE SET counters = excluded.counters;";
pub const UPSERT_POI_META_STYLE: &str = "INSERT INTO poiMeta('userID', 'style') VALUES(?1, ?2) ON CONFLICT(userID) DO UPDATE SET style = excluded.style;";
pub const DELETE_USER_POI: [&str; 3] = [
    "DELETE FROM poiFolder WHERE userID = ?1;",
    "DELETE FROM poiFeature WHERE userID = ?1;",
    "DELETE FROM poiMeta WHERE userID = ?1;",
];

pub const CREATE_DB: &[&str] = &[
    r#"CREATE TABLE IF NOT EXISTS "category" (
    "ID"	INTEGER UNIQUE,
    "name"	TEXT NOT NULL,
    "parentID"	INTEGER,
    "order"	INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "messages" (
    "ID"	INTEGER UNIQUE,
    "message"	TEXT,
    "readed"	INTEGER DEFAULT 0,
    "date"	INTEGER,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "poi" (
    "ID"	INTEGER UNIQUE,
    "categoryID"	INTEGER NOT NULL,
    "name"	TEXT NOT NULL,
    "type"	TEXT NOT NULL,
    "color"	TEXT,
    "width"	INTEGER NOT NULL DEFAULT 1,
    "fillColor"	TEXT,
    "fillOpacity"	REAL,
    "visible"	INTEGER,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "points" (
    "ID"	INTEGER UNIQUE,
    "poiID"	INTEGER,
    "lat"	INTEGER,
    "lng"	INTEGER,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "routeCoords" (
    "ID"	INTEGER NOT NULL UNIQUE,
    "routeID"	INTEGER NOT NULL,
    "lat"	REAL NOT NULL,
    "lng"	REAL NOT NULL,
    "date"	INTEGER,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "routeList" (
    "ID"	INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT UNIQUE,
    "name"	TEXT,
    "distance"	INTEGER
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "styles" (
    "ID"	INTEGER UNIQUE,
    "name"	TEXT NOT NULL UNIQUE,
    "style"	TEXT NOT NULL,
    "created"	INTEGER NOT NULL,
    "updated"	INTEGER NOT NULL,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "users" (
    "ID"	INTEGER UNIQUE,
    "name"	TEXT NOT NULL UNIQUE COLLATE NOCASE,
    "password"	TEXT NOT NULL,
    "admin"	INTEGER NOT NULL DEFAULT 0,
    "created"	INTEGER NOT NULL,
    PRIMARY KEY("ID" AUTOINCREMENT)
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "sessions" (
    "token"	TEXT NOT NULL PRIMARY KEY,
    "userID"	INTEGER NOT NULL,
    "created"	INTEGER NOT NULL
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "poiFolder" (
    "userID"	INTEGER NOT NULL,
    "ID"	TEXT NOT NULL,
    "name"	TEXT NOT NULL,
    "parentID"	TEXT,
    PRIMARY KEY("userID", "ID")
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "poiFeature" (
    "userID"	INTEGER NOT NULL,
    "ID"	TEXT NOT NULL,
    "feature"	TEXT NOT NULL,
    PRIMARY KEY("userID", "ID")
  )"#,
    r#"CREATE TABLE IF NOT EXISTS "poiMeta" (
    "userID"	INTEGER NOT NULL PRIMARY KEY,
    "counters"	TEXT,
    "style"	TEXT
  )"#,
];
