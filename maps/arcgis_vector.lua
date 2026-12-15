return {
  id = "arcgisvector",
  type = "map",
  name = "ArcGIS Vector",
  submenu = "ArcGIS",
  tileSize = 512,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "gzip",
  storage = "ArcGIS_Vector",
  url = "https://basemaps.arcgis.com/arcgis/rest/services/World_Basemap_v2/VectorTileServer/tile/{z}/{y}/{x}.pbf",
  style = { "arcgis" },
}
