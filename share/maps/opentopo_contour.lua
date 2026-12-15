-- Contour lines drawn by the server from the Hillshade map's elevation
-- tiles (mapterhorn.com), with OpenTopoMap's spacing. No tile address: the
-- tiles are made here and cached like downloaded ones.
return {
  id = "opentopomapcontour",
  type = "layer",
  name = "Contours",
  submenu = "OpenTopoMap",
  tileSize = 512,
  attribution = "DEM: &copy; <a href='https://mapterhorn.com'>mapterhorn.com</a>",
  content = "application/x-protobuf",
  format = "vector",
  encoding = "none",
  storage = "OpenTopoMap_Contour",
  contour = {
    dem = "opentopomaphillshade",
    encoding = "terrarium",
    maxzoom = 15,
    -- From a zoom on: metres between thin lines, then between thick ones.
    levels = {
      [10] = { 50, 1000 },
      [11] = { 20, 500 },
      [12] = { 10, 100 },
      [15] = { 10, 50 },
    },
  },
  style = { "opentopomap-contour" },
}
