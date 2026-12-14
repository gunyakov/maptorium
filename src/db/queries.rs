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

pub const CREATE_DB: [&str; 7] = [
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
];
