return {
  id = "mapbox_layer",
  type = "layer",
  name = "MapBox Vector",
  submenu = "MapBOX",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "mapbox",
  url = "https://api.maptiler.com/tiles/v3-openmaptiles/{z}/{x}/{y}.pbf?key={key}",
  style = { "bright_overlay", "liberty_overlay", "dark_overlay", "light_overlay", "streets_overlay", "toner_overlay", "winter_overlay", "dataviz_overlay", "osm_overlay" },
  innerID = "mapbox",
}
