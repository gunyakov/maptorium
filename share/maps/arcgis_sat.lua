return {
  id = "arcgissat",
  type = "map",
  name = "ArcGIS Satellite",
  submenu = "ArcGIS",
  tileSize = 256,
  content = "image/jpeg",
  format = "raster",
  encoding = "none",
  storage = "ArcGIS_Sat",
  url = "https://services.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
}
