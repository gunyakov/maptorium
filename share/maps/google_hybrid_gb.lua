-- Old Google API: zoom is counted from the other end (17 = world).
return {
  id = "googlehybgb",
  type = "layer",
  name = "Google Hybrid (GB)",
  submenu = "Google",
  tileSize = 256,
  content = "image/png",
  format = "raster",
  encoding = "none",
  storage = "BothGB",
  url = function(z, x, y)
    return ("http://mt.google.com/vt/lyrs=h@169000000&hl=gb&zoom=%d&x=%d&y=%d&s=Gali")
      :format(17 - z, x, y)
  end,
}
