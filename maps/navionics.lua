-- Tiles need a token that lives 12 hours.
local site = { Referer = "https://maps.garmin.com/", Origin = "https://maps.garmin.com" }

local function token()
  return cache("token", 12 * 3600, function()
    return http.get(
      "https://tile1.navionics.com/tile/get_key/Navionics_webapi_04041/maps.garmin.com",
      site)
  end)
end

return {
  id = "navionics",
  type = "map",
  name = "Navionics",
  submenu = "Marine",
  tileSize = 256,
  content = "image/png",
  format = "raster",
  encoding = "none",
  storage = "Navionics",
  headers = site,
  url = function(z, x, y)
    return ("https://tile%d.navionics.com/tile/%d/%d/%d?LAYERS=config_1_1_0&TRANSPARENT=FALSE&theme=0&navtoken=%s")
      :format(math.random(1, 3), z, x, y, token())
  end,
}
