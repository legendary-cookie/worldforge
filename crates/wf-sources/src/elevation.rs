use crate::cache::DiskCache;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::io::Cursor;
use std::sync::Mutex;

pub fn decode_terrarium_rgb(r: u8, g: u8, b: u8) -> f32 {
    (f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0) - 32768.0
}

pub trait ElevationProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn sample(&self, lat: f64, lon: f64) -> Option<f32>;
}

pub struct FlatZeroProvider;

impl ElevationProvider for FlatZeroProvider {
    fn name(&self) -> &'static str {
        "FlatZeroFallback"
    }
    fn sample(&self, _lat: f64, _lon: f64) -> Option<f32> {
        Some(0.0)
    }
}

type DecodedTileCache = Mutex<HashMap<(u32, u32), (u32, u32, usize, Vec<u8>)>>;

const MAX_TERRARIUM_LAT: f64 = 85.051_128;

fn sample_tile_bilinear(buf: &[u8], w: u32, h: u32, bpp: usize, u_frac: f64, v_frac: f64) -> f32 {
    let wf = w as usize;
    let hf = h as usize;
    if wf == 0 || hf == 0 || bpp < 3 {
        return 0.0;
    }
    let fx = (u_frac.clamp(0.0, 1.0) * (wf.saturating_sub(1) as f64)).clamp(0.0, (wf - 1) as f64);
    let fy = (v_frac.clamp(0.0, 1.0) * (hf.saturating_sub(1) as f64)).clamp(0.0, (hf - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(wf - 1);
    let y1 = (y0 + 1).min(hf - 1);
    let tx = (fx - x0 as f64) as f32;
    let ty = (fy - y0 as f64) as f32;

    let read_px = |px: usize, py: usize| -> f32 {
        let idx = (py * wf + px) * bpp;
        decode_terrarium_rgb(buf[idx], buf[idx + 1], buf[idx + 2])
    };
    let e00 = read_px(x0, y0);
    let e10 = read_px(x1, y0);
    let e01 = read_px(x0, y1);
    let e11 = read_px(x1, y1);
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    top + (bot - top) * ty
}

pub struct TerrariumHttpProvider {
    cache: DiskCache,
    zoom: u32,
    client: reqwest::blocking::Client,
    decoded_cache: DecodedTileCache,
}

impl TerrariumHttpProvider {
    pub fn new(cache: DiskCache, zoom: u32) -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent("WorldForge/0.3.3 (+https://github.com/worldforge)")
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            cache,
            zoom,
            client,
            decoded_cache: Mutex::new(HashMap::new()),
        }
    }

    fn fetch_tile_png(&self, x: u32, y: u32) -> Option<Vec<u8>> {
        let key = format!("{}/{}/{}", self.zoom, x, y);
        if let Ok(Some(bytes)) = self.cache.get_bytes("terrarium", &key) {
            return Some(bytes);
        }
        let url = format!(
            "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{}/{}/{}.png",
            self.zoom, x, y
        );
        let bytes = self
            .client
            .get(&url)
            .send()
            .ok()?
            .error_for_status()
            .ok()?
            .bytes()
            .ok()?
            .to_vec();
        let _ = self.cache.put_bytes("terrarium", &key, &bytes);
        Some(bytes)
    }
}

impl ElevationProvider for TerrariumHttpProvider {
    fn name(&self) -> &'static str {
        "AWS-Mapzen-Terrarium"
    }

    fn sample(&self, lat: f64, lon: f64) -> Option<f32> {
        let lat = lat.clamp(-MAX_TERRARIUM_LAT, MAX_TERRARIUM_LAT);
        let lon = ((lon + 180.0).rem_euclid(360.0)) - 180.0;
        let max_tile = (1u32 << self.zoom.min(20)) - 1;
        let n = 2f64.powi(self.zoom as i32);
        let x_float = ((lon + 180.0) / 360.0 * n).clamp(0.0, n - 1e-9);
        let lat_rad = lat.to_radians();
        let y_float = ((1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / PI) / 2.0 * n)
            .clamp(0.0, n - 1e-9);
        let tx = (x_float.floor().max(0.0) as u32).min(max_tile);
        let ty = (y_float.floor().max(0.0) as u32).min(max_tile);

        if let Ok(guard) = self.decoded_cache.lock()
            && let Some((w, h, bpp, buf)) = guard.get(&(tx, ty))
        {
            return Some(sample_tile_bilinear(
                buf,
                *w,
                *h,
                *bpp,
                x_float.fract(),
                y_float.fract(),
            ));
        }

        let bytes = self.fetch_tile_png(tx, ty)?;
        let decoder = png::Decoder::new(Cursor::new(bytes));
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let bpp = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => return None,
        };
        let val = sample_tile_bilinear(
            &buf,
            info.width,
            info.height,
            bpp,
            x_float.fract(),
            y_float.fract(),
        );
        if let Ok(mut guard) = self.decoded_cache.lock() {
            guard.insert((tx, ty), (info.width, info.height, bpp, buf));
        }
        Some(val)
    }
}

pub struct ElevationCascade {
    providers: Vec<Box<dyn ElevationProvider>>,
}

impl ElevationCascade {
    pub fn new(providers: Vec<Box<dyn ElevationProvider>>) -> Self {
        Self { providers }
    }

    pub fn sample(&self, lat: f64, lon: f64) -> f32 {
        self.sample_with_provider(lat, lon).0
    }

    pub fn sample_with_provider(&self, lat: f64, lon: f64) -> (f32, &'static str) {
        for provider in &self.providers {
            if let Some(val) = provider.sample(lat, lon) {
                return (val, provider.name());
            }
        }
        (0.0, "FlatZeroFallback")
    }
}

pub fn sample_elevation_grid(
    cascade: &ElevationCascade,
    origin_lat: f64,
    origin_lon: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> Vec<f32> {
    sample_elevation_grid_tracked(cascade, origin_lat, origin_lon, width, height, tile_size_m).0
}

/// Samples a `width × height` elevation grid using exact WGS-84 inverse Transverse Mercator
/// coordinates and returns `(elevations, used_live_provider)` so flat fallbacks are never
/// misattributed to live DEM providers.
pub fn sample_elevation_grid_tracked(
    cascade: &ElevationCascade,
    origin_lat: f64,
    origin_lon: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> (Vec<f32>, bool) {
    let proj = wf_ir::projection::LocalProjector::new(origin_lat, origin_lon);
    sample_elevation_grid_with_projector(cascade, &proj, 0.0, 0.0, width, height, tile_size_m)
}

/// Samples a `width × height` elevation grid using a shared world `LocalProjector` over
/// `[min_x, min_x + tile_size_m] × [min_y, min_y + tile_size_m]` so adjacent tiles in a
/// multi-tile build share identical edge coordinates with zero seam drift.
pub fn sample_elevation_grid_with_projector(
    cascade: &ElevationCascade,
    proj: &wf_ir::projection::LocalProjector,
    min_x: f64,
    min_y: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> (Vec<f32>, bool) {
    let mut out = Vec::with_capacity((width * height) as usize);
    let mut used_live = false;
    let denom_x = f64::from((width.saturating_sub(1)).max(1));
    let denom_y = f64::from((height.saturating_sub(1)).max(1));
    for py in 0..height {
        let dy = min_y + (f64::from(py) / denom_y) * tile_size_m;
        for px in 0..width {
            let dx = min_x + (f64::from(px) / denom_x) * tile_size_m;
            let (lat, lon) = proj.unproject(dx, dy);
            let (val, provider) = cascade.sample_with_provider(lat, lon);
            if provider != "FlatZeroFallback" {
                used_live = true;
            }
            out.push(val);
        }
    }
    (out, used_live)
}
