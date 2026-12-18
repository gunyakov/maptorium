# Maptorium

Offline map tile server. Sits in the tray (or runs headless on a server), serves the web UI to any browser,
caches tiles in the SAS.Planet SQLite layout (old Maptorium caches work as is)
or in MBTiles files.
Rust rewrite of `maptorium-server`, without Electron and Node.

## Starting

On a desktop, `maptorium` shows a splash with the logo while it starts; it closes once
the server listens (or on a click), and the tray icon stays: *Open Maptorium*,
*Reload maps*, *Quit*. On Windows a failed start is told in a message box.

`maptorium --headless` is for a machine without a screen, such as a VPS reached over ssh:
no splash, no tray, the log goes to the console, Ctrl+C or SIGTERM stops it. On Linux
it is chosen by itself when neither `DISPLAY` nor `WAYLAND_DISPLAY` is set. The server listens
on all addresses, port 9009 (`service` in `server.json`), so the UI is at
`http://<server>:9009/`.
`--data DIR` takes another data folder; `--help` lists the options.

As a systemd service, for example `/etc/systemd/system/maptorium.service`:

```ini
[Unit]
Description=Maptorium map server
After=network-online.target

[Service]
User=maptorium
ExecStart=/usr/bin/maptorium --headless
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

## Files

Data folder: `%APPDATA%\Maptorium` on Windows, `~/.config/Maptorium` on Linux
(the same folder the old app used; its `config.user.json` is taken over on first start).

| File | What |
|---|---|
| `server.json` | sections of the old `config.ts`: `service` (host, port, threads per download job), `db` (ReadOnly, OpenTime), `network.request` (userAgent, timeout), `network.proxy` (see Proxy and Tor); plus `paths` (ui, maps, storage, share) |
| `settings.json` | the web UI's settings (`/core/default`) |
| `maps/*.lua` | your own maps; a file named like an installed script replaces it, an empty one hides that map |
| `maps/styles/<name>/` | your own map styles; one with an installed style's name replaces it |
| `fonts/` | your own label fonts, looked up before the installed ones |
| `storage/` | tile cache of maps without their own folder |
| `app.db` | users, their POI sets, recorded GPS routes, saved styles (the old `POI.db3` is renamed) |

## Installed files

The package puts read-only files in one folder, `paths.share`: `/usr/share/maptorium` for
the deb and rpm (found as `../share/maptorium` from `/usr/bin/maptorium`), the program
folder for the Windows installer (next to the exe; also for a portable copy).

| In `share` | What | From |
|---|---|---|
| `maps/*.lua` | the map scripts | `share/maps` in this repo |
| `styles/<name>/` | map styles: `style.json` and its sprites | `share/styles` in this repo |
| `fonts/` | label fonts (glyph `.pbf` per font and range) | `share/fonts` in this repo |
| `public_html/` | the built web UI (default for `paths.ui`) | `maptorium-ui`, `quasar build` |

They are not built into the program: the installer brings them, updates replace them,
and the user's own files in the data folder take precedence. Running from the repo, set
`"paths": { "share": "<repo>/share", "ui": "<repo>/public_html" }` in `server.json`.

## Packages

| Package | Where it puts things | Made by |
|---|---|---|
| deb (amd64, arm64) | `/usr/bin/maptorium`, `/usr/share/maptorium/{maps,styles,fonts,public_html}`, menu entry, icons | `packaging/build-deb.sh` |
| rpm (openSUSE, Fedora; x86_64, aarch64) | the same | openSUSE Build Service, `packaging/obs/publish.sh` |
| Windows installer (Inno Setup) | `maptorium.exe` with `maps`, `styles`, `fonts`, `public_html` beside it, in Program Files or, without admin rights, in the user's programs; optional start with Windows | `packaging/build-windows.sh` |
| Windows portable zip | the same folder, run from anywhere | `packaging/build-windows.sh` |

Every package carries the built web UI. `packaging/build-ui.sh` builds it from a
`maptorium-ui` checkout next to this repo into `public_html/`; every package script
stops when it is missing. Uninstalling leaves the data folder (settings, own maps,
tile cache) alone, and an update replaces the installed files as a whole.

Release: tag `v<version>` (must match Cargo.toml) → `.github/workflows/release.yml`
builds the UI (from `maptorium-ui` main, or `ui_ref` in a manual run), tests, and
publishes the debs, the Windows installer and the zip as a GitHub release. The rpms:
`packaging/build-ui.sh`, then `packaging/obs/publish.sh <osc checkout> v<version>`.

## Users

On first start the UI asks for a name and password: that user is the admin and can add
or remove others (user menu → Users). Each user has an own POI set (marks, lines,
polygons and their folders), kept on the server, so it is the same on every device.
POI a browser kept before (in localStorage) move to the server on the first login there.
Tiles, maps, settings, GPS and recorded routes are shared by all users.

What a user may do:

| | Users | Admins |
|---|---|---|
| Switch maps and layers, apply saved styles, see GPS and routes | yes | yes |
| Own POI set | yes | yes |
| Map settings (cache folder, API key), network mode, server proxy, GPS service and recording, saving styles | — | yes |
| Download and generate jobs (`/job/*`) | — | yes |
| Browse the server's folders to pick a cache folder (`/fs/*`) | — | yes |
| Add and remove users | — | yes |

Without a login only the UI's files and tiles answer (other programs may read tiles, as before).

## Download jobs

Right-click a polygon → *Download*: the job fetches every tile the polygon touches at the
chosen zooms (`service.threads` at a time), skips cached ones unless told to overwrite them
(all, or those stored before a date). Jobs run one after another; the job manager (View menu)
shows progress and starts, stops, moves and deletes them. The queue lives in memory:
a restart empties it. On the *Network* tab a job may get its own user agent, timeout,
delay and proxy.

## Proxy and Tor

The server's proxy carries every request to tile sources (map browsing, download jobs,
map scripts). An admin sets it in *File → Preferences → Server proxy*: it is checked,
saved to `server.json` → `network.proxy` and used at once, no restart (a job already
running with its own network settings keeps the proxy it started with). `server.json`
may also be edited with the server stopped; a wrong entry there stops the start with the
reason.

```json
"proxy": {
  "enable": true,
  "server": { "protocol": "socks", "host": "127.0.0.1", "port": 9050 },
  "authRequired": false,
  "auth": { "username": "", "password": "" },
  "tor": { "enable": true, "password": "secret", "controlPort": 9051 }
}
```

`protocol`: `http`, `https`, `socks` (SOCKS5, names resolved by the proxy: use it for
Tor), `socks5` (names resolved here), `socks4`, `socks4a`. With `tor.enable`, a 403 from a
source asks Tor on the proxy's host for a new exit (`SIGNAL NEWNYM`, at most once in
10 s); `tor.password` is the plain password whose hash is `HashedControlPassword` in
torrc (the old server sent the hash itself, which Tor refuses).

A download job with its own proxy (job dialog → *Network* → *Custom network settings* →
*Own proxy*) uses that one instead, without Tor; with the box off it keeps the server's.
The old server's start-up check of the outside IP (2ip.ru) is not ported.

## Generate jobs

Right-click a polygon → *Generate zooms*: lower zooms are drawn from the tiles already
cached at a base zoom, so an area downloaded at zoom 14 can be seen from zoom 10 without
downloading zooms 10–13. Each new tile is made of the 4 tiles under it (*Draw from the
previous zoom*, the highest zoom first) or straight from the base zoom (at most 8 zooms
up for 256 px tiles). Cached tiles are kept unless *Overwrite existing tiles*; *Complete
tiles only* skips a tile when one of its source tiles is missing. Tiles are written in
the map's format (JPEG on white for JPEG maps, PNG or WebP otherwise). Image maps only.
Generate jobs share the queue and the job manager with download jobs.

## Tile cache: folder or MBTiles

Each map keeps its tiles in one of two ways, told by the storage path
(*Maps → map → settings*, or `storage` in the map script):

- **a folder**: the SAS.Planet layout, `z{z+1}/{x/1024}/{y/1024}/{x/256}.{y/256}.sqlitedb`.
  A huge cache is split into many small SQLite files, none of them large;
- **a `*.mbtiles` file**: the whole cache in one file that QGIS, tileserver-gl,
  OsmAnd, Locus and other programs open. The picker lists `.mbtiles` files beside
  folders and makes a new empty one (the second button). A file made elsewhere can be
  picked too: the server reads it, and writes to it unless `db.ReadOnly` is set.

Both are read and written alike by tile requests, download and generate jobs, contour
lines and the cached-map view. In an MBTiles file rows count from the bottom, as the
format says; `metadata` gets `name`, `format` (from the first tile), `minzoom` and
`maxzoom`. Save dates and "the source has no tile here" marks go to an extra table
`maptorium_tiles`, which other programs ignore. Tiles are stored as the source sends
them, so vector tiles are gzipped only when the map's `encoding` says so.

## Cached-map view

Right-click a polygon → *Cached map*: cells over the map show which tiles of the chosen
map and zoom are cached (green), known to be empty at the source (red) or missing (black).
Any logged-in user may ask; the view goes only to that user's tabs and follows running
download jobs live. Up to 200 000 tiles per view.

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

A map whose tiles take the user's API key has `{key}` in its `url` (or `apiKey = true`
beside a `url` function); only such maps get an `apiKey` in `/core/maps`, and the UI asks
for a key before showing them.

### Contour lines

Instead of `url`, a `contour` table makes the server draw contour lines (vector tiles,
layer `contours`, with `ele` in metres and `level`) from another map's elevation tiles:

```lua
contour = {
  dem = "opentopomaphillshade",  -- the map with the heights
  encoding = "terrarium",        -- or "mapbox" (Terrain-RGB)
  maxzoom = 15,                  -- the DEM's finest zoom; finer tiles stretch it
  levels = { [10] = { 50, 1000 }, [12] = { 10, 100 } },  -- from a zoom on: metres between thin, then thick lines
},
```

Drawn tiles are cached like downloaded ones, and so are the DEM tiles they read, so the
lines work offline and download jobs can fill an area. Where the DEM has no tile at a
zoom (mapterhorn stops at 12 over Sofia, for instance), the nearest coarser one, up to
5 zooms back, is stretched; a missing neighbour tile repeats the edge instead of
inventing a cliff (the old server read it as 0 m). At most 4 tiles are drawn at a time.

`style = { "bright", "dark" }` names the MapLibre styles of a vector map (the first is
the default; the UI lets the user switch between them). A name is a folder with a
`style.json`, looked up in `maps/styles` of the data folder, then in the installed
`styles`. A name found in neither is left out of the map's list, with a warning in the
log. The UI reads them at `/json/<name>/style.json` and fonts at `/json/fonts/...`.
To add a style: put its folder into `maps/styles`, add its name to the script, reload maps.

To change an installed map, copy its script into the data folder's `maps` and edit the
copy; to drop one, leave an empty file of that name there. Updates bring new and fixed
installed scripts; your copies stay as they are. Data folders from before 2026-12-15
hold copies of every script written on first start: delete the ones you did not edit,
or they keep hiding the installed versions.

## Code layout

Mirrors the Node server, file for file:

| Node (maptorium-server) | Rust |
|---|---|
| `server.ts` | `src/server.rs` |
| `config/config.ts`, `config/index.ts` | `src/config/config.rs`, `src/config/mod.rs` |
| `DB/TileStorage.ts` (`TileStorage`) | `src/db/tile_storage.rs` (`TileStorage`) |
| `src/map.ts` (`MapHandler`) | `src/map.rs` (`MapHandler`) |
| `maps/index.ts`, `maps/*.ts` | `src/maps/mod.rs`, `src/maps/lua.rs` + `share/maps/*.lua` |
| `src/http-engine.ts` | `src/http_engine.rs` |
| `src/tor.ts`, proxy part of `src/http-engine.ts` | `src/proxy.rs` |
| `maps/opentopo_contour.ts` (maplibre-contour) | `src/contour/` + `share/maps/opentopo_contour.lua` |
| `routes/tile.ts`, `routes/core.ts` | `src/routes/tile.rs`, `src/routes/core.rs` |
| `src/io.ts`, `src/statistics.ts`, `src/enum.ts` | `src/io.rs`, `src/statistics.rs`, `src/enums.rs` |
| `src/appDatabase.ts`, `DB/queries.ts` | `src/app_database.rs`, `src/db/queries.rs` |
| `src/poi.ts` (`POIHandler`) | `src/poi.rs` (`PoiHandler`): routes, and the per-user POI set |
| — (new) | `src/users.rs` (`UsersHandler`), `src/routes/auth.rs`, `src/routes/poi.rs` |
| `helpers/cachedMaps.ts`, `routes/map.ts` | `src/cached_map.rs` (`CachedMaps`), `src/routes/map.rs` |
| `src/jobmanager.ts`, `src/downloader.ts`, `src/generator.ts`, `helpers/tilesList.ts`, `routes/job.ts` | `src/job_manager.rs` (`JobManager`), `src/downloader.rs` (`Downloader`), `src/generator.rs` (`Generator`), `src/tiles_list.rs`, `src/routes/job.rs` |
| `routes/fs.ts` | `src/routes/fs.rs` (folders and MBTiles files) |
| — (new) | `src/db/mbtiles.rs` (MBTiles cache) |
| `src/userStyles.ts`, `routes/userStyles.ts` | `src/user_styles.rs`, `src/routes/user_styles.rs` |
| `gps/gps.ts`, `gps/gps_core.ts`, `gps/gps_tcp.ts`, `routes/gps.ts` | `src/gps/mod.rs`, `src/gps/gps_core.rs`, `src/gps/gps_tcp.rs`, `src/routes/gps.rs` |

## Status

Done: tray, settings, Lua maps, tile cache and download modes, `/core/*`, Socket.IO keep-alive and stats,
GPS over TCP from maptorium-gps-gate (`/gps/*`, route recording in `app.db`), saved user styles (`/userStyles`),
users with logins and a POI set per user (`/auth/*`, `/poi`), admin-only settings, download and generate jobs (`/job/*`), cached-map view (`/map/cached/poi`), folder picker (`/fs/*`).
Map styles and fonts are files installed beside the program (see Installed files).
Contour lines are drawn from DEM tiles (`contour` in a map script).
A map's cache is a SAS.Planet folder or an MBTiles file.
Packages: deb, rpm (OBS), Windows installer and portable zip (see Packages).

GPS: the server reads NMEA over TCP only (default `127.0.0.1:2947`, the gate's output).
Serial ports and other sources belong to maptorium-gps-gate.
