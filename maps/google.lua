-- Google asks for the current imagery version; it is looked up once a day.
local function version()
  return cache("version", 86400, function()
    local ok, page = pcall(http.get, "https://maps.googleapis.com/maps/api/js")
    local found = ok and page:match("khms%d+%.googleapis%.com/kh%?v=(%d+)")
    return found or "917"
  end)
end

return {
  id = "googlesat",
  type = "map",
  name = "Google Satellite",
  submenu = "Google",
  tileSize = 256,
  content = "image/jpeg",
  format = "raster",
  encoding = "none",
  storage = "google",
  url = function(z, x, y)
    return ("https://mt%d.google.com/vt/lyrs=s&hl=en&v=%s&z=%d&x=%d&y=%d")
      :format(math.random(0, 3), version(), z, x, y)
  end,
}
