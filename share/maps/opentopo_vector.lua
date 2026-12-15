return {
  id = "opentopomapvector",
  type = "layer",
  name = "Vector",
  submenu = "OpenTopoMap",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "OpenTopoMap_Vector",
  url = "https://opentopomap.org/otm/{z}/{x}/{y}.pbf",
  style = { "opentopomap" },
}
