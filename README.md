# Maptorium

Offline map tile server. Sits in the tray, serves the web UI to any browser,
caches tiles in the SAS.Planet SQLite layout (old Maptorium caches work as is).
Rust rewrite of `maptorium-server`, without Electron and Node.

## Files

Data folder: `%APPDATA%\Maptorium` on Windows, `~/.config/Maptorium` on Linux
(the same folder the old app used; its `config.user.json` is taken over on first start).

| File | What |
|---|---|
| `server.json` | sections of the old `config.ts`: `service` (host, port), `db` (ReadOnly, OpenTime), `network.request` (userAgent, timeout); plus `paths` (ui, maps, storage) |
| `settings.json` | the web UI's settings (`/core/default`) |
| `maps/*.lua` | one map per file; written on first start, then yours to edit |
| `storage/` | tile cache of maps without their own folder |
| `app.db` | users, their POI sets, recorded GPS routes, saved styles (the old `POI.db3` is renamed) |

The built web UI (`maptorium-ui`, `quasar build`) goes into `public_html`
next to the executable, or wherever `server.json` → `paths.ui` points.

## Users

On first start the UI asks for a name and password: that user is the admin and can add
or remove others (user menu → Users). Each user has an own POI set (marks, lines,
polygons and their folders), kept on the server, so it is the same on every device.
POI a browser kept before (in localStorage) move to the server on the first login there.
Tiles, maps, settings, GPS and recorded routes are shared by all users.

## Maps in Lua

```lua
return {
  -- the same fields as MapInfo in the old server
  id = "osm", type = "map", name = "OpenStreetMap", submenu = "OSM",
  tileSize = 256, content = "image/png", format = "raster", encoding = "none",
  storage = "OSM",                      -- cache folder name
  url = "https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png",
  subdomains = { "a", "b", "c" },       -- {s}; {key} is the map's API key
  headers = { Referer = "https://example.org/" },
}
```

`url` can be a function `url(z, x, y, key)` returning the address. It may use
`http.get(url, headers)` (body as a string, error unless 2xx),
`cache(name, seconds, fill)` (keeps a value, e.g. a token) and `now()`.
Scripts get no file or process access. Tray → *Reload maps* applies changes.

## Code layout

Mirrors the Node server, file for file:

| Node (maptorium-server) | Rust |
|---|---|
| `server.ts` | `src/server.rs` |
| `config/config.ts`, `config/index.ts` | `src/config/config.rs`, `src/config/mod.rs` |
| `DB/TileStorage.ts` (`TileStorage`) | `src/db/tile_storage.rs` (`TileStorage`) |
| `src/map.ts` (`MapHandler`) | `src/map.rs` (`MapHandler`) |
| `maps/index.ts`, `maps/*.ts` | `src/maps/mod.rs`, `src/maps/lua.rs` + `maps/*.lua` |
| `src/http-engine.ts` | `src/http_engine.rs` |
| `routes/tile.ts`, `routes/core.ts` | `src/routes/tile.rs`, `src/routes/core.rs` |
| `src/io.ts`, `src/statistics.ts`, `src/enum.ts` | `src/io.rs`, `src/statistics.rs`, `src/enums.rs` |
| `src/appDatabase.ts`, `DB/queries.ts` | `src/app_database.rs`, `src/db/queries.rs` |
| `src/poi.ts` (`POIHandler`) | `src/poi.rs` (`PoiHandler`): routes, and the per-user POI set |
| — (new) | `src/users.rs` (`UsersHandler`), `src/routes/auth.rs`, `src/routes/poi.rs` |
| `src/userStyles.ts`, `routes/userStyles.ts` | `src/user_styles.rs`, `src/routes/user_styles.rs` |
| `gps/gps.ts`, `gps/gps_core.ts`, `gps/gps_tcp.ts`, `routes/gps.ts` | `src/gps/mod.rs`, `src/gps/gps_core.rs`, `src/gps/gps_tcp.rs`, `src/routes/gps.rs` |

## Status

Done: tray, settings, Lua maps, tile cache and download modes, `/core/*`, Socket.IO keep-alive and stats,
GPS over TCP from maptorium-gps-gate (`/gps/*`, route recording in `app.db`), saved user styles (`/userStyles`),
users with logins and a POI set per user (`/auth/*`, `/poi`).
To do: jobs (download/generate), cached-map view, file dialog API, styles, contour lines.

GPS: the server reads NMEA over TCP only (default `127.0.0.1:2947`, the gate's output).
Serial ports and other sources belong to maptorium-gps-gate.
