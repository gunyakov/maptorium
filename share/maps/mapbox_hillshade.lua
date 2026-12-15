return {
  id = "mapboxhillshade",
  type = "layer",
  name = "Hillshade",
  submenu = "MapBOX",
  tileSize = 512,
  content = "image/webp",
  format = "raster",
  encoding = "none",
  storage = "mapboxhillshade",
  url = "https://api.maptiler.com/tiles/hillshade/{z}/{x}/{y}.webp?key={key}",
}
