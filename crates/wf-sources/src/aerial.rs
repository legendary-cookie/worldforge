use crate::cache::DiskCache;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::io::Cursor;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const MAX_MERCATOR_LAT: f64 = 85.051_128;

/// Strict per-tile compressed JPEG ceiling (512 KiB; real 256×256 Sentinel-2 tiles are 1–45 KiB).
pub const MAX_AERIAL_COMPRESSED_BYTES: usize = 512 * 1024;
/// Maximum allowed decoded JPEG tile dimensions (width and height) before pixel allocation.
pub const MAX_AERIAL_TILE_DIM: u32 = 512;
/// Maximum decoded RGB24 bytes retained in memory across an entire build (16 MiB).
const MAX_DECODED_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum decoded tile entries retained in memory across an entire build.
const MAX_DECODED_CACHE_TILES: usize = 64;
/// Maximum concurrent WMTS tile downloads during async grid prefetch.
const MAX_CONCURRENT_TILE_FETCHES: usize = 6;

/// Official EOX Sentinel-2 Cloudless 2024 attribution string & CC BY-NC-SA 4.0 redistribution terms (P1-02).
pub const EOX_SENTINEL2_2024_ATTRIBUTION: &str = "Sentinel-2 cloudless - https://s2maps.eu by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2024) — Modified by WorldForge (cropped, resampled, color/brightness-adjusted, micro-grain filtered, and encoded into DXT1 ground textures or terrain vertex colors)";
pub const EOX_SENTINEL2_2024_LICENSE: &str = "CC BY-NC-SA 4.0 (https://creativecommons.org/licenses/by-nc-sa/4.0/) — Non-commercial use only; ShareAlike applies to adapted imagery";

pub trait AerialProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn sample_rgb(&self, lat: f64, lon: f64) -> Option<[u8; 3]>;
}

pub struct NoAerialProvider;

impl AerialProvider for NoAerialProvider {
    fn name(&self) -> &'static str {
        "None"
    }
    fn sample_rgb(&self, _lat: f64, _lon: f64) -> Option<[u8; 3]> {
        None
    }
}

/// Selects a balanced Sentinel-2 Cloudless WMTS zoom level matched to tile ground span
/// so 1:19 regional builds get crisp satellite imagery within a tight download budget.
pub fn select_aerial_zoom(scale_divisor: f64, ultra_preset: bool) -> u32 {
    if scale_divisor >= 200.0 {
        5
    } else if scale_divisor >= 90.0 {
        6
    } else if scale_divisor >= 40.0 {
        8
    } else if scale_divisor >= 18.0 {
        if ultra_preset { 11 } else { 10 }
    } else if scale_divisor >= 9.0 {
        11
    } else if scale_divisor >= 4.0 {
        12
    } else if ultra_preset {
        14
    } else {
        13
    }
}

/// Converts WGS-84 `(lat, lon)` to Web Mercator slippy tile `(x, y, u_frac, v_frac)` at `zoom`.
pub fn lat_lon_to_slippy_tile(lat: f64, lon: f64, zoom: u32) -> (u32, u32, f64, f64) {
    let clamped_lat = lat.clamp(-MAX_MERCATOR_LAT, MAX_MERCATOR_LAT);
    let wrapped_lon = ((lon + 180.0).rem_euclid(360.0)) - 180.0;
    let n = f64::from(1u32 << zoom.min(20));
    let x_f = ((wrapped_lon + 180.0) / 360.0) * n;
    let lat_rad = clamped_lat.to_radians();
    let y_f = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / PI) * 0.5 * n;
    let max_idx = (1u32 << zoom.min(20)).saturating_sub(1);
    let tx = (x_f.floor() as i64).clamp(0, i64::from(max_idx)) as u32;
    let ty = (y_f.floor() as i64).clamp(0, i64::from(max_idx)) as u32;
    let u = (x_f - f64::from(tx)).clamp(0.0, 1.0);
    let v = (y_f - f64::from(ty)).clamp(0.0, 1.0);
    (tx, ty, u, v)
}

fn sample_rgb_bilinear(buf: &[u8], w: u32, h: u32, u_frac: f64, v_frac: f64) -> [u8; 3] {
    let wf = w as usize;
    let hf = h as usize;
    if wf == 0 || hf == 0 || buf.len() < wf * hf * 3 {
        return [128, 128, 128];
    }
    let fx = (u_frac.clamp(0.0, 1.0) * (wf.saturating_sub(1) as f64)).clamp(0.0, (wf - 1) as f64);
    let fy = (v_frac.clamp(0.0, 1.0) * (hf.saturating_sub(1) as f64)).clamp(0.0, (hf - 1) as f64);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(wf - 1);
    let y1 = (y0 + 1).min(hf - 1);
    let tx = (fx - x0 as f64) as f32;
    let ty = (fy - y0 as f64) as f32;

    let mut out = [0u8; 3];
    for ch in 0..3 {
        let c00 = f32::from(buf[(y0 * wf + x0) * 3 + ch]);
        let c10 = f32::from(buf[(y0 * wf + x1) * 3 + ch]);
        let c01 = f32::from(buf[(y1 * wf + x0) * 3 + ch]);
        let c11 = f32::from(buf[(y1 * wf + x1) * 3 + ch]);
        let top = c00 + (c10 - c00) * tx;
        let bot = c01 + (c11 - c01) * tx;
        out[ch] = (top + (bot - top) * ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Decodes a bounded JPEG byte buffer into RGB24 while strictly validating header dimensions
/// (`1..=MAX_AERIAL_TILE_DIM`) BEFORE allocating decoded pixel buffers (P0-03).
pub fn decode_jpeg_to_rgb24(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.is_empty() || bytes.len() > MAX_AERIAL_COMPRESSED_BYTES {
        return None;
    }
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let w = u32::from(info.width);
    let h = u32::from(info.height);
    if w == 0 || h == 0 || w > MAX_AERIAL_TILE_DIM || h > MAX_AERIAL_TILE_DIM {
        return None;
    }
    let pixel_count = (w as usize).checked_mul(h as usize)?;
    let pixels = decoder.decode().ok()?;
    let rgb = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            if pixels.len() < pixel_count.checked_mul(3)? {
                return None;
            }
            pixels
        }
        jpeg_decoder::PixelFormat::L8 => {
            if pixels.len() < pixel_count {
                return None;
            }
            let mut out = Vec::with_capacity(pixel_count * 3);
            for &g in &pixels[..pixel_count] {
                out.extend_from_slice(&[g, g, g]);
            }
            out
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            if pixels.len() < pixel_count.checked_mul(4)? {
                return None;
            }
            let mut out = Vec::with_capacity(pixel_count * 3);
            for chunk in pixels[..pixel_count * 4].as_chunks::<4>().0 {
                let c = f32::from(chunk[0]) / 255.0;
                let m = f32::from(chunk[1]) / 255.0;
                let y = f32::from(chunk[2]) / 255.0;
                let k = f32::from(chunk[3]) / 255.0;
                out.push(((1.0 - c) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8);
                out.push(((1.0 - m) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8);
                out.push(((1.0 - y) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            out
        }
        _ => return None,
    };
    Some((w, h, rgb))
}

#[derive(Default)]
struct BoundedDecodedTileCache {
    tiles: HashMap<(u32, u32), (u32, u32, Vec<u8>)>,
    total_bytes: usize,
}

impl BoundedDecodedTileCache {
    fn get(&self, key: &(u32, u32)) -> Option<&(u32, u32, Vec<u8>)> {
        self.tiles.get(key)
    }

    fn insert(&mut self, key: (u32, u32), w: u32, h: u32, rgb: Vec<u8>) {
        let sz = rgb.len();
        if sz > MAX_DECODED_CACHE_BYTES {
            return;
        }
        if let Some((_, _, old)) = self.tiles.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        if self.tiles.len() >= MAX_DECODED_CACHE_TILES
            || self.total_bytes.saturating_add(sz) > MAX_DECODED_CACHE_BYTES
        {
            self.tiles.clear();
            self.total_bytes = 0;
        }
        self.total_bytes = self.total_bytes.saturating_add(sz);
        self.tiles.insert(key, (w, h, rgb));
    }
}

/// Validates redirect targets for EOX WMTS requests: strictly HTTPS + allowlisted `tiles.maps.eox.at`
/// host (P2-01), preventing redirects to unexpected third-party or internal hosts.
pub fn is_allowed_eox_redirect_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("tiles.maps.eox.at"))
}

/// Async EOX Sentinel-2 Cloudless 2024 (`CC BY-NC-SA 4.0`, personal/non-commercial opt-in ONLY)
/// WMTS satellite imagery provider. Uses pure async `reqwest::Client` (safe to construct and drop
/// inside Tokio runtimes, zero blocking client panics), strictly bounds HTTP response bytes, disk
/// cache quota, JPEG dimensions before decode, and in-memory decoded bytes, and never silently
/// substitutes an older imagery vintage.
pub struct EoxSentinel2Provider {
    cache: DiskCache,
    zoom: u32,
    client: reqwest::Client,
    decoded_cache: Mutex<BoundedDecodedTileCache>,
    failed_tiles: Mutex<HashSet<(u32, u32)>>,
    downloads_used: Arc<AtomicUsize>,
    max_downloads: usize,
    cancel_flag: Option<Arc<AtomicBool>>,
}

impl EoxSentinel2Provider {
    pub fn with_limits(
        cache: DiskCache,
        zoom: u32,
        downloads_used: Arc<AtomicUsize>,
        max_downloads: usize,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Self {
        let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 3 {
                return attempt.error("Too many redirects on EOX WMTS request");
            }
            if !is_allowed_eox_redirect_url(attempt.url()) {
                let bad_url = attempt.url().to_string();
                return attempt.error(format!(
                    "Refusing off-origin redirect from EOX WMTS to {bad_url}"
                ));
            }
            attempt.follow()
        });
        let client = reqwest::Client::builder()
            .user_agent("WorldForge/0.18.0 (+https://github.com/legendary-cookie/worldforge)")
            .redirect(redirect_policy)
            .connect_timeout(std::time::Duration::from_secs(6))
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            cache,
            zoom: zoom.clamp(2, 14),
            client,
            decoded_cache: Mutex::new(BoundedDecodedTileCache::default()),
            failed_tiles: Mutex::new(HashSet::new()),
            downloads_used,
            max_downloads,
            cancel_flag,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel_flag
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
    }

    async fn fetch_and_decode_tile(&self, x: u32, y: u32) -> Option<(u32, u32, Vec<u8>)> {
        if self.is_cancelled() {
            return None;
        }
        if let Ok(guard) = self.decoded_cache.lock()
            && let Some(hit) = guard.get(&(x, y))
        {
            return Some(hit.clone());
        }
        if let Ok(failed) = self.failed_tiles.lock()
            && failed.contains(&(x, y))
        {
            return None;
        }
        let key = format!("{}/{}/{}", self.zoom, y, x);
        if let Ok(Some(bytes)) =
            self.cache
                .get_bytes_bounded("eox_s2_2024", &key, MAX_AERIAL_COMPRESSED_BYTES as u64)
        {
            if let Some((w, h, rgb)) = decode_jpeg_to_rgb24(&bytes) {
                if let Ok(mut guard) = self.decoded_cache.lock() {
                    guard.insert((x, y), w, h, rgb.clone());
                }
                return Some((w, h, rgb));
            }
            // Corrupt cached entry — remove and mark failed for this build
            let _ = std::fs::remove_file(self.cache.key_path("eox_s2_2024", &key));
        }

        if self.is_cancelled() {
            return None;
        }
        let prev = self.downloads_used.fetch_add(1, Ordering::Relaxed);
        if prev >= self.max_downloads {
            return None;
        }

        let url = format!(
            "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless-2024_3857/default/GoogleMapsCompatible/{}/{}/{}.jpg",
            self.zoom, y, x
        );
        let resp = match self.client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            _ => {
                if let Ok(mut failed) = self.failed_tiles.lock() {
                    failed.insert((x, y));
                }
                return None;
            }
        };

        if let Some(cl) = resp.content_length()
            && cl > MAX_AERIAL_COMPRESSED_BYTES as u64
        {
            if let Ok(mut failed) = self.failed_tiles.lock() {
                failed.insert((x, y));
            }
            return None;
        }

        // Stream chunks with strict compressed-byte cap and cancellation checks (P0-03 / P1-06)
        let mut buf = Vec::with_capacity(
            resp.content_length()
                .map_or(32 * 1024, |n| (n as usize).min(MAX_AERIAL_COMPRESSED_BYTES)),
        );
        let mut resp = resp;
        loop {
            if self.is_cancelled() {
                return None;
            }
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if buf.len().saturating_add(chunk.len()) > MAX_AERIAL_COMPRESSED_BYTES {
                        if let Ok(mut failed) = self.failed_tiles.lock() {
                            failed.insert((x, y));
                        }
                        return None;
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => {
                    if let Ok(mut failed) = self.failed_tiles.lock() {
                        failed.insert((x, y));
                    }
                    return None;
                }
            }
        }

        let Some((w, h, rgb)) = decode_jpeg_to_rgb24(&buf) else {
            if let Ok(mut failed) = self.failed_tiles.lock() {
                failed.insert((x, y));
            }
            return None;
        };
        let _ = self.cache.put_bytes("eox_s2_2024", &key, &buf);
        if let Ok(mut guard) = self.decoded_cache.lock() {
            guard.insert((x, y), w, h, rgb.clone());
        }
        Some((w, h, rgb))
    }

    /// Asynchronously fetches and consumes unique slippy tiles in bounded batches, sampling each
    /// decoded tile directly into its assigned pixels before moving on so cache eviction can NEVER
    /// drop tiles required by the current grid (Pass-2 P1-02).
    #[allow(clippy::too_many_arguments)]
    pub async fn sample_grid_async(
        self: &Arc<Self>,
        proj: wf_ir::projection::LocalProjector,
        min_x: f64,
        min_y: f64,
        width: u32,
        height: u32,
        tile_size_m: f64,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Option<AerialSampleReport> {
        let total_pixels = (width as usize).saturating_mul(height as usize);
        let mut out = vec![0u8; total_pixels * 4];
        for px in out.as_chunks_mut::<4>().0 {
            px[0] = 128;
            px[1] = 128;
            px[2] = 128;
            px[3] = 0;
        }

        // Group grid pixels deterministically by slippy tile `(tx, ty)`
        type TilePixelSample = (usize, f64, f64);
        let mut tile_order: Vec<(u32, u32)> = Vec::new();
        let mut tile_pixels: HashMap<(u32, u32), Vec<TilePixelSample>> = HashMap::new();
        let denom_x = f64::from((width.saturating_sub(1)).max(1));
        let denom_y = f64::from((height.saturating_sub(1)).max(1));
        for py in 0..height {
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return None;
            }
            let dy = min_y + (f64::from(py) / denom_y) * tile_size_m;
            for px in 0..width {
                let dx = min_x + (f64::from(px) / denom_x) * tile_size_m;
                let (lat, lon) = proj.unproject(dx, dy);
                let (tx, ty, u, v) = lat_lon_to_slippy_tile(lat, lon, self.zoom);
                let p_idx = (py as usize) * (width as usize) + (px as usize);
                tile_pixels
                    .entry((tx, ty))
                    .or_insert_with(|| {
                        tile_order.push((tx, ty));
                        Vec::new()
                    })
                    .push((p_idx, u, v));
            }
        }

        // Fetch and immediately consume each batch of <= MAX_CONCURRENT_TILE_FETCHES tiles directly!
        let mut sampled_pixels = 0usize;
        for chunk in tile_order.chunks(MAX_CONCURRENT_TILE_FETCHES) {
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return None;
            }
            let mut handles = Vec::with_capacity(chunk.len());
            for &(tx, ty) in chunk {
                let prov = Arc::clone(self);
                handles.push(tokio::spawn(async move {
                    let decoded = prov.fetch_and_decode_tile(tx, ty).await;
                    ((tx, ty), decoded)
                }));
            }
            for h in handles {
                if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                if let Ok((key, Some((w, h_px, rgb)))) = h.await
                    && let Some(samples) = tile_pixels.get(&key)
                {
                    for &(p_idx, u, v) in samples {
                        let [r, g, b] = sample_rgb_bilinear(&rgb, w, h_px, u, v);
                        let base = p_idx * 4;
                        out[base] = r;
                        out[base + 1] = g;
                        out[base + 2] = b;
                        out[base + 3] = 255;
                        sampled_pixels += 1;
                    }
                }
            }
        }

        Some(AerialSampleReport {
            environment_rgba: out,
            sampled_pixels,
            total_pixels,
        })
    }
}

pub struct AerialSampleReport {
    /// RGBA8 grid (`width * height * 4`). `alpha == 255` indicates a real sampled satellite pixel;
    /// `alpha == 0` indicates fallback/unavailable imagery.
    pub environment_rgba: Vec<u8>,
    pub sampled_pixels: usize,
    pub total_pixels: usize,
}

#[allow(clippy::too_many_arguments)]
pub fn sample_aerial_grid_with_projector_cancellable(
    provider: &dyn AerialProvider,
    proj: &wf_ir::projection::LocalProjector,
    min_x: f64,
    min_y: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
    cancel: Option<&AtomicBool>,
) -> Option<AerialSampleReport> {
    let total_pixels = (width as usize).saturating_mul(height as usize);
    let mut out = Vec::with_capacity(total_pixels * 4);
    let mut sampled_pixels = 0usize;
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
            if let Some([r, g, b]) = provider.sample_rgb(lat, lon) {
                out.extend_from_slice(&[r, g, b, 255]);
                sampled_pixels += 1;
            } else {
                out.extend_from_slice(&[128, 128, 128, 0]);
            }
        }
    }
    Some(AerialSampleReport {
        environment_rgba: out,
        sampled_pixels,
        total_pixels,
    })
}

/// Reverses the row order of an RGBA8 buffer in place so row `0` matches the flipped elevation
/// grid (`+Z = South`, matching `TileRasters.elevation_m`).
pub fn flip_rgba_rows_in_place(rgba: &mut [u8], width: usize, height: usize) {
    let row_bytes = width.saturating_mul(4);
    if row_bytes == 0 || height < 2 || rgba.len() < row_bytes.saturating_mul(height) {
        return;
    }
    for top in 0..(height / 2) {
        let bot = height - 1 - top;
        let (head, tail) = rgba.split_at_mut(bot * row_bytes);
        let top_slice = &mut head[top * row_bytes..(top + 1) * row_bytes];
        let bot_slice = &mut tail[..row_bytes];
        top_slice.swap_with_slice(bot_slice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockAerialProvider(Option<[u8; 3]>);
    impl AerialProvider for MockAerialProvider {
        fn name(&self) -> &'static str {
            "MockAerial"
        }
        fn sample_rgb(&self, _lat: f64, _lon: f64) -> Option<[u8; 3]> {
            self.0
        }
    }

    #[test]
    fn slippy_tile_berlin_z12_matches_wmts_googlemapscompatible() {
        let (tx, ty, u, v) = lat_lon_to_slippy_tile(52.52, 13.405, 12);
        assert_eq!(tx, 2200);
        assert_eq!(ty, 1343);
        assert!((0.0..=1.0).contains(&u));
        assert!((0.0..=1.0).contains(&v));
    }

    #[test]
    fn aerial_sampler_sets_alpha_255_on_live_and_0_on_fallback() {
        let proj = wf_ir::projection::LocalProjector::new(52.52, 13.405);
        let live = sample_aerial_grid_with_projector_cancellable(
            &MockAerialProvider(Some([44, 118, 62])),
            &proj,
            0.0,
            0.0,
            4,
            4,
            4000.0,
            None,
        )
        .unwrap();
        assert_eq!(live.sampled_pixels, 16);
        assert_eq!(&live.environment_rgba[0..4], &[44, 118, 62, 255]);

        let none = sample_aerial_grid_with_projector_cancellable(
            &NoAerialProvider,
            &proj,
            0.0,
            0.0,
            4,
            4,
            4000.0,
            None,
        )
        .unwrap();
        assert_eq!(none.sampled_pixels, 0);
        assert_eq!(none.environment_rgba[3], 0);
    }

    #[test]
    fn flip_rgba_rows_reverses_vertical_order() {
        let mut buf = vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
        ];
        flip_rgba_rows_in_place(&mut buf, 2, 2);
        assert_eq!(
            buf,
            vec![
                70, 80, 90, 255, 1, 2, 3, 255, 10, 20, 30, 255, 40, 50, 60, 255
            ]
        );
    }

    #[test]
    fn eox_redirect_allowlist_and_jpeg_bounds_work() {
        assert!(is_allowed_eox_redirect_url(
            &reqwest::Url::parse("https://tiles.maps.eox.at/wmts/test.jpg").unwrap()
        ));
        assert!(!is_allowed_eox_redirect_url(
            &reqwest::Url::parse("http://tiles.maps.eox.at/wmts/test.jpg").unwrap()
        ));
        assert!(!is_allowed_eox_redirect_url(
            &reqwest::Url::parse("https://evil.example.com/wmts/test.jpg").unwrap()
        ));
        assert!(decode_jpeg_to_rgb24(&vec![0u8; MAX_AERIAL_COMPRESSED_BYTES + 1]).is_none());
    }

    #[tokio::test]
    async fn eox_provider_constructs_and_drops_safely_inside_tokio_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(tmp.path().to_path_buf());
        let cancel = Arc::new(AtomicBool::new(true)); // Pre-cancelled: zero network traffic
        let prov = Arc::new(EoxSentinel2Provider::with_limits(
            cache,
            10,
            Arc::new(AtomicUsize::new(0)),
            16,
            Some(cancel.clone()),
        ));
        let proj = wf_ir::projection::LocalProjector::new(52.52, 13.405);
        assert!(
            prov.sample_grid_async(proj, 0.0, 0.0, 4, 4, 4000.0, Some(cancel))
                .await
                .is_none()
        );
    }
}
