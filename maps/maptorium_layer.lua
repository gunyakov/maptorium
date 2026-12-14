return {
  id = "maptorium_layer",
  type = "layer",
  name = "Maptorium Vector",
  submenu = "Maptorium",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "maptorium",
  url = "http://tiles.maptorium.net/{key}/v1/{z}/{x}/{y}.pbf",
  style = { "bright_overlay", "liberty_overlay", "dark_overlay", "light_overlay", "streets_overlay", "toner_overlay", "winter_overlay", "dataviz_overlay", "osm_overlay" },
  innerID = "maptorium",
}
