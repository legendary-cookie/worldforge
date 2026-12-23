use std::f64::consts::PI;

const EARTH_RADIUS_M: f64 = 6_378_137.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    pub fn to_id(self) -> String {
        format!("t{:+05}{:+05}", self.tx, self.ty)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LocalProjector {
    pub origin_lat_rad: f64,
    pub origin_lon_rad: f64,
    cos_origin_lat: f64,
}

impl LocalProjector {
    pub fn new(origin_lat_deg: f64, origin_lon_deg: f64) -> Self {
        let origin_lat_rad = origin_lat_deg * PI / 180.0;
        let origin_lon_rad = origin_lon_deg * PI / 180.0;
        Self {
            origin_lat_rad,
            origin_lon_rad,
            cos_origin_lat: origin_lat_rad.cos().max(1e-6),
        }
    }

    pub fn project(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let lat = lat_deg * PI / 180.0;
        let lon = lon_deg * PI / 180.0;
        let x = EARTH_RADIUS_M * (lon - self.origin_lon_rad) * self.cos_origin_lat;
        let y = EARTH_RADIUS_M * (lat - self.origin_lat_rad);
        (x, y)
    }

    pub fn unproject(&self, x: f64, y: f64) -> (f64, f64) {
        let lat_rad = self.origin_lat_rad + (y / EARTH_RADIUS_M);
        let lon_rad = self.origin_lon_rad + (x / (EARTH_RADIUS_M * self.cos_origin_lat));
        (lat_rad * 180.0 / PI, lon_rad * 180.0 / PI)
    }
}

pub fn tile_id_for_xy(x: f64, y: f64, tile_size_m: f64) -> String {
    let tx = (x / tile_size_m).floor() as i32;
    let ty = (y / tile_size_m).floor() as i32;
    TileCoord { tx, ty }.to_id()
}
