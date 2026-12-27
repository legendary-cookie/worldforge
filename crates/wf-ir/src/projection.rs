use std::f64::consts::PI;

const WGS84_A: f64 = 6_378_137.0;
const WGS84_F: f64 = 1.0 / 298.257_223_563;
const WGS84_E2: f64 = WGS84_F * (2.0 - WGS84_F);
const WGS84_EP2: f64 = WGS84_E2 / (1.0 - WGS84_E2);
const TM_K0: f64 = 0.9996;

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

/// Variable-width strict tile identifier parser supporting both classic 4-digit (`t+0000+0000`)
/// and 5–6-digit Earth-scale indices (`t+10000+0000`, `t+10018-0005`), while rejecting `-0000`,
/// path traversal, non-ASCII digits, and out-of-range magnitudes (`> 999_999`).
pub fn parse_tile_id(tile_id: &str) -> Option<(i32, i32)> {
    let bytes = tile_id.as_bytes();
    if bytes.len() < 11 || bytes.len() > 15 || bytes[0] != b't' {
        return None;
    }
    if !matches!(bytes[1], b'+' | b'-') {
        return None;
    }
    // Find second sign character after at least 4 ASCII digits (and at most 6)
    let mut split_idx = None;
    for (i, &b) in bytes.iter().enumerate().skip(2) {
        if matches!(b, b'+' | b'-') {
            split_idx = Some(i);
            break;
        }
        if !b.is_ascii_digit() {
            return None;
        }
    }
    let sep = split_idx?;
    let x_digits = sep - 2;
    let y_digits = bytes.len().checked_sub(sep + 1)?;
    if !(4..=6).contains(&x_digits) || !(4..=6).contains(&y_digits) {
        return None;
    }
    if !bytes[(sep + 1)..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let tx = tile_id[1..sep].parse::<i32>().ok()?;
    let ty = tile_id[sep..].parse::<i32>().ok()?;
    if (tx == 0 && bytes[1] == b'-') || (ty == 0 && bytes[sep] == b'-') {
        return None;
    }
    if tx.abs() > 999_999 || ty.abs() > 999_999 {
        return None;
    }
    // Reject non-canonical overpadded aliases such as `t+00001+0000` (P2-D)
    if (TileCoord { tx, ty }).to_id() != tile_id {
        return None;
    }
    Some((tx, ty))
}

fn meridional_arc(phi: f64) -> f64 {
    let e2 = WGS84_E2;
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    let c0 = 1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0;
    let c2 = 3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0;
    let c4 = 15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0;
    let c6 = 35.0 * e6 / 3072.0;
    WGS84_A * (c0 * phi - c2 * (2.0 * phi).sin() + c4 * (4.0 * phi).sin() - c6 * (6.0 * phi).sin())
}

/// Projection mode: local WGS-84 Transverse Mercator for city/region spans, or
/// origin-centered local scale-matched Web Mercator (EPSG:3857) for wide continental/global spans
/// where 6th-order Transverse Mercator series diverge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionKind {
    TransverseMercator,
    WebMercatorLocal,
}

/// Local projector centered at `(origin_lat_deg, origin_lon_deg)`.
#[derive(Debug, Clone, Copy)]
pub struct LocalProjector {
    pub origin_lat_rad: f64,
    pub origin_lon_rad: f64,
    pub kind: ProjectionKind,
    m0: f64,
    web_x0: f64,
    web_y0: f64,
    web_scale: f64,
}

pub const MAX_MERCATOR_LAT_DEG: f64 = 85.051_128;

fn web_mercator_xy(lat_deg: f64, lon_deg: f64) -> (f64, f64) {
    let lat = lat_deg.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG);
    let lon = lon_deg.clamp(-180.0, 180.0);
    let x = WGS84_A * lon.to_radians();
    let lat_rad = lat.to_radians();
    let y = WGS84_A * ((PI / 4.0 + lat_rad * 0.5).tan()).ln();
    (x, y)
}

impl LocalProjector {
    pub fn new(origin_lat_deg: f64, origin_lon_deg: f64) -> Self {
        let clamped_lat = origin_lat_deg.clamp(-84.0, 84.0);
        let origin_lat_rad = clamped_lat * PI / 180.0;
        let origin_lon_rad = origin_lon_deg * PI / 180.0;
        let (web_x0, web_y0) = web_mercator_xy(clamped_lat, origin_lon_deg);
        Self {
            origin_lat_rad,
            origin_lon_rad,
            kind: ProjectionKind::TransverseMercator,
            m0: meridional_arc(origin_lat_rad),
            web_x0,
            web_y0,
            web_scale: origin_lat_rad.cos().max(0.1),
        }
    }

    /// Creates a projector automatically switching to local scale-matched Web Mercator
    /// when `span_lon_deg > 12.0` OR `|origin_lat_deg| > 83.0` so continental, global, and
    /// high-polar spans (`84°–85°N/S`) never diverge or clamp at 84° (P1-C).
    pub fn new_for_span(origin_lat_deg: f64, origin_lon_deg: f64, span_lon_deg: f64) -> Self {
        if span_lon_deg.abs() > 12.0 || origin_lat_deg.abs() > 83.0 {
            let clamped_lat = origin_lat_deg.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG);
            let origin_lat_rad = clamped_lat * PI / 180.0;
            let origin_lon_rad = origin_lon_deg.clamp(-180.0, 180.0) * PI / 180.0;
            let (web_x0, web_y0) = web_mercator_xy(clamped_lat, origin_lon_deg);
            // Global / hemispheric spans (> 90 deg lon) use true equatorial Web Mercator scale (1.0)
            // so choosing an Antarctic/Arctic SW origin never collapses mid-latitude scale by cos(84°)!
            let web_scale = if span_lon_deg.abs() > 90.0 {
                1.0
            } else {
                origin_lat_rad.cos().max(0.1)
            };
            Self {
                origin_lat_rad,
                origin_lon_rad,
                kind: ProjectionKind::WebMercatorLocal,
                m0: meridional_arc(origin_lat_rad),
                web_x0,
                web_y0,
                web_scale,
            }
        } else {
            Self::new(origin_lat_deg, origin_lon_deg)
        }
    }

    /// Returns the projected full-globe longitudinal wrap circumference in meters for
    /// `WebMercatorLocal` projections so antimeridian-straddling tiles can align wrapped
    /// western/eastern vectors into the exact requesting tile frame (P1-B).
    pub fn web_circumference_m(&self) -> Option<f64> {
        if self.kind == ProjectionKind::WebMercatorLocal {
            Some(2.0 * PI * WGS84_A * self.web_scale)
        } else {
            None
        }
    }

    pub fn project(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        if self.kind == ProjectionKind::WebMercatorLocal {
            let (wx, wy) = web_mercator_xy(lat_deg, lon_deg);
            return (
                (wx - self.web_x0) * self.web_scale,
                (wy - self.web_y0) * self.web_scale,
            );
        }

        let phi = lat_deg.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG) * PI / 180.0;
        let lam = lon_deg.clamp(-180.0, 180.0) * PI / 180.0;
        let sin_phi = phi.sin();
        let cos_phi = phi.cos();
        let tan_phi = phi.tan();

        let n = WGS84_A / (1.0 - WGS84_E2 * sin_phi * sin_phi).sqrt();
        let t = tan_phi * tan_phi;
        let c = WGS84_EP2 * cos_phi * cos_phi;
        let mut dlam = lam - self.origin_lon_rad;
        if dlam > PI {
            dlam -= 2.0 * PI;
        } else if dlam < -PI {
            dlam += 2.0 * PI;
        }
        let a = cos_phi * dlam;
        let a2 = a * a;
        let a3 = a2 * a;
        let a4 = a2 * a2;
        let a5 = a4 * a;
        let a6 = a4 * a2;

        let x = TM_K0
            * n
            * (a + (1.0 - t + c) * a3 / 6.0
                + (5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * WGS84_EP2) * a5 / 120.0);

        let m = meridional_arc(phi);
        let y = TM_K0
            * ((m - self.m0)
                + n * tan_phi
                    * (a2 / 2.0
                        + (5.0 - t + 9.0 * c + 4.0 * c * c) * a4 / 24.0
                        + (61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * WGS84_EP2) * a6 / 720.0));
        (x, y)
    }

    /// Same as `unproject`, except longitudinal coordinates are NOT wrapped modulo 360° for
    /// `WebMercatorLocal` (and TM near ±180° stays unwrapped relative to `origin_lon`), so
    /// bounding-box coverage checks near the antimeridian (e.g. New Zealand at 166.4°E..179.9°E)
    /// never wrap `180.4°` into `-179.6°` and collapse east bounds (P1-01).
    pub fn unproject_unwrapped(&self, x: f64, y: f64) -> (f64, f64) {
        if self.kind == ProjectionKind::WebMercatorLocal {
            let wx = self.web_x0 + x / self.web_scale;
            let wy = self.web_y0 + y / self.web_scale;
            let lon_deg = (wx / WGS84_A) * 180.0 / PI;
            let lat_rad = 2.0 * (wy / WGS84_A).exp().atan() - PI * 0.5;
            let lat_deg = (lat_rad * 180.0 / PI).clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG);
            return (lat_deg, lon_deg);
        }
        let (lat_deg, lon_wrapped) = self.unproject(x, y);
        let origin_lon_deg = self.origin_lon_rad * 180.0 / PI;
        let mut lon = lon_wrapped;
        if x > 0.0 && lon < origin_lon_deg - 180.0 {
            lon += 360.0;
        } else if x < 0.0 && lon > origin_lon_deg + 180.0 {
            lon -= 360.0;
        }
        (lat_deg, lon)
    }

    pub fn unproject(&self, x: f64, y: f64) -> (f64, f64) {
        if self.kind == ProjectionKind::WebMercatorLocal {
            let wx = self.web_x0 + x / self.web_scale;
            let wy = self.web_y0 + y / self.web_scale;
            let lon_deg = (wx / WGS84_A) * 180.0 / PI;
            let lat_rad = 2.0 * (wy / WGS84_A).exp().atan() - PI * 0.5;
            let lat_deg = (lat_rad * 180.0 / PI).clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG);
            let lon_wrapped = ((lon_deg + 180.0).rem_euclid(360.0)) - 180.0;
            return (lat_deg, lon_wrapped);
        }

        let m = self.m0 + y / TM_K0;
        let e1 = (1.0 - (1.0 - WGS84_E2).sqrt()) / (1.0 + (1.0 - WGS84_E2).sqrt());
        let mu = m
            / (WGS84_A
                * (1.0
                    - WGS84_E2 / 4.0
                    - 3.0 * WGS84_E2 * WGS84_E2 / 64.0
                    - 5.0 * WGS84_E2.powi(3) / 256.0));
        let phi1 = mu
            + (3.0 * e1 / 2.0 - 27.0 * e1.powi(3) / 32.0) * (2.0 * mu).sin()
            + (21.0 * e1 * e1 / 16.0 - 55.0 * e1.powi(4) / 32.0) * (4.0 * mu).sin()
            + (151.0 * e1.powi(3) / 96.0) * (6.0 * mu).sin()
            + (1097.0 * e1.powi(4) / 512.0) * (8.0 * mu).sin();

        let sin_p1 = phi1.sin();
        let cos_p1 = phi1.cos().max(1e-6);
        let tan_p1 = phi1.tan();
        let n1 = WGS84_A / (1.0 - WGS84_E2 * sin_p1 * sin_p1).sqrt();
        let t1 = tan_p1 * tan_p1;
        let c1 = WGS84_EP2 * cos_p1 * cos_p1;
        let r1 = WGS84_A * (1.0 - WGS84_E2) / (1.0 - WGS84_E2 * sin_p1 * sin_p1).powf(1.5);
        let d = x / (n1 * TM_K0);
        let d2 = d * d;
        let d3 = d2 * d;
        let d4 = d2 * d2;
        let d5 = d4 * d;
        let d6 = d4 * d2;

        let lat_rad = phi1
            - (n1 * tan_p1 / r1)
                * (d2 / 2.0
                    - (5.0 + 3.0 * t1 + 10.0 * c1 - 4.0 * c1 * c1 - 9.0 * WGS84_EP2) * d4 / 24.0
                    + (61.0 + 90.0 * t1 + 298.0 * c1 + 45.0 * t1 * t1
                        - 252.0 * WGS84_EP2
                        - 3.0 * c1 * c1)
                        * d6
                        / 720.0);

        let lon_rad = self.origin_lon_rad
            + (d - (1.0 + 2.0 * t1 + c1) * d3 / 6.0
                + (5.0 - 2.0 * c1 + 28.0 * t1 - 3.0 * c1 * c1 + 8.0 * WGS84_EP2 + 24.0 * t1 * t1)
                    * d5
                    / 120.0)
                / cos_p1;

        (
            (lat_rad * 180.0 / PI).clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG),
            ((lon_rad * 180.0 / PI) + 180.0).rem_euclid(360.0) - 180.0,
        )
    }
}

pub fn tile_id_for_xy(x: f64, y: f64, tile_size_m: f64) -> String {
    let tx = (x / tile_size_m).floor() as i32;
    let ty = (y / tile_size_m).floor() as i32;
    TileCoord { tx, ty }.to_id()
}

/// Canonical projection-aware rectangular sector grid bounds supporting negative tile indices
/// (e.g. Southern Hemisphere Transverse Mercator curvature where the SE corner projects south of
/// the SW origin) (P1-01, P2-05).
#[derive(Debug, Clone)]
pub struct ProjectedBboxGrid {
    pub min_tx: i32,
    pub max_tx: i32,
    pub min_ty: i32,
    pub max_ty: i32,
    pub cols: usize,
    pub rows: usize,
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub span_lon: f64,
    pub proj: LocalProjector,
}

/// Computes exact projected tile-index bounds (`min_tx..=max_tx`, `min_ty..=max_ty`) by sampling
/// all four boundary edges of `[south, west, north, east]`, capturing both Northern and Southern
/// Hemisphere Transverse Mercator parallel curvature extrema (P1-01, P2-05).
pub fn compute_bbox_projected_grid_bounds(bbox: [f64; 4], scale_divisor: f64) -> ProjectedBboxGrid {
    let [south, west, north, east] = bbox;
    let s = south.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG);
    let n = north.clamp(s, MAX_MERCATOR_LAT_DEG);
    let w = west.clamp(-180.0, 180.0);
    let e = east.clamp(w, 180.0);
    let span_lon = (e - w).abs();
    let proj = LocalProjector::new_for_span(s, w, span_lon);

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut sample = |lat: f64, lon: f64| {
        let (x, y) = proj.project(lat, lon);
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    };
    const EDGE_STEPS: usize = 16;
    for i in 0..=EDGE_STEPS {
        let t = (i as f64) / (EDGE_STEPS as f64);
        let lon = w + (e - w) * t;
        let lat = s + (n - s) * t;
        sample(s, lon);
        sample(n, lon);
        sample(lat, w);
        sample(lat, e);
    }
    // Pass-4 NEW-P2-02: Include analytical Equator extremum (`lat = 0`) when the bbox crosses the
    // Equator, because Transverse Mercator easting `x(lat, lon)` peaks strictly at `lat = 0`!
    if s < 0.0 && n > 0.0 {
        sample(0.0, w);
        sample(0.0, e);
        sample(0.0, (w + e) * 0.5);
    }
    if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
        min_x = 0.0;
        max_x = 0.0;
        min_y = 0.0;
        max_y = 0.0;
    }

    let tile_span_m = (4000.0 * scale_divisor).max(1.0);
    let min_tx = (min_x / tile_span_m).floor() as i32;
    let max_tx = ((max_x / tile_span_m).ceil() as i32 - 1).max(min_tx);
    let min_ty = (min_y / tile_span_m).floor() as i32;
    let max_ty = ((max_y / tile_span_m).ceil() as i32 - 1).max(min_ty);
    let cols = (max_tx - min_tx + 1).max(1) as usize;
    let rows = (max_ty - min_ty + 1).max(1) as usize;
    ProjectedBboxGrid {
        min_tx,
        max_tx,
        min_ty,
        max_ty,
        cols,
        rows,
        origin_lat: s,
        origin_lon: w,
        span_lon,
        proj,
    }
}

/// Canonical projection-aware rectangular sector grid calculator shared by BOTH `build_project`
/// (`wf-server/src/api.rs`) and curated 1:19 Atlas coverage sizing (`wf-server/src/atlas19.rs`).
pub fn compute_bbox_projected_grid(
    bbox: [f64; 4],
    scale_divisor: f64,
) -> (usize, usize, LocalProjector) {
    let g = compute_bbox_projected_grid_bounds(bbox, scale_divisor);
    (g.cols, g.rows, g.proj)
}

#[cfg(test)]
mod projected_grid_tests {
    use super::*;

    #[test]
    fn southern_hemisphere_tm_grid_captures_negative_y_extent() {
        // P2-05: In Southern Hemisphere TM (`span_lon = 10° <= 12°`), SE corner `(-40, 150)`
        // projects ~48 km south (`y < 0`) of SW origin `(-40, 140)`.
        let bb = [-40.0, 140.0, -35.0, 150.0];
        let grid = compute_bbox_projected_grid_bounds(bb, 19.0);
        let tile_span_m = 4000.0 * 19.0;
        assert!(
            grid.min_ty < 0,
            "Southern Hemisphere TM grid must include negative tile row for southern parallel sag, got min_ty={}",
            grid.min_ty
        );
        let x0 = f64::from(grid.min_tx) * tile_span_m;
        let x1 = f64::from(grid.max_tx + 1) * tile_span_m;
        let y0 = f64::from(grid.min_ty) * tile_span_m;
        let y1 = f64::from(grid.max_ty + 1) * tile_span_m;
        for (lat, lon) in [
            (bb[0], bb[1]),
            (bb[0], bb[3]),
            (bb[2], bb[1]),
            (bb[2], bb[3]),
        ] {
            let (px, py) = grid.proj.project(lat, lon);
            assert!(
                px >= x0 - 1e-3 && px <= x1 + 1e-3 && py >= y0 - 1e-3 && py <= y1 + 1e-3,
                "Corner ({lat}, {lon}) -> ({px}, {py}) escaped grid [{x0}..{x1}] x [{y0}..{y1}]"
            );
        }
    }

    #[test]
    fn equator_crossing_tm_grid_captures_analytical_equatorial_easting_peak() {
        // Pass-4 NEW-P2-02: For `[-15, 0, 17, 10.1904]` at 1:19, 16-step sampling lands on ±1°
        // (`x ≈ 1,139,827 m < 15 * 76,000`), while `lat = 0°` reaches `1,140,003 m` -> 16 columns!
        let bb = [-15.0, 0.0, 17.0, 10.1904];
        let grid = compute_bbox_projected_grid_bounds(bb, 19.0);
        let tile_span_m = 4000.0 * 19.0;
        let (eq_x, _) = grid.proj.project(0.0, bb[3]);
        assert!(
            eq_x > 15.0 * tile_span_m,
            "Sanity check: equatorial easting {eq_x} should cross 15-sector boundary"
        );
        assert_eq!(
            grid.cols, 16,
            "Equator-crossing TM grid must include the 16th column for analytical lat=0 extremum"
        );
        assert!(f64::from(grid.max_tx + 1) * tile_span_m >= eq_x);
    }
}
