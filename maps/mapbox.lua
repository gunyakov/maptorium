return {
  id = "mapbox",
  type = "map",
  name = "MapBox Vector",
  submenu = "MapBOX",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "mapbox",
  url = "https://api.maptiler.com/tiles/v3-openmaptiles/{z}/{x}/{y}.pbf?key={key}",
  style = { "bright", "liberty", "dark", "light", "streets", "toner", "winter", "dataviz", "osm" },
  innerID = "mapbox",
}
