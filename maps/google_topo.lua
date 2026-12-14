return {
  id = "google_topo",
  type = "map",
  name = "Google Topo",
  submenu = "Google",
  tileSize = 256,
  content = "image/jpeg",
  format = "raster",
  encoding = "none",
  storage = "google_topo",
  url = "https://mt{s}.google.com/vt/lyrs=p&x={x}&y={y}&z={z}",
  subdomains = { "0", "1", "2", "3" },
}
