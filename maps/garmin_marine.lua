-- Tiles need a token that lives 5 minutes.
local site = { Referer = "https://maps.garmin.com/", Origin = "https://maps.garmin.com" }

local function token()
  return cache("token", 300, function()
    return http.get("https://mcv.marine.garmin.com/api/token", {
      ["X-API-Key"] = "0E0223B5-F24A-4494-9A60-A969CDE7FFAF",
      Referer = site.Referer,
      Origin = site.Origin,
    })
  end)
end

return {
  id = "garminmarine",
  type = "map",
  name = "Garmin Marine",
  submenu = "Marine",
  tileSize = 256,
  content = "image/png",
  format = "raster",
  encoding = "none",
  storage = "Garmin_marine",
  headers = site,
  url = function(z, x, y)
    local servers = { "", "1", "2", "3" }
    return ("https://mcv%s.marine.garmin.com/api/tile/%d/%d/%d.png?units=m&charttype=nav&safetydepth=5&token=%s")
      :format(servers[math.random(#servers)], z, x, y, token())
  end,
}
