return {
  id = "maptorium",
  type = "map",
  name = "Maptorium Vector",
  submenu = "Maptorium",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "maptorium",
  url = "http://tiles.maptorium.net/{key}/v1/{z}/{x}/{y}.pbf",
  style = { "bright", "liberty", "dark", "light", "streets", "toner", "winter", "dataviz", "osm" },
  innerID = "maptorium",
}
