return {
  id = "mapbox3d",
  type = "layer",
  name = "MapBox 3D Tiles",
  submenu = "MapBOX",
  tileSize = 256,
  content = "application/x-protobuf",
  format = "vector",
  encoding = "none",
  storage = "mapbox3d",
  url = "https://api.mapbox.com/v4/mapbox.mapbox-bathymetry-v2,mapbox.mapbox-streets-v8,mapbox.mapbox-terrain-v2,mapbox.mapbox-models-v1/{z}/{x}/{y}.vector.pbf?sku=101EqLAievT4q&access_token={key}",
}
