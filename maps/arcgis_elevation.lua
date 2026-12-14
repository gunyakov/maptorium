return {
  id = "arcgiselevation",
  type = "map",
  name = "ArcGIS Elevation",
  submenu = "ArcGIS",
  tileSize = 256,
  content = "image/jpeg",
  format = "raster",
  encoding = "none",
  storage = "ArcGIS_Elevation",
  url = "https://server.arcgisonline.com/arcgis/rest/services/Elevation/World_Hillshade/MapServer/tile/{z}/{y}/{x}",
}
