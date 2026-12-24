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

pub struct TerrariumHttpProvider {
    cache: DiskCache,
    zoom: u32,
    decoded_cache: DecodedTileCache,
}

impl TerrariumHttpProvider {
    pub fn new(cache: DiskCache, zoom: u32) -> Self {
        Self {
            cache,
            zoom,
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
        let bytes = reqwest::blocking::get(&url)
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
        let n = 2f64.powi(self.zoom as i32);
        let x_float = (lon + 180.0) / 360.0 * n;
        let lat_rad = lat.to_radians();
        let y_float = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / PI) / 2.0 * n;
        let tx = x_float.floor().max(0.0) as u32;
        let ty = y_float.floor().max(0.0) as u32;

        if let Ok(guard) = self.decoded_cache.lock()
            && let Some((w, h, bpp, buf)) = guard.get(&(tx, ty))
        {
            let px = ((x_float.fract() * f64::from(*w)) as usize).min(*w as usize - 1);
            let py = ((y_float.fract() * f64::from(*h)) as usize).min(*h as usize - 1);
            let idx = (py * (*w as usize) + px) * (*bpp);
            return Some(decode_terrarium_rgb(buf[idx], buf[idx + 1], buf[idx + 2]));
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
        let px = ((x_float.fract() * f64::from(info.width)) as usize).min(info.width as usize - 1);
        let py =
            ((y_float.fract() * f64::from(info.height)) as usize).min(info.height as usize - 1);
        let idx = (py * info.width as usize + px) * bpp;
        let val = decode_terrarium_rgb(buf[idx], buf[idx + 1], buf[idx + 2]);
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
    let mut out = Vec::with_capacity((width * height) as usize);
    let mut used_live = false;
    let proj = wf_ir::projection::LocalProjector::new(origin_lat, origin_lon);
    for py in 0..height {
        let dy = (f64::from(py) / f64::from((height.saturating_sub(1)).max(1))) * tile_size_m;
        for px in 0..width {
            let dx = (f64::from(px) / f64::from((width.saturating_sub(1)).max(1))) * tile_size_m;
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
