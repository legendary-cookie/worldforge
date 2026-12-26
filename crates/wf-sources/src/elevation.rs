use crate::cache::DiskCache;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::io::Cursor;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tiff::decoder::{Decoder as TiffDecoder, DecodingResult};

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

/// Selects an appropriate Terrarium slippy-tile zoom matching the target DEM sample spacing
/// so macro continental / full-Earth builds never fetch thousands of z12 tiles per sector (P0-02).
pub fn select_terrarium_zoom(scale_divisor: f64, ultra_preset: bool) -> u32 {
    if scale_divisor >= 200.0 {
        4 // ~9.7 km/px -> entire Planet Earth fits in <= 256 tiles!
    } else if scale_divisor >= 90.0 {
        5 // ~4.8 km/px
    } else if scale_divisor >= 40.0 {
        6 // ~2.4 km/px
    } else if scale_divisor >= 18.0 {
        8 // ~600 m/px
    } else if scale_divisor >= 9.0 {
        9 // ~300 m/px
    } else if scale_divisor >= 4.0 {
        10 // ~150 m/px
    } else if ultra_preset {
        13
    } else {
        12
    }
}

pub struct TerrariumHttpProvider {
    cache: DiskCache,
    zoom: u32,
    client: reqwest::blocking::Client,
    decoded_cache: DecodedTileCache,
    failed_tiles: Mutex<HashSet<(u32, u32)>>,
    downloads_used: Arc<AtomicUsize>,
    max_downloads: usize,
    cancel_flag: Option<Arc<AtomicBool>>,
}

impl TerrariumHttpProvider {
    pub fn new(cache: DiskCache, zoom: u32) -> Self {
        Self::with_limits(cache, zoom, Arc::new(AtomicUsize::new(0)), 512, None)
    }

    pub fn with_limits(
        cache: DiskCache,
        zoom: u32,
        downloads_used: Arc<AtomicUsize>,
        max_downloads: usize,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent("WorldForge/0.12.0 (+https://github.com/legendary-cookie/worldforge)")
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            cache,
            zoom,
            client,
            decoded_cache: Mutex::new(HashMap::new()),
            failed_tiles: Mutex::new(HashSet::new()),
            downloads_used,
            max_downloads,
            cancel_flag,
        }
    }

    fn fetch_tile_png(&self, x: u32, y: u32) -> Option<Vec<u8>> {
        if self
            .cancel_flag
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return None;
        }
        if let Ok(failed) = self.failed_tiles.lock()
            && failed.contains(&(x, y))
        {
            return None;
        }
        let key = format!("{}/{}/{}", self.zoom, x, y);
        if let Ok(Some(bytes)) = self.cache.get_bytes("terrarium", &key) {
            return Some(bytes);
        }
        // Hard per-build network download budget (prevents unbounded Terrarium traffic on huge spans)
        let prev = self.downloads_used.fetch_add(1, Ordering::Relaxed);
        if prev >= self.max_downloads {
            return None;
        }
        let url = format!(
            "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{}/{}/{}.png",
            self.zoom, x, y
        );
        let bytes = match self
            .client
            .get(&url)
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.bytes())
        {
            Ok(b) => b.to_vec(),
            Err(_) => {
                if let Ok(mut failed) = self.failed_tiles.lock() {
                    failed.insert((x, y));
                }
                return None;
            }
        };
        let _ = self.cache.put_bytes("terrarium", &key, &bytes);
        Some(bytes)
    }
}

type DecodedGeoTiffCache = Mutex<HashMap<(i32, i32), (u32, u32, Vec<f32>)>>;

/// Optional Copernicus DEM GLO-30 (~30m global GeoTIFF COG) provider backed by AWS Open Data.
/// Falls back cleanly (caching failed tile IDs per run) so `ElevationCascade` drops down to
/// Terrarium z12/z13 -> FlatZeroFallback without slowing offline or ocean queries.
pub struct CopernicusGlo30Provider {
    cache: DiskCache,
    enabled: bool,
    client: reqwest::blocking::Client,
    decoded_cache: DecodedGeoTiffCache,
    failed_tiles: Mutex<HashSet<(i32, i32)>>,
}

impl CopernicusGlo30Provider {
    pub fn new(cache: DiskCache, enabled: bool) -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent("WorldForge/0.4.0 (+https://github.com/worldforge)")
            .connect_timeout(std::time::Duration::from_secs(4))
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            cache,
            enabled,
            client,
            decoded_cache: Mutex::new(HashMap::new()),
            failed_tiles: Mutex::new(HashSet::new()),
        }
    }

    pub fn tile_id_for_lat_lon(lat: f64, lon: f64) -> (i32, i32, String) {
        let lat_i = lat.floor() as i32;
        let lon_i = lon.floor() as i32;
        let ns = if lat_i >= 0 {
            format!("N{lat_i:02}_00")
        } else {
            format!("S{:02}_00", lat_i.abs())
        };
        let ew = if lon_i >= 0 {
            format!("E{lon_i:03}_00")
        } else {
            format!("W{:03}_00", lon_i.abs())
        };
        (lat_i, lon_i, format!("Copernicus_DSM_COG_10_{ns}_{ew}_DEM"))
    }

    fn fetch_tile_tif(&self, tile_id: &str, key_xy: (i32, i32)) -> Option<Vec<u8>> {
        if let Ok(Some(bytes)) = self.cache.get_bytes("copernicus_glo30", tile_id) {
            return Some(bytes);
        }
        if !self.enabled {
            return None;
        }
        let url = format!("https://copernicus-dem-30m.s3.amazonaws.com/{tile_id}/{tile_id}.tif");
        let bytes = match self
            .client
            .get(&url)
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.bytes())
        {
            Ok(b) => b.to_vec(),
            Err(_) => {
                if let Ok(mut failed) = self.failed_tiles.lock() {
                    failed.insert(key_xy);
                }
                return None;
            }
        };
        let _ = self.cache.put_bytes("copernicus_glo30", tile_id, &bytes);
        Some(bytes)
    }
}

fn sample_f32_grid_bilinear(elev: &[f32], w: u32, h: u32, u: f64, v: f64) -> Option<f32> {
    let wf = w as usize;
    let hf = h as usize;
    if wf == 0 || hf == 0 || elev.len() < wf * hf {
        return None;
    }
    let fx = (u.clamp(0.0, 1.0) * (wf.saturating_sub(1) as f64)).clamp(0.0, (wf - 1) as f64);
    let fy = (v.clamp(0.0, 1.0) * (hf.saturating_sub(1) as f64)).clamp(0.0, (hf - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(wf - 1);
    let y1 = (y0 + 1).min(hf - 1);
    let tx = (fx - x0 as f64) as f32;
    let ty = (fy - y0 as f64) as f32;
    let e00 = elev[y0 * wf + x0];
    let e10 = elev[y0 * wf + x1];
    let e01 = elev[y1 * wf + x0];
    let e11 = elev[y1 * wf + x1];
    if !(e00.is_finite() && e10.is_finite() && e01.is_finite() && e11.is_finite()) {
        return None;
    }
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    Some(top + (bot - top) * ty)
}

impl ElevationProvider for CopernicusGlo30Provider {
    fn name(&self) -> &'static str {
        "Copernicus-DEM-GLO-30"
    }

    fn sample(&self, lat: f64, lon: f64) -> Option<f32> {
        let (lat_i, lon_i, tile_id) = Self::tile_id_for_lat_lon(lat, lon);
        if let Ok(failed) = self.failed_tiles.lock()
            && failed.contains(&(lat_i, lon_i))
        {
            return None;
        }
        let u = (lon - f64::from(lon_i)).clamp(0.0, 1.0);
        // GeoTIFF row 0 is north edge (lat_i + 1.0), row h-1 is south edge (lat_i)
        let v = (f64::from(lat_i + 1) - lat).clamp(0.0, 1.0);

        if let Ok(guard) = self.decoded_cache.lock()
            && let Some((w, h, data)) = guard.get(&(lat_i, lon_i))
        {
            return sample_f32_grid_bilinear(data, *w, *h, u, v);
        }

        let bytes = self.fetch_tile_tif(&tile_id, (lat_i, lon_i))?;
        let mut decoder = match TiffDecoder::new(Cursor::new(bytes)) {
            Ok(d) => d,
            Err(_) => {
                if let Ok(mut failed) = self.failed_tiles.lock() {
                    failed.insert((lat_i, lon_i));
                }
                return None;
            }
        };
        let (w, h) = decoder.dimensions().ok()?;
        let data: Vec<f32> = match decoder.read_image() {
            Ok(DecodingResult::F32(v)) => v,
            Ok(DecodingResult::I16(v)) => v.into_iter().map(f32::from).collect(),
            _ => {
                if let Ok(mut failed) = self.failed_tiles.lock() {
                    failed.insert((lat_i, lon_i));
                }
                return None;
            }
        };
        let val = sample_f32_grid_bilinear(&data, w, h, u, v);
        if let Ok(mut guard) = self.decoded_cache.lock() {
            guard.insert((lat_i, lon_i), (w, h, data));
        }
        val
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

/// Report detailing elevations sampled, live providers used, and flat-zero fallback samples (P1-I).
pub struct ElevationSampleReport {
    pub elevations: Vec<f32>,
    pub used_terrarium: bool,
    pub used_copernicus: bool,
    pub fallback_samples: usize,
    pub total_samples: usize,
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
    let report = sample_elevation_grid_with_projector_report(
        cascade,
        proj,
        min_x,
        min_y,
        width,
        height,
        tile_size_m,
    );
    (
        report.elevations,
        report.used_terrarium || report.used_copernicus,
    )
}

pub fn sample_elevation_grid_with_projector_report(
    cascade: &ElevationCascade,
    proj: &wf_ir::projection::LocalProjector,
    min_x: f64,
    min_y: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> ElevationSampleReport {
    sample_elevation_grid_with_projector_cancellable(
        cascade,
        proj,
        min_x,
        min_y,
        width,
        height,
        tile_size_m,
        None,
    )
    .unwrap_or(ElevationSampleReport {
        elevations: vec![0.0; (width * height) as usize],
        used_terrarium: false,
        used_copernicus: false,
        fallback_samples: (width * height) as usize,
        total_samples: (width * height) as usize,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn sample_elevation_grid_with_projector_cancellable(
    cascade: &ElevationCascade,
    proj: &wf_ir::projection::LocalProjector,
    min_x: f64,
    min_y: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
    cancel: Option<&AtomicBool>,
) -> Option<ElevationSampleReport> {
    let total_samples = (width * height) as usize;
    let mut out = Vec::with_capacity(total_samples);
    let mut used_terrarium = false;
    let mut used_copernicus = false;
    let mut fallback_samples = 0usize;
    let denom_x = f64::from((width.saturating_sub(1)).max(1));
    let denom_y = f64::from((height.saturating_sub(1)).max(1));
    for py in 0..height {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        let dy = min_y + (f64::from(py) / denom_y) * tile_size_m;
        for px in 0..width {
            let dx = min_x + (f64::from(px) / denom_x) * tile_size_m;
            let (lat, lon) = proj.unproject(dx, dy);
            let (val, provider) = cascade.sample_with_provider(lat, lon);
            match provider {
                "Copernicus-DEM-GLO-30" => used_copernicus = true,
                "FlatZeroFallback" => fallback_samples += 1,
                _ => used_terrarium = true,
            }
            out.push(val);
        }
    }
    Some(ElevationSampleReport {
        elevations: out,
        used_terrarium,
        used_copernicus,
        fallback_samples,
        total_samples,
    })
}
