return {
  id = "osm",
  type = "map",
  name = "OSM",
  submenu = "",
  tileSize = 256,
  content = "image/png",
  format = "raster",
  encoding = "none",
  storage = "OSM",
  url = "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
  headers = { Referer = "https://maptorium.net/" },
}
