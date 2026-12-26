use crate::plugin::{
    PluginEvent, PluginManifest, PluginRegistry, run_plugin_command, run_plugin_command_structured,
};
use axum::extract::{Path, Query, Request, State, ws::WebSocketUpgrade};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
use wf_compiler::pipeline::{TileInput, compile_tiles_parallel_cancellable};
use wf_export_gltf::{
    GlbExportOptions, LodLevel, export_stitched_world_glb_bytes, export_tile_glb,
};
use wf_exporters::{export_beamng_zip, export_fs25_zip, export_minecraft_zip_with_scale};
use wf_ir::io::{
    read_manifest, read_tile_buildings_and_roads, read_tile_elevation, read_tile_roads,
};
use wf_ir::projection::{LocalProjector, TileCoord};
use wf_ir::schema::{
    AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
    TileVectors, WorldManifest,
};
use wf_sources::cache::DiskCache;
use wf_sources::elevation::{
    CopernicusGlo30Provider, ElevationCascade, FlatZeroProvider, TerrariumHttpProvider,
    sample_elevation_grid_with_projector_report,
};
use wf_sources::enrichers::AttributionCollector;
use wf_sources::osm::{
    LandcoverPolygon, download_geofabrik_pbf, fetch_osm_bbox_full,
    rasterize_landcover_with_polygons, read_osm_pbf_bbox_full, supported_geofabrik_countries,
};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone)]
pub struct AppState {
    pub workspace_root: PathBuf,
    pub ui_dist_dir: PathBuf,
    pub registry: Arc<PluginRegistry>,
    pub progress_tx: broadcast::Sender<String>,
    pub auth_token: Option<String>,
    pub allowed_origin: Option<String>,
    pub ui_error_html: Option<String>,
    pub active_builds: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    pub documents_dir_override: Option<PathBuf>,
}

fn active_build_key(id: &str) -> String {
    #[cfg(windows)]
    {
        id.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        id.to_string()
    }
}

struct ActiveBuildGuard {
    builds: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    key: String,
}

impl Drop for ActiveBuildGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.builds.lock() {
            map.remove(&self.key);
        }
    }
}

fn emit_progress(
    tx: &broadcast::Sender<String>,
    project_id: &str,
    stage: &str,
    current: usize,
    total: usize,
    message: &str,
) {
    let pct = current
        .min(total)
        .saturating_mul(100)
        .checked_div(total)
        .map_or(0, |v| v.min(100));
    let payload = serde_json::json!({
        "type": "progress",
        "project_id": project_id,
        "stage": stage,
        "current": current,
        "total": total,
        "pct": pct,
        "message": message
    });
    let _ = tx.send(payload.to_string());
}

fn is_unc_or_device_path(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with(r"\\?\unc\")
        || s.starts_with("//")
        || s.starts_with(r"\??\")
        || (s.starts_with(r"\\") && !s.starts_with(r"\\?\"))
}

fn has_pbf_ext(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".osm.pbf") || lower.ends_with(".pbf")
}

fn validate_pbf_path(raw: &str) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Empty PBF path"));
    }
    if is_unc_or_device_path(trimmed) || trimmed.starts_with(r"\\?\") {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "UNC/network paths are not permitted for local PBF input",
        ));
    }
    if !has_pbf_ext(trimmed) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Local PBF path must end in .osm.pbf or .pbf",
        ));
    }
    let canon = std::fs::canonicalize(trimmed).map_err(|_| {
        json_err(
            StatusCode::BAD_REQUEST,
            format!("Local .osm.pbf file not found: {trimmed}"),
        )
    })?;
    let canon_str = canon.to_string_lossy();
    if is_unc_or_device_path(&canon_str) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "UNC/network paths are not permitted for local PBF input",
        ));
    }
    let canon_name = canon.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !has_pbf_ext(canon_name) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Resolved local PBF target must end in .osm.pbf or .pbf",
        ));
    }
    let canon_meta = std::fs::symlink_metadata(&canon).map_err(|_| {
        json_err(
            StatusCode::BAD_REQUEST,
            format!("Local .osm.pbf file metadata unavailable: {trimmed}"),
        )
    })?;
    if !canon_meta.is_file() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Local .osm.pbf path is not a regular file: {trimmed}"),
        ));
    }
    Ok(canon)
}

#[derive(Serialize)]
pub struct ProjectSummary {
    pub id: String,
    pub selection_name: String,
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub scale: Option<ScaleMode>,
    pub preset: Option<DataPreset>,
    pub tiles: Vec<String>,
    pub bbox: Option<[f64; 4]>,
    pub disk_bytes: u64,
    pub updated_at_unix: u64,
    pub exported_files: Vec<String>,
    pub road_count: usize,
    pub building_count: usize,
    pub spawn_lat: Option<f64>,
    pub spawn_lon: Option<f64>,
    pub spawn_label: Option<String>,
    #[serde(default)]
    pub route_waypoints: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub max_tiles: Option<usize>,
}

pub fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable for session token");
    hex::encode(bytes)
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Deserialize)]
pub struct WsAuthQuery {
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
}

#[derive(Serialize)]
pub struct CreateProjectResponse {
    pub id: String,
}

#[derive(Deserialize)]
pub struct BuildProjectRequest {
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub scale: ScaleMode,
    pub preset: DataPreset,
    #[serde(default)]
    pub include_non_commercial: bool,
    #[serde(default)]
    pub offline_demo: bool,
    #[serde(default)]
    pub selection_name: Option<String>,
    #[serde(default)]
    pub selection_scope: Option<String>,
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub max_tiles: Option<usize>,
    #[serde(default)]
    pub pbf_path: Option<String>,
    #[serde(default)]
    pub spawn_lat: Option<f64>,
    #[serde(default)]
    pub spawn_lon: Option<f64>,
    #[serde(default)]
    pub spawn_label: Option<String>,
    #[serde(default)]
    pub route_waypoints: Option<Vec<[f64; 2]>>,
}

#[derive(Serialize)]
pub struct BuildProjectResponse {
    pub project_id: String,
    pub tiles: Vec<String>,
    pub total_estimated_tiles: usize,
    pub selection_name: String,
    pub road_count: usize,
    pub building_count: usize,
    pub used_live_osm: bool,
    pub used_live_dem: bool,
    pub fallback_reason: Option<String>,
    pub failed_tiles: Vec<String>,
    pub partial_coverage_warning: Option<String>,
    pub attribution: Vec<AttributionEntry>,
    pub has_non_commercial: bool,
    pub dem_resolution: u32,
    pub built_bbox: Option<[f64; 4]>,
}

#[derive(Deserialize)]
pub struct AtlasSearchQuery {
    pub q: String,
}

#[derive(Deserialize)]
pub struct AtlasRouteRequest {
    pub from_lat: f64,
    pub from_lon: f64,
    pub to_lat: f64,
    pub to_lon: f64,
    #[serde(default = "default_route_scale")]
    pub scale: ScaleMode,
    #[serde(default)]
    pub max_tiles: Option<usize>,
}

fn default_route_scale() -> ScaleMode {
    ScaleMode::OneToOne
}

#[derive(Serialize, Deserialize)]
pub struct AtlasRouteResponse {
    pub points: Vec<[f64; 2]>,
    pub distance_km: f64,
    pub bbox: [f64; 4],
    pub estimated_tiles: usize,
    pub corridor_tiles: usize,
    pub used_live_osrm: bool,
}

#[derive(Serialize, Deserialize)]
pub struct AtlasSearchResult {
    pub name: String,
    pub display_name: String,
    pub scope: String,
    pub country_code: Option<String>,
    pub bbox: [f64; 4],
    pub center: [f64; 2],
    pub geojson: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct GeofabrikRequest {
    pub country_code: String,
}

#[derive(Serialize)]
pub struct GeofabrikResponse {
    pub path: String,
    pub bytes: u64,
    pub cached: bool,
}

#[derive(Serialize)]
pub struct PickPbfResponse {
    pub path: Option<String>,
}

#[derive(Deserialize)]
pub struct ExportRequest {
    pub plugin_id: String,
    pub tile_id: String,
    #[serde(default = "default_dlc_mode")]
    pub dlc_mode: String,
    #[serde(default = "default_perf_tier")]
    pub perf_tier: String,
    #[serde(default = "default_game_target")]
    pub game_target: String,
    #[serde(default)]
    pub minecraft_scale: Option<u32>,
    #[serde(default)]
    pub building_budget: Option<u32>,
}

#[derive(Deserialize)]
pub struct VerifyLogRequest {
    #[serde(default = "default_game_target")]
    pub game_target: String,
    #[serde(default)]
    pub log_path: Option<String>,
    #[serde(default)]
    pub log_kind: Option<String>,
    #[serde(default)]
    pub drive_delivery_verified: bool,
    #[serde(default)]
    pub save_reload_verified: bool,
}

fn default_game_target() -> String {
    "ets2".to_string()
}

#[derive(Deserialize)]
pub struct GameTargetQuery {
    #[serde(default = "default_game_target")]
    pub game: String,
    #[serde(default)]
    pub dlc_mode: Option<String>,
    #[serde(default)]
    pub perf_tier: Option<String>,
    #[serde(default)]
    pub building_budget: Option<u32>,
}

fn default_dlc_mode() -> String {
    "base".to_string()
}

fn default_perf_tier() -> String {
    "balanced".to_string()
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<PluginEvent>) {
    (
        status,
        Json(PluginEvent {
            status: "error".to_string(),
            message: msg.into(),
            data: None,
        }),
    )
}

fn parse_game_target(raw: &str) -> Result<&'static str, (StatusCode, Json<PluginEvent>)> {
    if raw.eq_ignore_ascii_case("ets2") {
        Ok("ets2")
    } else if raw.eq_ignore_ascii_case("ats") {
        Ok("ats")
    } else {
        Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Invalid game target '{raw}': expected 'ets2' or 'ats'"),
        ))
    }
}

fn compute_grid_slice(cols: usize, rows: usize, max_tiles: usize) -> (usize, usize) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let budget = max_tiles.max(1);
    if cols.saturating_mul(rows) <= budget {
        return (cols, rows);
    }
    let aspect = (cols as f64) / (rows as f64);
    let mut tc = ((budget as f64 * aspect).sqrt().round() as usize).clamp(1, cols.min(budget));
    let mut tr = (budget / tc).clamp(1, rows);
    if tc < cols && (tc + 1).saturating_mul(tr) <= budget {
        tc = (budget / tr).min(cols);
    }
    if tr < rows && tc.saturating_mul(tr + 1) <= budget {
        tr = (budget / tc).min(rows);
    }
    (tc.max(1), tr.max(1))
}

fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R_KM: f64 = 6371.0088;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat * 0.5).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon * 0.5).sin().powi(2);
    2.0 * R_KM * a.sqrt().clamp(0.0, 1.0).asin()
}

const MAX_ROUTE_WAYPOINTS: usize = 512;
const MAX_CORRIDOR_DDA_STEPS: usize = 20_000;

fn validate_route_waypoints(waypoints: &[[f64; 2]]) -> Result<(), String> {
    if waypoints.len() < 2 {
        return Err("route_waypoints must contain at least 2 [lat, lon] points".to_string());
    }
    if waypoints.len() > MAX_ROUTE_WAYPOINTS {
        return Err(format!(
            "route_waypoints exceeds maximum of {MAX_ROUTE_WAYPOINTS} points"
        ));
    }
    for (idx, &[lat, lon]) in waypoints.iter().enumerate() {
        if !lat.is_finite()
            || !lon.is_finite()
            || !(-85.0..=85.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
        {
            return Err(format!(
                "route_waypoints[{idx}] has invalid coordinates ({lat}, {lon})"
            ));
        }
    }
    Ok(())
}

/// Exact 2D Supercover Grid DDA traversal so every single tile touched by a polyline segment
/// (including diagonal corner grazes) is visited in contiguous order without ever dropping tiles!
fn traverse_grid_supercover_dda(
    gx0: f64,
    gy0: f64,
    gx1: f64,
    gy1: f64,
    seen: &mut HashSet<(i32, i32)>,
    ordered: &mut Vec<(i32, i32)>,
    steps_remaining: &mut usize,
) -> bool {
    let mut cx = gx0.floor().max(0.0) as i32;
    let mut cy = gy0.floor().max(0.0) as i32;
    let ex = gx1.floor().max(0.0) as i32;
    let ey = gy1.floor().max(0.0) as i32;

    if seen.insert((cx, cy)) {
        ordered.push((cx, cy));
    }
    if cx == ex && cy == ey {
        return true;
    }

    let dx = gx1 - gx0;
    let dy = gy1 - gy0;
    let step_x = if dx > 0.0 {
        1
    } else if dx < 0.0 {
        -1
    } else {
        0
    };
    let step_y = if dy > 0.0 {
        1
    } else if dy < 0.0 {
        -1
    } else {
        0
    };

    let t_delta_x = if dx.abs() > 1e-12 {
        (1.0 / dx).abs()
    } else {
        f64::INFINITY
    };
    let t_delta_y = if dy.abs() > 1e-12 {
        (1.0 / dy).abs()
    } else {
        f64::INFINITY
    };

    let mut t_max_x = if step_x > 0 {
        ((f64::from(cx + 1) - gx0) / dx).abs()
    } else if step_x < 0 {
        ((gx0 - f64::from(cx)) / dx.abs()).abs()
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((f64::from(cy + 1) - gy0) / dy).abs()
    } else if step_y < 0 {
        ((gy0 - f64::from(cy)) / dy.abs()).abs()
    } else {
        f64::INFINITY
    };

    while cx != ex || cy != ey {
        if *steps_remaining == 0 {
            return false;
        }
        *steps_remaining -= 1;

        if (t_max_x - t_max_y).abs() <= 1e-9 {
            // Exact corner crossing: add both orthogonal neighbors (supercover) so road continuity never breaks!
            let nx = (cx + step_x).max(0);
            let ny = (cy + step_y).max(0);
            if seen.insert((nx, cy)) {
                ordered.push((nx, cy));
            }
            if seen.insert((cx, ny)) {
                ordered.push((cx, ny));
            }
            cx = nx;
            cy = ny;
            t_max_x += t_delta_x;
            t_max_y += t_delta_y;
        } else if t_max_x < t_max_y {
            cx = (cx + step_x).max(0);
            t_max_x += t_delta_x;
        } else {
            cy = (cy + step_y).max(0);
            t_max_y += t_delta_y;
        }
        if seen.insert((cx, cy)) {
            ordered.push((cx, cy));
        }
    }
    true
}

/// Computes the exact ordered list of `(tx, ty)` corridor tiles intersected by a driving route
/// polyline `[lat, lon][]` via Supercover Grid DDA, plus the tight `[south, west, north, east]`
/// envelope of ONLY the selected (`taken`) corridor tiles (preventing huge PBF OOM on budgeted slices!).
fn select_corridor_tiles(
    waypoints: &[[f64; 2]],
    scale: ScaleMode,
    max_tiles: usize,
) -> Result<(Vec<String>, usize, [f64; 4]), String> {
    validate_route_waypoints(waypoints)?;

    let tile_span_m = 4000.0 * scale.divisor();
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    for &[lat, lon] in waypoints {
        min_lat = min_lat.min(lat);
        max_lat = max_lat.max(lat);
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
    }
    let mid_lat = (min_lat + max_lat) * 0.5;
    let pad_lat = (tile_span_m * 0.25) / 111_320.0;
    let pad_lon = pad_lat / mid_lat.to_radians().cos().max(0.15);
    let south = (min_lat - pad_lat).clamp(-85.0, 85.0);
    let north = (max_lat + pad_lat).clamp(south + 1e-4, 85.0);
    let west = (min_lon - pad_lon).clamp(-180.0, 180.0);
    let east = (max_lon + pad_lon).clamp(west + 1e-4, 180.0);

    let proj = LocalProjector::new_for_span(south, west, (east - west).abs());
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut ordered: Vec<(i32, i32)> = Vec::new();
    let mut steps_remaining = MAX_CORRIDOR_DDA_STEPS;

    for win in waypoints.windows(2) {
        let (x0, y0) = proj.project(win[0][0], win[0][1]);
        let (x1, y1) = proj.project(win[1][0], win[1][1]);
        let ok = traverse_grid_supercover_dda(
            x0 / tile_span_m,
            y0 / tile_span_m,
            x1 / tile_span_m,
            y1 / tile_span_m,
            &mut seen,
            &mut ordered,
            &mut steps_remaining,
        );
        if !ok {
            return Err("Route corridor exceeds maximum traversal complexity; use a coarser scale (1:5 or 1:10) or shorter route.".to_string());
        }
    }
    if ordered.is_empty() {
        ordered.push((0, 0));
    }
    let total_corridor = ordered.len();
    let budget = max_tiles.clamp(1, 64);
    let mut taken: Vec<(i32, i32)> = if ordered.len() <= budget {
        ordered
    } else {
        ordered.into_iter().take(budget).collect()
    };

    // Re-origin selected corridor tiles to (0, 0) and compute the TIGHT bbox of ONLY the selected
    // tiles so budgeted slices of long routes never ingest a whole continent's PBF into memory!
    let min_tx = taken.iter().map(|&(tx, _)| tx).min().unwrap_or(0);
    let min_ty = taken.iter().map(|&(_, ty)| ty).min().unwrap_or(0);
    let max_tx = taken.iter().map(|&(tx, _)| tx).max().unwrap_or(0) + 1;
    let max_ty = taken.iter().map(|&(_, ty)| ty).max().unwrap_or(0) + 1;
    let (sel_s, sel_w) = proj.unproject(
        f64::from(min_tx) * tile_span_m,
        f64::from(min_ty) * tile_span_m,
    );
    let (sel_n, sel_e) = proj.unproject(
        f64::from(max_tx) * tile_span_m,
        f64::from(max_ty) * tile_span_m,
    );
    let out_bbox = [
        sel_s.clamp(-85.0, 85.0),
        sel_w.clamp(-180.0, 180.0),
        sel_n.clamp(sel_s + 1e-4, 85.0),
        sel_e.clamp(sel_w + 1e-4, 180.0),
    ];
    for t in &mut taken {
        t.0 -= min_tx;
        t.1 -= min_ty;
    }
    taken.sort_by_key(|&(tx, ty)| (ty, tx));
    let ids = taken
        .into_iter()
        .map(|(tx, ty)| TileCoord { tx, ty }.to_id())
        .collect();
    let _ = (north, east);
    Ok((ids, total_corridor, out_bbox))
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
}

fn is_allowed_local_origin(origin: &str, allowed_origin: Option<&str>) -> bool {
    if matches!(
        origin,
        "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
    ) {
        return true;
    }
    if let Some(allowed) = allowed_origin {
        return origin.eq_ignore_ascii_case(allowed);
    }
    false
}

fn is_allowed_host(host: &str, allowed_origin: Option<&str>) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    let (hostname, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((h, after)) = rest.split_once(']') else {
            return false;
        };
        let p = after.strip_prefix(':');
        (format!("[{h}]"), p)
    } else if let Some((h, p)) = host.split_once(':') {
        (h.to_string(), Some(p))
    } else {
        (host.clone(), None)
    };
    if !matches!(hostname.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return false;
    }
    if let Some(allowed) = allowed_origin
        && let Some(allowed_host) = allowed
            .strip_prefix("http://")
            .or_else(|| allowed.strip_prefix("https://"))
    {
        let expected_port = allowed_host
            .rsplit_once(':')
            .map(|(_, p)| p)
            .filter(|p| p.chars().all(|c| c.is_ascii_digit()));
        if let Some(exp_p) = expected_port {
            return port == Some(exp_p);
        }
    }
    port.is_none_or(|p| !p.is_empty() && p.parse::<u16>().is_ok())
}

const STUDIO_CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://tiles.openfreemap.org https://*.openfreemap.org https://tiles.maps.eox.at https://server.arcgisonline.com; connect-src 'self' blob: http://127.0.0.1:* ws://127.0.0.1:* https://tiles.openfreemap.org https://*.openfreemap.org https://tiles.maps.eox.at https://server.arcgisonline.com; worker-src 'self' blob:; font-src 'self' data:;";

fn is_mutating_method(m: &Method) -> bool {
    matches!(
        *m,
        Method::POST | Method::DELETE | Method::PUT | Method::PATCH
    )
}

async fn require_session_token(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if let Some(expected) = state.auth_token.as_deref() {
        // 1. DNS-rebinding defense: validate Host header on every request
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !is_allowed_host(host, state.allowed_origin.as_deref()) {
            return (
                StatusCode::FORBIDDEN,
                Json(PluginEvent {
                    status: "error".to_string(),
                    message: "Forbidden Host header".to_string(),
                    data: None,
                }),
            )
                .into_response();
        }

        let path = req.uri().path();
        let is_ws = path.starts_with("/api/jobs/") && path.ends_with("/ws");
        let is_preview = path.ends_with("/preview.glb") || path.ends_with("/preview-world.glb");

        // 2. Origin check on ALL mutating requests and WS upgrades when Origin header is present
        if (is_mutating_method(req.method()) || is_ws)
            && let Some(origin) = req
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
            && !is_allowed_local_origin(origin, state.allowed_origin.as_deref())
        {
            return (
                StatusCode::FORBIDDEN,
                Json(PluginEvent {
                    status: "error".to_string(),
                    message: "Forbidden Origin header".to_string(),
                    data: None,
                }),
            )
                .into_response();
        }

        // 3. Session token enforcement on mutating methods, WS, and GLB previews
        if is_mutating_method(req.method()) {
            let provided = req
                .headers()
                .get("x-wf-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !ct_eq(provided, expected) {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(PluginEvent {
                        status: "error".to_string(),
                        message: "Missing or invalid X-WF-Token header".to_string(),
                        data: None,
                    }),
                )
                    .into_response();
            }
        } else if is_ws || is_preview {
            let header_tok = req
                .headers()
                .get("x-wf-token")
                .and_then(|v| v.to_str().ok());
            let query_tok = req
                .uri()
                .query()
                .and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("token=")));
            let provided = header_tok.or(query_tok).unwrap_or("");
            if !ct_eq(provided, expected) {
                return (StatusCode::UNAUTHORIZED, "Missing or invalid session token")
                    .into_response();
            }
        }
    }
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(STUDIO_CSP_HEADER),
    );
    resp
}

fn inject_token_meta(html: &str, token: Option<&str>) -> String {
    let Some(tok) = token else {
        return html.to_string();
    };
    let meta = format!(r#"<meta name="wf-token" content="{tok}" />"#);
    if let Some(pos) = html.find("</head>") {
        let mut out = String::with_capacity(html.len() + meta.len() + 2);
        out.push_str(&html[..pos]);
        out.push_str(&meta);
        out.push_str(&html[pos..]);
        out
    } else {
        format!("{meta}{html}")
    }
}

async fn serve_index_html(State(state): State<AppState>) -> Response {
    if let Some(err_html) = &state.ui_error_html {
        return (StatusCode::SERVICE_UNAVAILABLE, Html(err_html.clone())).into_response();
    }
    let index_path = state.ui_dist_dir.join("index.html");
    match tokio::fs::read_to_string(&index_path).await {
        Ok(html) => Html(inject_token_meta(&html, state.auth_token.as_deref())).into_response(),
        Err(_) => (
            StatusCode::NOT_FOUND,
            Html("<h1>WorldForge Studio</h1><p>UI bundle missing index.html</p>".to_string()),
        )
            .into_response(),
    }
}

async fn list_supported_geofabrik() -> Json<Vec<&'static str>> {
    Json(supported_geofabrik_countries().to_vec())
}

pub fn build_router(state: AppState) -> Router {
    let ui_dist = state.ui_dist_dir.clone();
    let allowed_origin = state.allowed_origin.clone();
    let has_ui_error = state.ui_error_html.is_some();
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/atlas/search", get(atlas_search))
        .route("/api/atlas/route", post(atlas_route))
        .route(
            "/api/sources/geofabrik/supported",
            get(list_supported_geofabrik),
        )
        .route("/api/sources/geofabrik", post(fetch_geofabrik))
        .route("/api/dialog/pick-pbf", post(pick_pbf_dialog))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/{id}", delete(delete_project))
        .route("/api/projects/{id}/build", post(build_project))
        .route("/api/projects/{id}/cancel", post(cancel_project_build))
        .route("/api/projects/{id}/export", post(export_project))
        .route("/api/projects/{id}/validation", get(get_project_validation))
        .route(
            "/api/projects/{id}/verify-ets2-log",
            post(verify_ets2_game_log),
        )
        .route("/api/projects/{id}/export-haulpack", post(export_haulpack))
        .route("/api/projects/{id}/open-export", post(open_export_folder))
        .route("/api/projects/{id}/install-ets2", post(install_ets2_mod))
        .route(
            "/api/projects/{id}/create-ets2-profile",
            post(create_ets2_profile),
        )
        .route(
            "/api/projects/{id}/inspect-point",
            get(inspect_project_point),
        )
        .route("/api/projects/{id}/route-3d", get(get_project_route_3d))
        .route(
            "/api/projects/{id}/launch-ets2-editor",
            post(launch_ets2_editor),
        )
        .route(
            "/api/projects/{id}/validate-ets2-editor",
            post(validate_ets2_editor_oneshot),
        )
        .route(
            "/api/projects/{id}/preview-world.glb",
            get(preview_world_glb),
        )
        .route(
            "/api/projects/{id}/tiles/{tile_id}/preview.glb",
            get(preview_glb),
        )
        .route("/api/jobs/{job_id}/ws", get(job_ws));

    if has_ui_error {
        router = router
            .route("/", get(serve_index_html))
            .route("/index.html", get(serve_index_html))
            .fallback(get(serve_index_html));
    } else if ui_dist.exists() {
        router = router
            .route("/", get(serve_index_html))
            .route("/index.html", get(serve_index_html))
            .fallback_service(
                ServeDir::new(ui_dist)
                    .not_found_service(get(serve_index_html).with_state(state.clone())),
            );
    }

    router
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_session_token,
        ))
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(move |origin: &HeaderValue, _| {
                    is_allowed_local_origin(
                        origin.to_str().unwrap_or(""),
                        allowed_origin.as_deref(),
                    )
                }))
                .allow_methods([
                    Method::GET,
                    Method::POST,
                    Method::DELETE,
                    Method::PUT,
                    Method::PATCH,
                    Method::OPTIONS,
                ])
                .allow_headers([header::CONTENT_TYPE, HeaderName::from_static("x-wf-token")]),
        )
        .with_state(state)
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn atlas_search(
    State(state): State<AppState>,
    Query(query): Query<AtlasSearchQuery>,
) -> Json<Vec<AtlasSearchResult>> {
    let q = query.q.trim();
    if q.len() < 2 {
        return Json(Vec::new());
    }
    let cache = DiskCache::new(state.workspace_root.join("http_cache"));
    let cache_key = q.to_lowercase();
    if let Ok(Some(bytes)) = cache.get_bytes("nominatim", &cache_key)
        && let Ok(cached) = serde_json::from_slice::<Vec<AtlasSearchResult>>(&bytes)
    {
        return Json(cached);
    }

    let Ok(client) = reqwest::Client::builder()
        .user_agent(concat!(
            "WorldForge/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/legendary-cookie/worldforge)"
        ))
        .timeout(std::time::Duration::from_secs(12))
        .build()
    else {
        return Json(Vec::new());
    };

    let Ok(resp) = client
        .get("https://nominatim.openstreetmap.org/search")
        .query(&[
            ("format", "jsonv2"),
            ("addressdetails", "1"),
            ("polygon_geojson", "1"),
            ("polygon_threshold", "0.01"),
            ("limit", "8"),
            ("q", q),
        ])
        .send()
        .await
    else {
        return Json(Vec::new());
    };

    let Ok(items) = resp.json::<Vec<serde_json::Value>>().await else {
        return Json(Vec::new());
    };

    let results: Vec<AtlasSearchResult> = items
        .into_iter()
        .filter_map(|item| {
            let display_name = item.get("display_name")?.as_str()?.to_string();
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    display_name
                        .split(',')
                        .next()
                        .unwrap_or(&display_name)
                        .trim()
                        .to_string()
                });
            let bb = item.get("boundingbox")?.as_array()?;
            if bb.len() != 4 {
                return None;
            }
            let south: f64 = bb[0].as_str()?.parse().ok()?;
            let north: f64 = bb[1].as_str()?.parse().ok()?;
            let west: f64 = bb[2].as_str()?.parse().ok()?;
            let east: f64 = bb[3].as_str()?.parse().ok()?;
            let lat: f64 = item.get("lat")?.as_str()?.parse().ok()?;
            let lon: f64 = item.get("lon")?.as_str()?.parse().ok()?;
            let addresstype = item
                .get("addresstype")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let scope = match addresstype {
                "continent" => "continent",
                "country" => "country",
                "state" | "region" | "province" | "county" => "region",
                _ => "city",
            }
            .to_string();
            let country_code = item
                .get("address")
                .and_then(|a| a.get("country_code"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty());
            let geojson = item.get("geojson").cloned();
            Some(AtlasSearchResult {
                name,
                display_name,
                scope,
                country_code,
                bbox: [south, west, north, east],
                center: [lat, lon],
                geojson,
            })
        })
        .collect();

    if let Ok(bytes) = serde_json::to_vec(&results) {
        let _ = cache.put_bytes("nominatim", &cache_key, &bytes);
    }
    Json(results)
}

async fn atlas_route(
    State(state): State<AppState>,
    Json(req): Json<AtlasRouteRequest>,
) -> Result<Json<AtlasRouteResponse>, (StatusCode, Json<PluginEvent>)> {
    if !req.from_lat.is_finite()
        || !req.from_lon.is_finite()
        || !req.to_lat.is_finite()
        || !req.to_lon.is_finite()
        || !(-85.0..=85.0).contains(&req.from_lat)
        || !(-85.0..=85.0).contains(&req.to_lat)
        || !(-180.0..=180.0).contains(&req.from_lon)
        || !(-180.0..=180.0).contains(&req.to_lon)
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Invalid From/To route coordinates",
        ));
    }

    let max_tiles = req.max_tiles.unwrap_or(8).clamp(1, 64);
    let cache = DiskCache::new(state.workspace_root.join("http_cache"));
    let cache_key = format!(
        "v1:{:.4},{:.4}->{:.4},{:.4}",
        req.from_lat, req.from_lon, req.to_lat, req.to_lon
    );

    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut distance_km = 0.0f64;
    let mut used_live_osrm = false;

    if let Ok(Some(bytes)) = cache.get_bytes("osrm", &cache_key)
        && let Ok((cached_pts, cached_km)) = serde_json::from_slice::<(Vec<[f64; 2]>, f64)>(&bytes)
        && cached_pts.len() >= 2
    {
        points = cached_pts;
        distance_km = cached_km;
        used_live_osrm = true;
    } else if let Ok(client) = reqwest::Client::builder()
        .user_agent(concat!(
            "WorldForge/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/legendary-cookie/worldforge)"
        ))
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        let url = format!(
            "https://router.project-osrm.org/route/v1/driving/{:.6},{:.6};{:.6},{:.6}?overview=simplified&geometries=geojson",
            req.from_lon, req.from_lat, req.to_lon, req.to_lat
        );
        if let Ok(resp) = client.get(&url).send().await
            && resp.status().is_success()
            && let Ok(val) = resp.json::<serde_json::Value>().await
            && let Some(route0) = val
                .get("routes")
                .and_then(|r| r.as_array())
                .and_then(|a| a.first())
            && let Some(coords) = route0
                .get("geometry")
                .and_then(|g| g.get("coordinates"))
                .and_then(|c| c.as_array())
        {
            let raw_pts: Vec<[f64; 2]> = coords
                .iter()
                .filter_map(|pt| {
                    let arr = pt.as_array()?;
                    let lon = arr.first()?.as_f64()?;
                    let lat = arr.get(1)?.as_f64()?;
                    if lat.is_finite() && lon.is_finite() {
                        Some([lat, lon])
                    } else {
                        None
                    }
                })
                .collect();
            if raw_pts.len() >= 2 {
                distance_km = route0
                    .get("distance")
                    .and_then(|d| d.as_f64())
                    .map(|m| m / 1000.0)
                    .unwrap_or_else(|| {
                        raw_pts
                            .windows(2)
                            .map(|w| haversine_km(w[0][0], w[0][1], w[1][0], w[1][1]))
                            .sum()
                    });
                // Preserve <= 480 waypoints (below MAX_ROUTE_WAYPOINTS=512) without discarding intermediate bends!
                points = if raw_pts.len() > 480 {
                    let step = (raw_pts.len() - 1) as f64 / 479.0;
                    let mut thin = Vec::with_capacity(480);
                    for i in 0..479 {
                        thin.push(raw_pts[(i as f64 * step).round() as usize]);
                    }
                    thin.push(*raw_pts.last().unwrap());
                    thin
                } else {
                    raw_pts
                };
                used_live_osrm = true;
                if let Ok(bytes) = serde_json::to_vec(&(&points, distance_km)) {
                    let _ = cache.put_bytes("osrm", &cache_key, &bytes);
                }
            }
        }
    }

    if points.len() < 2 {
        // Offline / water-crossing fallback: smooth geodesic corridor line
        let steps = 20usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            points.push([
                req.from_lat + (req.to_lat - req.from_lat) * t,
                req.from_lon + (req.to_lon - req.from_lon) * t,
            ]);
        }
        distance_km = haversine_km(req.from_lat, req.from_lon, req.to_lat, req.to_lon);
    }

    let (tile_ids, total_corridor, bbox) = select_corridor_tiles(&points, req.scale, max_tiles)
        .map_err(|msg| json_err(StatusCode::BAD_REQUEST, msg))?;

    Ok(Json(AtlasRouteResponse {
        points,
        distance_km: (distance_km * 100.0).round() / 100.0,
        bbox,
        estimated_tiles: total_corridor,
        corridor_tiles: tile_ids.len(),
        used_live_osrm,
    }))
}

async fn fetch_geofabrik(
    State(state): State<AppState>,
    Json(req): Json<GeofabrikRequest>,
) -> Result<Json<GeofabrikResponse>, StatusCode> {
    let dest_dir = state.workspace_root.join("pbf_cache");
    let _ = state.progress_tx.send(format!(
        "Downloading Geofabrik .osm.pbf for {}...",
        req.country_code
    ));
    let (path, bytes, cached) = download_geofabrik_pbf(&req.country_code, &dest_dir)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let _ = state.progress_tx.send(format!(
        "Geofabrik .osm.pbf ready: {} ({:.1} MB)",
        path.display(),
        bytes as f64 / (1024.0 * 1024.0)
    ));
    Ok(Json(GeofabrikResponse {
        path: path.to_string_lossy().to_string(),
        bytes,
        cached,
    }))
}

async fn pick_pbf_dialog() -> Json<PickPbfResponse> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let out = tokio::task::spawn_blocking(|| {
            std::process::Command::new("powershell")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "-NoProfile",
                    "-STA",
                    "-Command",
                    "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'OSM PBF (*.osm.pbf)|*.osm.pbf|All files (*.*)|*.*'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }",
                ])
                .output()
                .ok()
                .and_then(|o| {
                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if s.is_empty() { None } else { Some(s) }
                })
        })
        .await
        .ok()
        .flatten();
        Json(PickPbfResponse { path: out })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Json(PickPbfResponse { path: None })
    }
}

async fn list_plugins(State(state): State<AppState>) -> Json<Vec<PluginManifest>> {
    Json(state.registry.list().into_iter().cloned().collect())
}

async fn probe_plugin(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid plugin id"));
    }
    let plugin = state
        .registry
        .get(&id)
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, format!("Unknown plugin: {id}")))?;
    let game_target = parse_game_target(&q.game)?;
    let is_scs = id == "scs";
    let ev = tokio::task::spawn_blocking(move || {
        let args: Vec<&str> = if is_scs {
            vec!["--game", game_target]
        } else {
            vec![]
        };
        run_plugin_command(&plugin, "probe", &args)
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Probe task panicked"))?
    .map_err(|e| json_err(StatusCode::BAD_GATEWAY, format!("{e}")))?;
    Ok(Json(ev))
}

fn compute_dir_size_bytes(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
            } else if p.is_dir() {
                total = total.saturating_add(compute_dir_size_bytes(&p));
            }
        }
    }
    total
}

async fn list_projects(State(state): State<AppState>) -> Json<Vec<ProjectSummary>> {
    let projects_root = state.workspace_root.join("projects");
    let Ok(entries) = std::fs::read_dir(&projects_root) else {
        return Json(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let proj_dir = entry.path();
        if !proj_dir.is_dir() {
            continue;
        }
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_segment(&id) {
            continue;
        }
        let ir_root = proj_dir.join("ir/v1");
        let manifest = read_manifest(&ir_root).ok();
        let meta: Option<serde_json::Value> =
            std::fs::read_to_string(proj_dir.join("project.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
        let selection_name = meta
            .as_ref()
            .and_then(|m| m.get("selection_name").and_then(|v| v.as_str()))
            .map(str::to_string)
            .unwrap_or_else(|| id.clone());
        let bbox = meta.as_ref().and_then(|m| {
            m.get("bbox").and_then(|v| {
                let arr = v.as_array()?;
                if arr.len() == 4 {
                    Some([
                        arr[0].as_f64()?,
                        arr[1].as_f64()?,
                        arr[2].as_f64()?,
                        arr[3].as_f64()?,
                    ])
                } else {
                    None
                }
            })
        });
        let updated_at_unix = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut exported_files = Vec::new();
        if let Ok(exp_entries) = std::fs::read_dir(proj_dir.join("export")) {
            for ee in exp_entries.flatten() {
                if ee.path().is_file()
                    && let Some(name) = ee.file_name().to_str()
                    && !name.ends_with(".lock")
                {
                    exported_files.push(name.to_string());
                }
            }
        }
        exported_files.sort();
        let disk_bytes = compute_dir_size_bytes(&proj_dir);
        let road_count = meta
            .as_ref()
            .and_then(|m| m.get("road_count").and_then(|v| v.as_u64()))
            .unwrap_or(0) as usize;
        let building_count = meta
            .as_ref()
            .and_then(|m| m.get("building_count").and_then(|v| v.as_u64()))
            .unwrap_or(0) as usize;
        let spawn_lat = meta
            .as_ref()
            .and_then(|m| m.get("spawn_lat").and_then(|v| v.as_f64()));
        let spawn_lon = meta
            .as_ref()
            .and_then(|m| m.get("spawn_lon").and_then(|v| v.as_f64()));
        let spawn_label = meta
            .as_ref()
            .and_then(|m| m.get("spawn_label").and_then(|v| v.as_str()))
            .map(str::to_string);
        let route_waypoints = meta
            .as_ref()
            .and_then(|m| m.get("route_waypoints"))
            .and_then(|v| serde_json::from_value::<Vec<[f64; 2]>>(v.clone()).ok())
            .filter(|wps| wps.len() >= 2);
        let saved_max_tiles = meta
            .as_ref()
            .and_then(|m| m.get("max_tiles").and_then(|v| v.as_u64()))
            .map(|n| n as usize);
        out.push(ProjectSummary {
            id,
            selection_name,
            origin_lat: manifest.as_ref().map(|m| m.origin_lat).unwrap_or(0.0),
            origin_lon: manifest.as_ref().map(|m| m.origin_lon).unwrap_or(0.0),
            scale: manifest.as_ref().map(|m| m.scale),
            preset: manifest.as_ref().map(|m| m.preset),
            tiles: manifest.map(|m| m.tiles).unwrap_or_default(),
            bbox,
            disk_bytes,
            updated_at_unix,
            exported_files,
            road_count,
            building_count,
            spawn_lat,
            spawn_lon,
            spawn_label,
            route_waypoints,
            max_tiles: saved_max_tiles,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.updated_at_unix));
    Json(out)
}

async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let lock_key = active_build_key(&id);
    let delete_guard = {
        let mut map = state
            .active_builds
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Build lock poisoned"))?;
        if map.contains_key(&lock_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!("Cannot delete '{id}' while a build or delete is in progress"),
            ));
        }
        map.insert(lock_key.clone(), Arc::new(AtomicBool::new(false)));
        ActiveBuildGuard {
            builds: state.active_builds.clone(),
            key: lock_key,
        }
    };
    let projects_root = state.workspace_root.join("projects");
    let proj_dir = projects_root.join(&id);
    let id_log = id.clone();
    tokio::task::spawn_blocking(move || -> Result<(), (StatusCode, Json<PluginEvent>)> {
        let _guard = delete_guard;
        if !projects_root.exists() {
            return Err(json_err(StatusCode::NOT_FOUND, "Project not found"));
        }
        let meta = match std::fs::symlink_metadata(&proj_dir) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(json_err(StatusCode::NOT_FOUND, "Project not found"));
            }
            Err(e) => {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to inspect project '{id_log}': {e}"),
                ));
            }
        };
        #[cfg(windows)]
        let is_reparse = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x0400 != 0
        };
        #[cfg(not(windows))]
        let is_reparse = false;
        if meta.file_type().is_symlink() || is_reparse {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                "Refusing to delete symlink or reparse point project directory",
            ));
        }
        if !meta.is_dir() {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                "Invalid project directory",
            ));
        }
        let canon_root = std::fs::canonicalize(&projects_root)
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Canonicalize failed"))?;
        let canon_proj = std::fs::canonicalize(&proj_dir)
            .map_err(|_| json_err(StatusCode::BAD_REQUEST, "Invalid project directory"))?;
        let expected_name = proj_dir
            .file_name()
            .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid project path"))?;
        if canon_proj != canon_root.join(expected_name) {
            return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project path"));
        }
        std::fs::remove_dir_all(&proj_dir)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        Ok(())
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Delete worker panicked"))??;
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Deleted project {id}"),
        data: None,
    }))
}

async fn cancel_project_build(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let lock_key = active_build_key(&id);
    let flag = {
        let map = state
            .active_builds
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Build lock poisoned"))?;
        map.get(&lock_key).cloned()
    };
    let Some(flag) = flag else {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            format!("No active build found for '{id}'"),
        ));
    };
    flag.store(true, Ordering::Relaxed);
    emit_progress(
        &state.progress_tx,
        &id,
        "cancelling",
        0,
        1,
        &format!("Cancelling build for {id}..."),
    );
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Cancellation requested for {id}"),
        data: None,
    }))
}

async fn create_project(
    State(state): State<AppState>,
    Json(req): Json<CreateProjectRequest>,
) -> Result<Json<CreateProjectResponse>, StatusCode> {
    if !is_safe_segment(&req.name) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let proj_dir = state.workspace_root.join("projects").join(&req.name);
    std::fs::create_dir_all(&proj_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(CreateProjectResponse { id: req.name }))
}

async fn build_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<BuildProjectRequest>,
) -> Result<Json<BuildProjectResponse>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }

    // Per-project build mutex: refuse concurrent overlapping builds/deletes on the same project
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let lock_key = active_build_key(&id);
    {
        let mut map = state
            .active_builds
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Build lock poisoned"))?;
        if map.contains_key(&lock_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!("A build is already running for project '{id}'"),
            ));
        }
        map.insert(lock_key.clone(), cancel_flag.clone());
    }
    let build_guard = ActiveBuildGuard {
        builds: state.active_builds.clone(),
        key: lock_key,
    };

    emit_progress(
        &state.progress_tx,
        &id,
        "init",
        0,
        4,
        &format!("Starting build for {id}"),
    );

    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let tiles_root = ir_root.join("tiles");

    let max_tiles = req.max_tiles.unwrap_or(4).clamp(1, 64);
    let corridor_plan = match req.route_waypoints.as_deref() {
        Some(wps) => Some(
            select_corridor_tiles(wps, req.scale, max_tiles)
                .map_err(|msg| json_err(StatusCode::BAD_REQUEST, msg))?,
        ),
        None => None,
    };
    let is_corridor_build = corridor_plan.is_some();
    let (tile_ids, total_estimated_tiles, corridor_bbox) =
        if let Some((c_ids, c_total, c_bbox)) = corridor_plan {
            (c_ids, c_total, Some(c_bbox))
        } else if let Some([south, west, north, east]) = req.bbox {
            let lat_mid = (south + north) * 0.5;
            let width_m = ((east - west).abs() * 111_320.0 * lat_mid.to_radians().cos().max(0.1))
                / req.scale.divisor();
            let height_m = ((north - south).abs() * 111_320.0) / req.scale.divisor();
            let cols = ((width_m / 4000.0).ceil() as usize).max(1);
            let rows = ((height_m / 4000.0).ceil() as usize).max(1);
            let total = cols.saturating_mul(rows);

            let (take_cols, take_rows) = compute_grid_slice(cols, rows, max_tiles);
            let mut ids = Vec::new();
            for ty in 0..(take_rows as i32) {
                for tx in 0..(take_cols as i32) {
                    if ids.len() < max_tiles {
                        ids.push(TileCoord { tx, ty }.to_id());
                    }
                }
            }
            (ids, total, None)
        } else {
            (vec!["t+0000+0000".to_string()], 1, None)
        };

    let selection_name = req.selection_name.clone().unwrap_or_else(|| id.clone());
    let dem_res: u32 = match req.preset {
        DataPreset::Fast => 64,
        DataPreset::Balanced => 96,
        DataPreset::Ultra => 128,
    };

    let mut used_live_osm = false;
    let mut used_live_terrarium = false;
    let mut used_live_copernicus = false;
    let mut used_osm_landcover = false;
    let mut fallback_reason: Option<String> = None;
    let mut failed_tiles: Vec<String> = Vec::new();
    let mut built_bbox: Option<[f64; 4]> = req.bbox;
    let mut built_projection_span_lon: Option<f64> = None;
    let inputs: Vec<TileInput> = if req.offline_demo {
        emit_progress(
            &state.progress_tx,
            &id,
            "demo",
            1,
            4,
            &format!(
                "Generating {} ({} tile(s), offline demo, {:?} preset)...",
                selection_name,
                tile_ids.len(),
                req.preset
            ),
        );
        let demo_grid = match req.preset {
            DataPreset::Fast => 12,
            DataPreset::Balanced => 16,
            DataPreset::Ultra => 24,
        };
        let (base_rasters, base_vectors) = build_demo_tile_data(demo_grid, req.scale.divisor());
        tile_ids
            .iter()
            .enumerate()
            .map(|(tile_idx, tid)| {
                let mut vecs = base_vectors.clone();
                let id_base = (tile_idx as u64) * 1000;
                for b in &mut vecs.buildings {
                    b.id += id_base;
                }
                if tile_idx == 0 && req.spawn_lat.is_some() && req.spawn_lon.is_some() {
                    let label = req
                        .spawn_label
                        .as_deref()
                        .unwrap_or("My Home")
                        .trim()
                        .chars()
                        .take(40)
                        .collect::<String>();
                    vecs.props.push(wf_ir::schema::PropFeature {
                        id: (5u64 << 60) | 1,
                        kind: "user_home_spawn".to_string(),
                        x: 2000.0,
                        y: 12.0,
                        z: 2000.0,
                        heading_rad: 0.0,
                        subkind: if label.is_empty() {
                            "My Home".to_string()
                        } else {
                            label
                        },
                        points_xy: Vec::new(),
                        z_layer: 0,
                    });
                }
                TileInput {
                    tile_id: tid.clone(),
                    rasters: base_rasters.clone(),
                    vectors: vecs,
                }
            })
            .collect()
    } else {
        let terrarium_zoom = if req.preset == DataPreset::Ultra {
            13
        } else {
            12
        };
        emit_progress(
            &state.progress_tx,
            &id,
            "osm",
            1,
            4,
            &format!(
                "Fetching OSM + DEM (z{terrarium_zoom}, {dem_res}×{dem_res}) for {selection_name}..."
            ),
        );
        let cache = DiskCache::new(state.workspace_root.join("http_cache"));
        let tile_span_m = 4000.0 * req.scale.divisor();
        let side_cols = tile_ids
            .iter()
            .filter_map(|t| t.get(1..6).and_then(|s| s.parse::<i32>().ok()))
            .max()
            .unwrap_or(0)
            + 1;
        let side_rows = tile_ids
            .iter()
            .filter_map(|t| t.get(6..11).and_then(|s| s.parse::<i32>().ok()))
            .max()
            .unwrap_or(0)
            + 1;

        let total_span_lat = (f64::from(side_rows) * tile_span_m) / 111_320.0;
        let anchor_lat = req
            .spawn_lat
            .filter(|v| v.is_finite())
            .unwrap_or(req.origin_lat);
        let anchor_lon = req
            .spawn_lon
            .filter(|v| v.is_finite())
            .unwrap_or(req.origin_lon);
        let total_span_lon = (f64::from(side_cols) * tile_span_m)
            / (111_320.0 * anchor_lat.to_radians().cos().max(0.1));
        let (south, west) = if let Some([cs, cw, _, _]) = corridor_bbox {
            (cs.clamp(-85.0, 85.0), cw.clamp(-180.0, 180.0))
        } else if let Some([bs, bw, bn, be]) = req.bbox
            && (bn - bs).abs() <= total_span_lat * 1.15
            && (be - bw).abs() <= total_span_lon * 1.15
        {
            (bs.clamp(-85.0, 85.0), bw.clamp(-180.0, 180.0))
        } else {
            // Center the max_tiles slice on the pinned home coordinates (when provided) so
            // a pin near the edge of a large city is always covered by the generated tiles!
            (
                (anchor_lat - total_span_lat * 0.5).clamp(-85.0, 85.0),
                (anchor_lon - total_span_lon * 0.5).clamp(-180.0, 180.0),
            )
        };

        let span_lon_deg = corridor_bbox
            .or(req.bbox)
            .map(|[_, bw, _, be]| (be - bw).abs())
            .unwrap_or(total_span_lon);
        built_projection_span_lon = Some(span_lon_deg);
        let proj = LocalProjector::new_for_span(south, west, span_lon_deg);
        let (proj_north, proj_east) = proj.unproject(
            f64::from(side_cols) * tile_span_m,
            f64::from(side_rows) * tile_span_m,
        );
        let (north, east) = if let Some([_, _, cn, ce]) = corridor_bbox {
            (
                proj_north.max(cn).clamp(south + 1e-4, 85.0),
                proj_east.max(ce).clamp(west + 1e-4, 180.0),
            )
        } else if let Some([_bs, _bw, bn, be]) = req.bbox {
            (
                proj_north.min(bn).clamp(south + 1e-4, 85.0),
                proj_east.min(be).clamp(west + 1e-4, 180.0),
            )
        } else {
            (
                proj_north.clamp(south + 1e-4, 85.0),
                proj_east.clamp(west + 1e-4, 180.0),
            )
        };
        built_bbox = Some([south, west, north, east]);

        let span_deg = (north - south).abs().max((east - west).abs());
        let (mut raw_vectors, raw_landcover_polys): (TileVectors, Vec<LandcoverPolygon>) =
            if let Some(pbf_str) = req.pbf_path.as_deref().filter(|s| !s.trim().is_empty()) {
                let pbf_file = validate_pbf_path(pbf_str)?;
                let proj_copy = proj;
                emit_progress(
                    &state.progress_tx,
                    &id,
                    "osm",
                    1,
                    4,
                    &format!("Reading local .osm.pbf for {selection_name}..."),
                );
                match tokio::task::spawn_blocking(move || {
                    read_osm_pbf_bbox_full(&pbf_file, &proj_copy, south, west, north, east)
                })
                .await
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF worker panicked"))?
                {
                    Ok(ext) => {
                        if ext.vectors.roads.is_empty() && ext.vectors.buildings.is_empty() {
                            return Err(json_err(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                format!(
                                    "Local PBF '{}' contains 0 roads and 0 buildings for '{}'. It likely covers a different region — clear the PBF path or download the matching country extract.",
                                    pbf_str, selection_name
                                ),
                            ));
                        }
                        used_live_osm = true;
                        (ext.vectors, ext.landcover_polygons)
                    }
                    Err(e) => {
                        return Err(json_err(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            format!("Failed to read local .osm.pbf '{pbf_str}': {e}"),
                        ));
                    }
                }
            } else if span_deg > 0.35 || (is_corridor_build && tile_ids.len() > 1) {
                let mut merged = TileVectors::default();
                let mut merged_lc: Vec<LandcoverPolygon> = Vec::new();
                let mut seen_roads: HashSet<u64> = HashSet::new();
                let mut seen_buildings: HashSet<u64> = HashSet::new();
                let mut seen_rails: HashSet<u64> = HashSet::new();
                let mut seen_water: HashSet<u64> = HashSet::new();
                let mut seen_props: HashSet<u64> = HashSet::new();
                let mut seen_admin: HashSet<u64> = HashSet::new();
                let total_osm_tiles = tile_ids.len().max(1);
                for (idx, tid) in tile_ids.iter().enumerate() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
                    }
                    if idx > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }
                    let tx = tid
                        .get(1..6)
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0);
                    let ty = tid
                        .get(6..11)
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0);
                    let min_x = f64::from(tx) * tile_span_m;
                    let min_y = f64::from(ty) * tile_span_m;
                    let (ts, tw) = proj.unproject(min_x, min_y);
                    let (tn_raw, te_raw) = proj.unproject(min_x + tile_span_m, min_y + tile_span_m);
                    let ts = ts.clamp(-85.0, 85.0);
                    let tw = tw.clamp(-180.0, 180.0);
                    let tn = tn_raw.min(north).clamp(-85.0, 85.0);
                    let te = te_raw.min(east).clamp(-180.0, 180.0);
                    if tn <= ts || te <= tw {
                        continue;
                    }
                    emit_progress(
                        &state.progress_tx,
                        &id,
                        "osm",
                        idx + 1,
                        total_osm_tiles,
                        &format!("Fetching OSM tile {tid} for {selection_name}..."),
                    );
                    match fetch_osm_bbox_full(ts, tw, tn, te, &cache, &proj).await {
                        Ok(ext) => {
                            used_live_osm = true;
                            for r in ext.vectors.roads {
                                if seen_roads.insert(r.id) {
                                    merged.roads.push(r);
                                }
                            }
                            for b in ext.vectors.buildings {
                                if seen_buildings.insert(b.id) {
                                    merged.buildings.push(b);
                                }
                            }
                            for rail in ext.vectors.rails {
                                if seen_rails.insert(rail.id) {
                                    merged.rails.push(rail);
                                }
                            }
                            for w in ext.vectors.water {
                                if seen_water.insert(w.id) {
                                    merged.water.push(w);
                                }
                            }
                            for p in ext.vectors.props {
                                if seen_props.insert(p.id) {
                                    merged.props.push(p);
                                }
                            }
                            for ea in ext.vectors.economy_admin {
                                if seen_admin.insert(ea.id) {
                                    merged.economy_admin.push(ea);
                                }
                            }
                            merged_lc.extend(ext.landcover_polygons);
                        }
                        Err(e) => {
                            let msg = format!("Overpass tile {tid} failed: {e}");
                            emit_progress(
                                &state.progress_tx,
                                &id,
                                "osm",
                                idx + 1,
                                total_osm_tiles,
                                &msg,
                            );
                            failed_tiles.push(tid.clone());
                            if fallback_reason.is_none() {
                                fallback_reason = Some(msg);
                            }
                        }
                    }
                }
                if used_live_osm {
                    (merged, merged_lc)
                } else {
                    return Err(json_err(
                        StatusCode::BAD_GATEWAY,
                        format!(
                            "Live OpenStreetMap download failed ({}). Retry, select a local .osm.pbf, or enable Offline Demo Mode.",
                            fallback_reason.unwrap_or_else(|| "all endpoints unreachable".into())
                        ),
                    ));
                }
            } else {
                match fetch_osm_bbox_full(south, west, north, east, &cache, &proj).await {
                    Ok(ext) => {
                        used_live_osm = true;
                        (ext.vectors, ext.landcover_polygons)
                    }
                    Err(e) => {
                        return Err(json_err(
                            StatusCode::BAD_GATEWAY,
                            format!(
                                "Live OpenStreetMap download failed ({e}). Retry, select a local .osm.pbf, or enable Offline Demo Mode."
                            ),
                        ));
                    }
                }
            };
        used_osm_landcover = !raw_landcover_polys.is_empty();

        if req.preset == DataPreset::Fast {
            raw_vectors.roads.retain(|r| {
                matches!(
                    r.class.as_str(),
                    "motorway"
                        | "motorway_link"
                        | "trunk"
                        | "trunk_link"
                        | "primary"
                        | "primary_link"
                        | "secondary"
                        | "secondary_link"
                )
            });
        }

        let mut tile_dems: Vec<(String, i32, i32, Vec<f32>)> = Vec::with_capacity(tile_ids.len());
        let enable_copernicus = req.preset == DataPreset::Ultra;
        let total_dem_tiles = tile_ids.len().max(1);
        for (idx, tid) in tile_ids.iter().enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
            }
            emit_progress(
                &state.progress_tx,
                &id,
                "dem",
                idx + 1,
                total_dem_tiles,
                &format!("Sampling elevation tile {tid} ({dem_res}×{dem_res})..."),
            );
            let tx = tid
                .get(1..6)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let ty = tid
                .get(6..11)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let min_x = f64::from(tx) * tile_span_m;
            let min_y = f64::from(ty) * tile_span_m;
            let proj_copy = proj;
            let cache_clone = cache.clone();
            let report = tokio::task::spawn_blocking(move || {
                let cascade = ElevationCascade::new(vec![
                    Box::new(CopernicusGlo30Provider::new(
                        cache_clone.clone(),
                        enable_copernicus,
                    )),
                    Box::new(TerrariumHttpProvider::new(cache_clone, terrarium_zoom)),
                    Box::new(FlatZeroProvider),
                ]);
                sample_elevation_grid_with_projector_report(
                    &cascade,
                    &proj_copy,
                    min_x,
                    min_y,
                    dem_res,
                    dem_res,
                    tile_span_m,
                )
            })
            .await
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "DEM worker panicked"))?;
            if report.used_terrarium {
                used_live_terrarium = true;
            }
            if report.used_copernicus {
                used_live_copernicus = true;
            }
            tile_dems.push((tid.clone(), tx, ty, report.elevations));
        }

        let min_elev = tile_dems
            .iter()
            .flat_map(|(_, _, _, e)| e.iter().copied())
            .fold(f32::INFINITY, f32::min);
        let base_elev = if min_elev.is_finite() { min_elev } else { 0.0 };

        let mut built_inputs = Vec::with_capacity(tile_dems.len());
        let mut home_spawn_injected = false;
        let grid_w = dem_res as usize;
        let grid_h = dem_res as usize;
        for (tid, tx, ty, mut elev) in tile_dems {
            for v in &mut elev {
                *v -= base_elev;
            }
            for r in 0..(grid_h / 2) {
                let top = r * grid_w;
                let bot = (grid_h - 1 - r) * grid_w;
                for c in 0..grid_w {
                    elev.swap(top + c, bot + c);
                }
            }
            let min_x = f64::from(tx) * tile_span_m;
            let min_y = f64::from(ty) * tile_span_m;
            let max_x = min_x + tile_span_m;
            let max_y = min_y + tile_span_m;
            let mut tv = TileVectors::default();

            for road in &raw_vectors.roads {
                if road.points_xyz.len() < 2 {
                    continue;
                }
                let mut current_pts: Vec<[f64; 3]> = Vec::new();
                for win in road.points_xyz.windows(2) {
                    if let Some(((x0, y0), (x1, y1))) = clip_segment_to_box(
                        (win[0][0], win[0][2]),
                        (win[1][0], win[1][2]),
                        min_x,
                        max_x,
                        min_y,
                        max_y,
                    ) {
                        let lx0 = x0 - min_x;
                        let lz0 = tile_span_m - (y0 - min_y);
                        let lx1 = x1 - min_x;
                        let lz1 = tile_span_m - (y1 - min_y);
                        if current_pts.is_empty() {
                            let e0 =
                                sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, lx0, lz0);
                            current_pts.push([lx0, e0, lz0]);
                        } else {
                            let last = current_pts[current_pts.len() - 1];
                            if (last[0] - lx0).hypot(last[2] - lz0) > 1.0 {
                                let mut seg_road = road.clone();
                                seg_road.points_xyz = std::mem::take(&mut current_pts);
                                tv.roads.push(seg_road);
                                let e0 = sample_grid_elev(
                                    &elev,
                                    dem_res,
                                    dem_res,
                                    tile_span_m,
                                    lx0,
                                    lz0,
                                );
                                current_pts.push([lx0, e0, lz0]);
                            }
                        }
                        let e1 = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, lx1, lz1);
                        current_pts.push([lx1, e1, lz1]);
                    } else if current_pts.len() >= 2 {
                        let mut seg_road = road.clone();
                        seg_road.points_xyz = std::mem::take(&mut current_pts);
                        tv.roads.push(seg_road);
                    } else {
                        current_pts.clear();
                    }
                }
                if current_pts.len() >= 2 {
                    let mut seg_road = road.clone();
                    seg_road.points_xyz = current_pts;
                    tv.roads.push(seg_road);
                }
            }

            for b in &raw_vectors.buildings {
                if b.footprint_xy.is_empty() {
                    continue;
                }
                let n_pts = b.footprint_xy.len() as f64;
                let cx_w = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n_pts;
                let cy_w = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n_pts;
                let b_tx = (cx_w / tile_span_m).floor() as i32;
                let b_ty = (cy_w / tile_span_m).floor() as i32;
                if b_tx != tx || b_ty != ty {
                    continue;
                }
                let mut bf = b.clone();
                for pt in &mut bf.footprint_xy {
                    pt[0] -= min_x;
                    pt[1] = tile_span_m - (pt[1] - min_y);
                }
                let cx = bf.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n_pts;
                let cz = bf.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n_pts;
                bf.ground_y = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, cx, cz) as f32;
                tv.buildings.push(bf);
            }

            // Recompute heading from transformed local (x, z) coordinates after Z-reflection
            // (using the longest edge for closed polygons so non-axis-aligned paths & plazas keep accurate yaw).
            let recompute_local_heading = |pts: &[[f64; 2]]| -> f32 {
                if pts.len() < 2 {
                    return 0.0;
                }
                let closed = (pts[0][0] - pts[pts.len() - 1][0])
                    .hypot(pts[0][1] - pts[pts.len() - 1][1])
                    < 0.5;
                if closed || pts.len() >= 3 {
                    let mut best_l2 = 0.0;
                    let mut best_h = 0.0f32;
                    for w in pts.windows(2) {
                        let dx = w[1][0] - w[0][0];
                        let dz = w[1][1] - w[0][1];
                        let l2 = dx * dx + dz * dz;
                        if l2 > best_l2 {
                            best_l2 = l2;
                            best_h = dx.atan2(dz) as f32;
                        }
                    }
                    return best_h;
                }
                let dx = pts[pts.len() - 1][0] - pts[0][0];
                let dz = pts[pts.len() - 1][1] - pts[0][1];
                dx.atan2(dz) as f32
            };

            for prop in &raw_vectors.props {
                let is_area_prop = matches!(
                    prop.kind.as_str(),
                    "park" | "playground" | "pitch" | "plaza" | "parking" | "parking_lot"
                ) && prop.points_xy.len() >= 3;
                let is_line_prop = matches!(
                    prop.kind.as_str(),
                    "walkway"
                        | "footbridge"
                        | "walkway_tunnel"
                        | "driveway"
                        | "garden_hedge"
                        | "garden_fence"
                        | "street_sign"
                        | "highway_sign"
                ) && prop.points_xy.len() >= 2;

                if is_area_prop {
                    let clipped = clip_polygon_to_box(&prop.points_xy, min_x, max_x, min_y, max_y);
                    if clipped.len() < 3 || polygon_area_abs(&clipped) < 4.0 {
                        continue;
                    }
                    let mut pf = prop.clone();
                    pf.points_xy = clipped
                        .into_iter()
                        .map(|p| [p[0] - min_x, tile_span_m - (p[1] - min_y)])
                        .collect();
                    let n = pf.points_xy.len() as f64;
                    pf.x = pf.points_xy.iter().map(|p| p[0]).sum::<f64>() / n;
                    pf.z = pf.points_xy.iter().map(|p| p[1]).sum::<f64>() / n;
                    pf.y = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, pf.x, pf.z);
                    pf.heading_rad = recompute_local_heading(&pf.points_xy);
                    if tx != 0 || ty != 0 {
                        pf.id = mix_fragment_id(pf.id, tx, ty, 0);
                    }
                    tv.props.push(pf);
                } else if is_line_prop {
                    let mut current_pts: Vec<[f64; 2]> = Vec::new();
                    let mut frag_idx = 0u64;
                    for win in prop.points_xy.windows(2) {
                        if let Some(((x0, y0), (x1, y1))) = clip_segment_to_box(
                            (win[0][0], win[0][1]),
                            (win[1][0], win[1][1]),
                            min_x,
                            max_x,
                            min_y,
                            max_y,
                        ) {
                            let lx0 = x0 - min_x;
                            let lz0 = tile_span_m - (y0 - min_y);
                            let lx1 = x1 - min_x;
                            let lz1 = tile_span_m - (y1 - min_y);
                            if current_pts.is_empty() {
                                current_pts.push([lx0, lz0]);
                            } else if let Some(last) = current_pts.last()
                                && (last[0] - lx0).hypot(last[1] - lz0) > 1.0
                            {
                                if current_pts.len() >= 2 {
                                    let mut pf = prop.clone();
                                    pf.points_xy = std::mem::take(&mut current_pts);
                                    let n = pf.points_xy.len() as f64;
                                    pf.x = pf.points_xy.iter().map(|p| p[0]).sum::<f64>() / n;
                                    pf.z = pf.points_xy.iter().map(|p| p[1]).sum::<f64>() / n;
                                    pf.y = sample_grid_elev(
                                        &elev,
                                        dem_res,
                                        dem_res,
                                        tile_span_m,
                                        pf.x,
                                        pf.z,
                                    );
                                    pf.heading_rad = recompute_local_heading(&pf.points_xy);
                                    if frag_idx > 0 || tx != 0 || ty != 0 {
                                        pf.id = mix_fragment_id(pf.id, tx, ty, frag_idx);
                                    }
                                    tv.props.push(pf);
                                    frag_idx += 1;
                                } else {
                                    current_pts.clear();
                                }
                                current_pts.push([lx0, lz0]);
                            }
                            current_pts.push([lx1, lz1]);
                        } else if current_pts.len() >= 2 {
                            let mut pf = prop.clone();
                            pf.points_xy = std::mem::take(&mut current_pts);
                            let n = pf.points_xy.len() as f64;
                            pf.x = pf.points_xy.iter().map(|p| p[0]).sum::<f64>() / n;
                            pf.z = pf.points_xy.iter().map(|p| p[1]).sum::<f64>() / n;
                            pf.y =
                                sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, pf.x, pf.z);
                            pf.heading_rad = recompute_local_heading(&pf.points_xy);
                            if frag_idx > 0 || tx != 0 || ty != 0 {
                                pf.id = mix_fragment_id(pf.id, tx, ty, frag_idx);
                            }
                            tv.props.push(pf);
                            frag_idx += 1;
                        } else {
                            current_pts.clear();
                        }
                    }
                    if current_pts.len() >= 2 {
                        let mut pf = prop.clone();
                        pf.points_xy = current_pts;
                        let n = pf.points_xy.len() as f64;
                        pf.x = pf.points_xy.iter().map(|p| p[0]).sum::<f64>() / n;
                        pf.z = pf.points_xy.iter().map(|p| p[1]).sum::<f64>() / n;
                        pf.y = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, pf.x, pf.z);
                        pf.heading_rad = recompute_local_heading(&pf.points_xy);
                        if frag_idx > 0 || tx != 0 || ty != 0 {
                            pf.id = mix_fragment_id(pf.id, tx, ty, frag_idx);
                        }
                        tv.props.push(pf);
                    }
                } else {
                    let p_tx = (prop.x / tile_span_m).floor() as i32;
                    let p_ty = (prop.z / tile_span_m).floor() as i32;
                    if p_tx != tx || p_ty != ty {
                        continue;
                    }
                    let mut pf = prop.clone();
                    pf.x -= min_x;
                    pf.z = tile_span_m - (pf.z - min_y);
                    for pt in &mut pf.points_xy {
                        pt[0] -= min_x;
                        pt[1] = tile_span_m - (pt[1] - min_y);
                    }
                    pf.y = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, pf.x, pf.z);
                    tv.props.push(pf);
                }
            }

            // Inject exact user-pinned "Spawn Outside My Home" anchor into the containing tile!
            // Handle exact outer northern/eastern boundary pins cleanly without out-of-range index drops.
            if !home_spawn_injected
                && let (Some(slat), Some(slon)) = (req.spawn_lat, req.spawn_lon)
                && slat.is_finite()
                && slon.is_finite()
            {
                let (sx_w, sy_w) = proj.project(slat, slon);
                let max_world_x = f64::from(side_cols) * tile_span_m;
                let max_world_y = f64::from(side_rows) * tile_span_m;
                let adj_x = if (sx_w - max_world_x).abs() < 1e-3 {
                    max_world_x - 1e-3
                } else {
                    sx_w
                };
                let adj_y = if (sy_w - max_world_y).abs() < 1e-3 {
                    max_world_y - 1e-3
                } else {
                    sy_w
                };
                let s_tx = (adj_x / tile_span_m).floor() as i32;
                let s_ty = (adj_y / tile_span_m).floor() as i32;
                if s_tx == tx && s_ty == ty {
                    let lx = (adj_x - min_x).clamp(8.0, tile_span_m - 8.0);
                    let lz = (tile_span_m - (adj_y - min_y)).clamp(8.0, tile_span_m - 8.0);
                    let ly = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, lx, lz);
                    let label = req
                        .spawn_label
                        .as_deref()
                        .unwrap_or("My Home")
                        .trim()
                        .chars()
                        .take(40)
                        .collect::<String>();
                    tv.props.push(wf_ir::schema::PropFeature {
                        id: (5u64 << 60) | 1,
                        kind: "user_home_spawn".to_string(),
                        x: lx,
                        y: ly,
                        z: lz,
                        heading_rad: 0.0,
                        subkind: if label.is_empty() {
                            "My Home".to_string()
                        } else {
                            label
                        },
                        points_xy: Vec::new(),
                        z_layer: 0,
                    });
                    home_spawn_injected = true;
                }
            }

            for ea in &raw_vectors.economy_admin {
                let e_tx = (ea.x / tile_span_m).floor() as i32;
                let e_ty = (ea.y / tile_span_m).floor() as i32;
                if e_tx != tx || e_ty != ty {
                    continue;
                }
                let mut e = ea.clone();
                e.x -= min_x;
                e.y = tile_span_m - (e.y - min_y);
                tv.economy_admin.push(e);
            }

            for rail in &raw_vectors.rails {
                if rail.points_xyz.len() < 2 {
                    continue;
                }
                let mut current_pts: Vec<[f64; 3]> = Vec::new();
                for win in rail.points_xyz.windows(2) {
                    if let Some(((x0, y0), (x1, y1))) = clip_segment_to_box(
                        (win[0][0], win[0][2]),
                        (win[1][0], win[1][2]),
                        min_x,
                        max_x,
                        min_y,
                        max_y,
                    ) {
                        let lx0 = x0 - min_x;
                        let lz0 = tile_span_m - (y0 - min_y);
                        let lx1 = x1 - min_x;
                        let lz1 = tile_span_m - (y1 - min_y);
                        if current_pts.is_empty() {
                            let e0 =
                                sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, lx0, lz0);
                            current_pts.push([lx0, e0, lz0]);
                        } else {
                            let last = current_pts[current_pts.len() - 1];
                            if (last[0] - lx0).hypot(last[2] - lz0) > 1.0 {
                                let mut seg_rail = rail.clone();
                                seg_rail.points_xyz = std::mem::take(&mut current_pts);
                                tv.rails.push(seg_rail);
                                let e0 = sample_grid_elev(
                                    &elev,
                                    dem_res,
                                    dem_res,
                                    tile_span_m,
                                    lx0,
                                    lz0,
                                );
                                current_pts.push([lx0, e0, lz0]);
                            }
                        }
                        let e1 = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, lx1, lz1);
                        current_pts.push([lx1, e1, lz1]);
                    } else if current_pts.len() >= 2 {
                        let mut seg_rail = rail.clone();
                        seg_rail.points_xyz = std::mem::take(&mut current_pts);
                        tv.rails.push(seg_rail);
                    } else {
                        current_pts.clear();
                    }
                }
                if current_pts.len() >= 2 {
                    let mut seg_rail = rail.clone();
                    seg_rail.points_xyz = current_pts;
                    tv.rails.push(seg_rail);
                }
            }

            for w in &raw_vectors.water {
                if w.points_xy.is_empty() {
                    continue;
                }
                if w.is_polygon {
                    let w_min_x = w
                        .points_xy
                        .iter()
                        .map(|p| p[0])
                        .fold(f64::INFINITY, f64::min);
                    let w_max_x = w
                        .points_xy
                        .iter()
                        .map(|p| p[0])
                        .fold(f64::NEG_INFINITY, f64::max);
                    let w_min_y = w
                        .points_xy
                        .iter()
                        .map(|p| p[1])
                        .fold(f64::INFINITY, f64::min);
                    let w_max_y = w
                        .points_xy
                        .iter()
                        .map(|p| p[1])
                        .fold(f64::NEG_INFINITY, f64::max);
                    if w_max_x < min_x || w_min_x > max_x || w_max_y < min_y || w_min_y > max_y {
                        continue;
                    }
                    let mut wf = w.clone();
                    for pt in &mut wf.points_xy {
                        pt[0] = (pt[0] - min_x).clamp(0.0, tile_span_m);
                        pt[1] = (tile_span_m - (pt[1] - min_y)).clamp(0.0, tile_span_m);
                    }
                    tv.water.push(wf);
                } else {
                    let mut current_pts: Vec<[f64; 2]> = Vec::new();
                    for win in w.points_xy.windows(2) {
                        if let Some(((x0, y0), (x1, y1))) = clip_segment_to_box(
                            (win[0][0], win[0][1]),
                            (win[1][0], win[1][1]),
                            min_x,
                            max_x,
                            min_y,
                            max_y,
                        ) {
                            let lx0 = x0 - min_x;
                            let lz0 = tile_span_m - (y0 - min_y);
                            let lx1 = x1 - min_x;
                            let lz1 = tile_span_m - (y1 - min_y);
                            if current_pts.is_empty() {
                                current_pts.push([lx0, lz0]);
                            } else {
                                let last = current_pts[current_pts.len() - 1];
                                if (last[0] - lx0).hypot(last[1] - lz0) > 1.0 {
                                    let mut seg_w = w.clone();
                                    seg_w.points_xy = std::mem::take(&mut current_pts);
                                    tv.water.push(seg_w);
                                    current_pts.push([lx0, lz0]);
                                }
                            }
                            current_pts.push([lx1, lz1]);
                        } else if current_pts.len() >= 2 {
                            let mut seg_w = w.clone();
                            seg_w.points_xy = std::mem::take(&mut current_pts);
                            tv.water.push(seg_w);
                        } else {
                            current_pts.clear();
                        }
                    }
                    if current_pts.len() >= 2 {
                        let mut seg_w = w.clone();
                        seg_w.points_xy = current_pts;
                        tv.water.push(seg_w);
                    }
                }
            }

            let mut local_lc_polys: Vec<LandcoverPolygon> = Vec::new();
            for lp in &raw_landcover_polys {
                if lp.points_xy.len() < 3 {
                    continue;
                }
                let p_min_x = lp
                    .points_xy
                    .iter()
                    .map(|p| p[0])
                    .fold(f64::INFINITY, f64::min);
                let p_max_x = lp
                    .points_xy
                    .iter()
                    .map(|p| p[0])
                    .fold(f64::NEG_INFINITY, f64::max);
                let p_min_y = lp
                    .points_xy
                    .iter()
                    .map(|p| p[1])
                    .fold(f64::INFINITY, f64::min);
                let p_max_y = lp
                    .points_xy
                    .iter()
                    .map(|p| p[1])
                    .fold(f64::NEG_INFINITY, f64::max);
                if p_max_x < min_x || p_min_x > max_x || p_max_y < min_y || p_min_y > max_y {
                    continue;
                }
                let pts = lp
                    .points_xy
                    .iter()
                    .map(|p| [p[0] - min_x, tile_span_m - (p[1] - min_y)])
                    .collect();
                local_lc_polys.push(LandcoverPolygon {
                    code: lp.code,
                    points_xy: pts,
                });
            }

            let landcover = rasterize_landcover_with_polygons(
                &tv,
                &local_lc_polys,
                &elev,
                dem_res,
                dem_res,
                tile_span_m,
            );
            let rasters = TileRasters {
                width: dem_res,
                height: dem_res,
                elevation_m: elev,
                landcover,
                canopy_m: vec![6; grid_w * grid_h],
                environment_rgba: vec![128; grid_w * grid_h * 4],
            };
            built_inputs.push(TileInput {
                tile_id: tid,
                rasters,
                vectors: tv,
            });
        }
        if req.spawn_lat.is_some() && req.spawn_lon.is_some() && !home_spawn_injected {
            return Err(json_err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Pinned home spawn coordinates fall outside the generated tile area. Clear the pin or increase the sector budget.",
            ));
        }
        built_inputs
    };

    let used_live_dem = used_live_terrarium || used_live_copernicus;
    let attribution = AttributionCollector::for_actual_sources_detailed(
        used_live_osm,
        used_live_terrarium,
        used_live_copernicus,
        used_osm_landcover,
        req.include_non_commercial,
    )
    .entries();
    let has_non_commercial = attribution.iter().any(|a| a.non_commercial);
    let partial_coverage_warning = if !failed_tiles.is_empty() {
        Some(format!(
            "Partial OSM coverage: {} of {} tile(s) failed to download ({}).",
            failed_tiles.len(),
            tile_ids.len(),
            failed_tiles.join(", ")
        ))
    } else if !req.offline_demo && !used_live_dem {
        Some(
            "Terrarium elevation service was unreachable; terrain fell back to flat zero elevation."
                .to_string(),
        )
    } else {
        None
    };

    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: req.origin_lat,
        origin_lon: req.origin_lon,
        origin_sw_lat: built_bbox.map(|b| b[0]),
        origin_sw_lon: built_bbox.map(|b| b[1]),
        projection_span_lon_deg: built_projection_span_lon,
        scale: req.scale,
        preset: req.preset,
        tile_size_m: 4000.0,
        tiles: tile_ids.clone(),
        attribution: attribution.clone(),
    };

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
    }

    emit_progress(
        &state.progress_tx,
        &id,
        "compile",
        3,
        4,
        "Compiling World IR (smoothing, junctions, buildings)...",
    );
    let ir_root_compile = ir_root.clone();
    let manifest_compile = manifest.clone();
    let cancel_for_compile = cancel_flag.clone();
    let tiles_root_prune = tiles_root.clone();
    let tile_ids_prune = tile_ids.clone();
    let proj_dir_meta = state.workspace_root.join("projects").join(&id);
    let id_meta = id.clone();
    let selection_name_meta = selection_name.clone();
    let spawn_lat_meta = req.spawn_lat.filter(|v| v.is_finite());
    let spawn_lon_meta = req.spawn_lon.filter(|v| v.is_finite());
    let spawn_label_meta = req.spawn_label.clone();
    let route_waypoints_meta = req.route_waypoints.clone();
    let max_tiles_meta = max_tiles;
    let compile_summary = tokio::task::spawn_blocking(move || {
        // Hold build_guard inside the blocking worker so client disconnect cannot release lock early
        let _guard = build_guard;
        let summary = compile_tiles_parallel_cancellable(
            &ir_root_compile,
            &manifest_compile,
            inputs,
            Some(&cancel_for_compile),
        )?;
        if cancel_for_compile.load(Ordering::Relaxed) {
            anyhow::bail!("Build cancelled by user");
        }
        // Persist lightweight project metadata sidecar for GET /api/projects (including home pin & route corridor!)
        let _ = std::fs::write(
            proj_dir_meta.join("project.json"),
            serde_json::json!({
                "id": id_meta,
                "selection_name": selection_name_meta,
                "bbox": built_bbox,
                "road_count": summary.total_roads,
                "building_count": summary.total_buildings,
                "spawn_lat": spawn_lat_meta,
                "spawn_lon": spawn_lon_meta,
                "spawn_label": spawn_label_meta,
                "route_waypoints": route_waypoints_meta,
                "max_tiles": max_tiles_meta,
            })
            .to_string(),
        );
        // Prune stale tiles only AFTER compilation succeeds cleanly
        if tiles_root_prune.exists()
            && let Ok(entries) = std::fs::read_dir(&tiles_root_prune)
        {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && !tile_ids_prune.iter().any(|t| t == name)
                {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok::<_, anyhow::Error>(summary)
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Compile worker panicked"))?
    .map_err(|e| {
        if cancel_flag.load(Ordering::Relaxed) {
            json_err(StatusCode::CONFLICT, "Build cancelled by user")
        } else {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Compile failed: {e}"),
            )
        }
    })?;

    // Return POST-COMPILE road/building counts so UI telemetry matches compiled reality
    let road_count = compile_summary.total_roads;
    let building_count = compile_summary.total_buildings;

    emit_progress(
        &state.progress_tx,
        &id,
        "done",
        4,
        4,
        &format!("Build complete for {id}"),
    );
    Ok(Json(BuildProjectResponse {
        project_id: id,
        tiles: tile_ids,
        total_estimated_tiles,
        selection_name,
        road_count,
        building_count,
        used_live_osm,
        used_live_dem,
        fallback_reason,
        failed_tiles,
        partial_coverage_warning,
        attribution,
        has_non_commercial,
        dem_resolution: if req.offline_demo {
            match req.preset {
                DataPreset::Fast => 12,
                DataPreset::Balanced => 16,
                DataPreset::Ultra => 24,
            }
        } else {
            dem_res
        },
        built_bbox,
    }))
}

fn mix_fragment_id(base_id: u64, tx: i32, ty: i32, frag_idx: u64) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for word in [base_id, tx as i64 as u64, ty as i64 as u64, frag_idx] {
        h ^= word;
        h = h.wrapping_mul(0x100000001b3u64);
    }
    h
}

/// Sutherland-Hodgman polygon clipping against an axis-aligned tile rectangle `[min_x, max_x] x [min_y, max_y]`.
fn clip_polygon_to_box(
    pts: &[[f64; 2]],
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return Vec::new();
    }
    let mut poly: Vec<[f64; 2]> = pts.to_vec();
    if poly.len() >= 2
        && (poly[0][0] - poly[poly.len() - 1][0]).hypot(poly[0][1] - poly[poly.len() - 1][1]) < 1e-6
    {
        poly.pop();
    }
    for edge in 0..4 {
        if poly.is_empty() {
            return Vec::new();
        }
        let inside = |p: [f64; 2]| -> bool {
            match edge {
                0 => p[0] >= min_x,
                1 => p[0] <= max_x,
                2 => p[1] >= min_y,
                _ => p[1] <= max_y,
            }
        };
        let intersect = |a: [f64; 2], b: [f64; 2]| -> [f64; 2] {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            match edge {
                0 => {
                    let t = if dx.abs() > 1e-12 {
                        (min_x - a[0]) / dx
                    } else {
                        0.0
                    };
                    [min_x, a[1] + t.clamp(0.0, 1.0) * dy]
                }
                1 => {
                    let t = if dx.abs() > 1e-12 {
                        (max_x - a[0]) / dx
                    } else {
                        0.0
                    };
                    [max_x, a[1] + t.clamp(0.0, 1.0) * dy]
                }
                2 => {
                    let t = if dy.abs() > 1e-12 {
                        (min_y - a[1]) / dy
                    } else {
                        0.0
                    };
                    [a[0] + t.clamp(0.0, 1.0) * dx, min_y]
                }
                _ => {
                    let t = if dy.abs() > 1e-12 {
                        (max_y - a[1]) / dy
                    } else {
                        0.0
                    };
                    [a[0] + t.clamp(0.0, 1.0) * dx, max_y]
                }
            }
        };
        let mut out = Vec::with_capacity(poly.len() + 2);
        let mut prev = poly[poly.len() - 1];
        let mut prev_in = inside(prev);
        for &curr in &poly {
            let curr_in = inside(curr);
            if curr_in {
                if !prev_in {
                    out.push(intersect(prev, curr));
                }
                out.push(curr);
            } else if prev_in {
                out.push(intersect(prev, curr));
            }
            prev = curr;
            prev_in = curr_in;
        }
        // Deduplicate near-identical consecutive clipped vertices
        let mut dedup: Vec<[f64; 2]> = Vec::with_capacity(out.len());
        for p in out {
            if dedup
                .last()
                .map(|last| (last[0] - p[0]).hypot(last[1] - p[1]) > 1e-4)
                .unwrap_or(true)
            {
                dedup.push(p);
            }
        }
        if dedup.len() >= 2
            && (dedup[0][0] - dedup[dedup.len() - 1][0])
                .hypot(dedup[0][1] - dedup[dedup.len() - 1][1])
                < 1e-4
        {
            dedup.pop();
        }
        poly = dedup;
    }
    poly
}

fn polygon_area_abs(pts: &[[f64; 2]]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum.abs()
}

fn clip_segment_to_box(
    p0: (f64, f64),
    p1: (f64, f64),
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
) -> Option<((f64, f64), (f64, f64))> {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    for (p, q) in [
        (-dx, p0.0 - min_x),
        (dx, max_x - p0.0),
        (-dy, p0.1 - min_y),
        (dy, max_y - p0.1),
    ] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    Some((
        (p0.0 + t0 * dx, p0.1 + t0 * dy),
        (p0.0 + t1 * dx, p0.1 + t1 * dy),
    ))
}

fn sample_grid_elev(elev: &[f32], w: u32, h: u32, tile_size_m: f64, x: f64, z: f64) -> f64 {
    let wu = w as usize;
    let hu = h as usize;
    if elev.is_empty() || wu == 0 || hu == 0 || tile_size_m <= 0.0 {
        return 0.0;
    }
    let fx = ((x / tile_size_m) * (wu.saturating_sub(1) as f64)).clamp(0.0, (wu - 1) as f64);
    let fz = ((z / tile_size_m) * (hu.saturating_sub(1) as f64)).clamp(0.0, (hu - 1) as f64);
    let x0 = fx.floor() as usize;
    let z0 = fz.floor() as usize;
    let x1 = (x0 + 1).min(wu - 1);
    let z1 = (z0 + 1).min(hu - 1);
    let tx = fx - x0 as f64;
    let tz = fz - z0 as f64;
    let e00 = f64::from(elev[z0 * wu + x0]);
    let e10 = f64::from(elev[z0 * wu + x1]);
    let e01 = f64::from(elev[z1 * wu + x0]);
    let e11 = f64::from(elev[z1 * wu + x1]);
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    top + (bot - top) * tz
}

fn build_demo_tile_data(grid_size: u32, scale_divisor: f64) -> (TileRasters, TileVectors) {
    let w = grid_size.max(4);
    let h = grid_size.max(4);
    let div = scale_divisor.max(1.0);
    let mut elevation_m = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            elevation_m.push((x as f32 * 0.8) + (y as f32 * 0.4));
        }
    }
    let rasters = TileRasters {
        width: w,
        height: h,
        elevation_m,
        landcover: vec![1; (w * h) as usize],
        canopy_m: vec![8; (w * h) as usize],
        environment_rgba: vec![128; (w * h * 4) as usize],
    };
    let mut buildings = Vec::new();
    for i in 0..8 {
        let bx = (300.0 + (i as f64) * 180.0) * div;
        let by = (450.0 + ((i % 2) as f64) * 140.0) * div;
        let bw = 45.0 * div;
        let bd = 35.0 * div;
        buildings.push(BuildingFeature {
            id: (i + 100) as u64,
            height_m: 10.0 + (i as f32) * 2.5,
            min_height_m: 0.0,
            ground_y: 0.0,
            floors: 3 + (i as u16 % 4),
            roof_shape: if i % 2 == 0 { "gabled" } else { "flat" }.to_string(),
            roof_color: "#8b4513".to_string(),
            material: "brick".to_string(),
            use_kind: "residential".to_string(),
            landmark: i == 0,
            footprint_xy: vec![[bx, by], [bx + bw, by], [bx + bw, by + bd], [bx, by + bd]],
            ..Default::default()
        });
    }
    let vectors = TileVectors {
        roads: vec![
            RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 9.0,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![
                    [100.0 * div, 5.0, 200.0 * div],
                    [1800.0 * div, 12.0, 200.0 * div],
                    [3600.0 * div, 15.0, 200.0 * div],
                ],
                ..Default::default()
            },
            RoadFeature {
                id: 2,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 70,
                z_layer: 1,
                oneway: false,
                points_xyz: vec![
                    [1800.0 * div, 12.0, 50.0 * div],
                    [1800.0 * div, 12.0, 200.0 * div],
                    [1800.0 * div, 14.0, 2400.0 * div],
                ],
                ..Default::default()
            },
        ],
        buildings,
        ..Default::default()
    };
    (rasters, vectors)
}

async fn export_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ExportRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id)
        || !is_safe_segment(&req.plugin_id)
        || !is_safe_segment(&req.tile_id)
        || !is_safe_segment(&req.dlc_mode)
        || !is_safe_segment(&req.perf_tier)
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Invalid export parameters",
        ));
    }
    let plugin = state.registry.get(&req.plugin_id).cloned().ok_or_else(|| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("Unknown exporter plugin: {}", req.plugin_id),
        )
    })?;
    let game_target = parse_game_target(&req.game_target)?;
    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    if !ir_root.join("manifest.json").is_file() {
        return Err(json_err(
            StatusCode::CONFLICT,
            format!("No compiled world found for '{id}'. Click Build World before exporting."),
        ));
    }
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");

    if plugin.executable == "builtin" {
        let id_owned = id.clone();
        let tile_id = req.tile_id.clone();
        match plugin.id.as_str() {
            "beamng" => {
                let out_zip = export_dir.join(format!("{id}_beamng.zip"));
                let out_clone = out_zip.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    export_beamng_zip(&ir_root, &out_clone, &id_owned)
                })
                .await
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "BeamNG worker panicked"))?
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            "fs25" => {
                let out_zip = export_dir.join(format!("{id}_fs25.zip"));
                let out_clone = out_zip.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    export_fs25_zip(&ir_root, &out_clone, &id_owned)
                })
                .await
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "FS25 worker panicked"))?
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            "minecraft" => {
                let scale = req.minecraft_scale.unwrap_or(4);
                if !matches!(scale, 1 | 2 | 4 | 8) {
                    return Err(json_err(
                        StatusCode::BAD_REQUEST,
                        format!("Invalid minecraft_scale {scale}; expected one of 1, 2, 4, or 8"),
                    ));
                }
                let out_zip = export_dir.join(format!("{id}_minecraft.zip"));
                let out_clone = out_zip.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    export_minecraft_zip_with_scale(&ir_root, &out_clone, &id_owned, scale)
                })
                .await
                .map_err(|_| {
                    json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Minecraft worker panicked",
                    )
                })?
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                let clamped = summary.effective_meters_per_block
                    > f64::from(summary.requested_meters_per_block) + 0.05;
                let msg = if clamped {
                    format!(
                        "Exported {} (clamped to {:.2} m/block from requested {} m/block due to 4×4 region cap)",
                        out_zip.display(),
                        summary.effective_meters_per_block,
                        summary.requested_meters_per_block
                    )
                } else {
                    format!("Exported {}", out_zip.display())
                };
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: msg,
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            _ => {
                if tile_id == "__all__" {
                    let out_glb = export_dir.join(format!("{id}_world.glb"));
                    let out_clone = out_glb.clone();
                    tokio::task::spawn_blocking(move || {
                        let (glb, attribution) = export_stitched_world_glb_bytes(
                            &ir_root,
                            GlbExportOptions {
                                lod: LodLevel::Lod0,
                            },
                        )?;
                        if let Some(parent) = out_clone.parent() {
                            std::fs::create_dir_all(parent)?;
                            std::fs::write(parent.join("ATTRIBUTION.txt"), attribution)?;
                        }
                        std::fs::write(&out_clone, glb)?;
                        Ok::<(), anyhow::Error>(())
                    })
                    .await
                    .map_err(|_| {
                        json_err(StatusCode::INTERNAL_SERVER_ERROR, "glTF worker panicked")
                    })?
                    .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                    return Ok(Json(PluginEvent {
                        status: "ok".to_string(),
                        message: format!("Exported {}", out_glb.display()),
                        data: Some(serde_json::json!({ "path": out_glb })),
                    }));
                }
                let out_glb = export_dir.join(format!("{}.glb", req.tile_id));
                let out_clone = out_glb.clone();
                let tile_clone = tile_id.clone();
                tokio::task::spawn_blocking(move || {
                    export_tile_glb(
                        &ir_root,
                        &tile_clone,
                        &out_clone,
                        GlbExportOptions {
                            lod: LodLevel::Lod0,
                        },
                    )
                })
                .await
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "glTF worker panicked"))?
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("exported {}", req.tile_id),
                    data: Some(serde_json::json!({ "path": out_glb })),
                }));
            }
        }
    }

    let ir_str = ir_root.to_string_lossy().to_string();
    let out_str = export_dir.to_string_lossy().to_string();
    let id_clone = id.clone();
    let dlc_clone = req.dlc_mode.clone();
    let perf_clone = req.perf_tier.clone();
    let budget_str = req.building_budget.map(|b| b.clamp(50, 10_000).to_string());
    let plugin_export = plugin.clone();
    let ev = tokio::task::spawn_blocking(move || {
        let mut args: Vec<&str> = vec![
            "--ir",
            &ir_str,
            "--out",
            &out_str,
            "--name",
            &id_clone,
            "--dlc-mode",
            &dlc_clone,
            "--perf",
            &perf_clone,
            "--game",
            game_target,
        ];
        if let Some(ref b) = budget_str {
            args.push("--building-budget");
            args.push(b);
        }
        let ev = run_plugin_command(&plugin_export, "export", &args)?;
        Ok::<(PluginEvent, String, String), anyhow::Error>((ev, out_str, id_clone))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Plugin export panicked"))?
    .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))?;

    let (mut export_ev, out_str, id_clone) = ev;
    let verify_ev = tokio::task::spawn_blocking(move || {
        run_plugin_command(
            &plugin,
            "verify",
            &[
                "--out",
                &out_str,
                "--name",
                &id_clone,
                "--game",
                game_target,
            ],
        )
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Plugin verify panicked"))?
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Verify failed: {e}"),
        )
    })?;

    if let Some(verify_validation) = verify_ev
        .data
        .as_ref()
        .and_then(|d| d.get("Validation").cloned())
    {
        if let Some(obj) = export_ev.data.as_mut().and_then(|d| d.as_object_mut()) {
            obj.insert("Validation".to_string(), verify_validation);
        } else {
            export_ev.data = Some(serde_json::json!({ "Validation": verify_validation }));
        }
    }
    Ok(Json(export_ev))
}

async fn get_project_validation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let meta_path = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export")
        .join(format!("{id}_{game}.scs.meta.json"));
    if !meta_path.is_file() {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            format!(
                "No exported {} receipt found for '{id}'",
                game.to_uppercase()
            ),
        ));
    }
    let text = std::fs::read_to_string(&meta_path)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    let val: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    let cert = val
        .get("certification_status")
        .and_then(|v| v.as_str())
        .unwrap_or("unverified_runtime");
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!(
            "Validation status for {id} ({}): {cert}",
            game.to_uppercase()
        ),
        data: Some(val),
    }))
}

async fn verify_ets2_game_log(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<VerifyLogRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not installed"))?;
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    const MAX_LOG_BYTES: u64 = 16 * 1024 * 1024;
    let normalized_log_kind = match req.log_kind.as_deref().map(str::trim) {
        Some(k) if k.eq_ignore_ascii_case("editor") => "editor",
        Some(k) if k.is_empty() || k.eq_ignore_ascii_case("game") => "game",
        None => "game",
        Some(other) => {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Unsupported log_kind '{other}'; expected 'game' or 'editor'"),
            ));
        }
    };
    let log_path = if let Some(custom) = req
        .log_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if is_unc_or_device_path(custom) {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                "UNC/device paths are not permitted for log inspection",
            ));
        }
        let canon = std::fs::canonicalize(custom).map_err(|_| {
            json_err(
                StatusCode::NOT_FOUND,
                format!("Game log not found at {custom}"),
            )
        })?;
        let fname = canon
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !(fname.ends_with(".log.txt") || fname.ends_with(".log") || fname.ends_with(".txt")) {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                "Only .log or .txt ETS2/ATS log files may be verified",
            ));
        }
        canon
    } else {
        let docs = resolve_documents_dir()?;
        let game_folder = if game == "ats" {
            "American Truck Simulator"
        } else {
            "Euro Truck Simulator 2"
        };
        let log_file = if normalized_log_kind == "editor" {
            "editor.log.txt"
        } else {
            "game.log.txt"
        };
        docs.join(game_folder).join(log_file)
    };
    let meta = std::fs::metadata(&log_path).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("Game log not found at {}", log_path.display()),
        )
    })?;
    if !meta.is_file() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Log path must reference a regular file",
        ));
    }
    if meta.len() > MAX_LOG_BYTES {
        return Err(json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("Game log exceeds 16 MiB limit ({} bytes)", meta.len()),
        ));
    }
    let out_str = export_dir.to_string_lossy().to_string();
    let log_str = log_path.to_string_lossy().to_string();
    let id_clone = id.clone();
    let drive_ok = req.drive_delivery_verified;
    let save_ok = req.save_reload_verified;
    let ev = tokio::task::spawn_blocking(move || {
        let mut args: Vec<&str> = vec![
            "--log", &log_str, "--out", &out_str, "--name", &id_clone, "--game", game,
        ];
        if drive_ok {
            args.push("--drive-delivery-verified");
        }
        if save_ok {
            args.push("--save-reload-verified");
        }
        run_plugin_command_structured(&plugin, "verify-log", &args)
    })
    .await
    .map_err(|_| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Log verify worker panicked",
        )
    })?
    .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))?;
    Ok(Json(ev))
}

async fn open_export_folder(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<PluginEvent>, StatusCode> {
    if !is_safe_segment(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let projects_root = state.workspace_root.join("projects");
    std::fs::create_dir_all(&projects_root).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let export_dir = projects_root.join(&id).join("export");
    std::fs::create_dir_all(&export_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let canon_root =
        std::fs::canonicalize(&projects_root).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let canon_export =
        std::fs::canonicalize(&export_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !canon_export.starts_with(&canon_root) {
        return Err(StatusCode::BAD_REQUEST);
    }

    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer.exe")
        .arg(&canon_export)
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg(&canon_export)
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open")
        .arg(&canon_export)
        .spawn();

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Opened {}", canon_export.display()),
        data: None,
    }))
}

fn compute_file_sha256(path: &std::path::Path) -> Result<String, (StatusCode, Json<PluginEvent>)> {
    let file = std::fs::File::open(path).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to open {}: {e}", path.display()),
        )
    })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to read {}: {e}", path.display()),
            )
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn verify_scs_artifact_for_game(
    export_dir: &std::path::Path,
    id: &str,
    game: &str,
    expected_dlc_mode: Option<&str>,
    expected_perf_tier: Option<&str>,
    expected_building_budget: Option<u32>,
) -> Result<(PathBuf, String), (StatusCode, Json<PluginEvent>)> {
    let scs_path = export_dir.join(format!("{id}_{game}.scs"));
    if !scs_path.is_file() {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            format!(
                "No {} archive found for '{}'. Export for {} first.",
                game.to_uppercase(),
                id,
                game.to_uppercase()
            ),
        ));
    }

    let meta_path = export_dir.join(format!("{id}_{game}.scs.meta.json"));
    if !meta_path.is_file() {
        return Err(json_err(
            StatusCode::CONFLICT,
            format!(
                "Missing integrity receipt '{}' for {}. Re-export before installing.",
                meta_path.display(),
                game.to_uppercase()
            ),
        ));
    }
    let meta_text = std::fs::read_to_string(&meta_path).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Unreadable integrity receipt: {e}"),
        )
    })?;
    let val: serde_json::Value = serde_json::from_str(&meta_text).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Corrupt integrity receipt JSON: {e}"),
        )
    })?;

    let meta_game = val
        .get("game_target")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !meta_game.eq_ignore_ascii_case(game) {
        return Err(json_err(
            StatusCode::CONFLICT,
            format!(
                "Archive receipt targets '{}', refusing to install into '{}'.",
                meta_game, game
            ),
        ));
    }
    let meta_project = val.get("project_id").and_then(|v| v.as_str()).unwrap_or("");
    if meta_project != id {
        return Err(json_err(
            StatusCode::CONFLICT,
            format!(
                "Archive receipt belongs to project '{}', expected '{}'.",
                meta_project, id
            ),
        ));
    }
    if let Some(req_dlc) = expected_dlc_mode.filter(|s| !s.is_empty()) {
        let meta_dlc = val.get("dlc_mode").and_then(|v| v.as_str()).unwrap_or("");
        if !meta_dlc.eq_ignore_ascii_case(req_dlc) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Exported archive used DLC mode '{}' instead of '{}'. Re-export with current settings first.",
                    meta_dlc, req_dlc
                ),
            ));
        }
    }
    if let Some(req_perf) = expected_perf_tier.filter(|s| !s.is_empty()) {
        let meta_perf = val.get("perf_tier").and_then(|v| v.as_str()).unwrap_or("");
        if !meta_perf.eq_ignore_ascii_case(req_perf) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Exported archive used performance tier '{}' instead of '{}'. Re-export with current settings first.",
                    meta_perf, req_perf
                ),
            ));
        }
    }
    if let Some(req_budget) = expected_building_budget {
        let meta_budget = val.get("building_budget_per_tile").and_then(|v| v.as_u64());
        if meta_budget != Some(u64::from(req_budget)) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Exported archive used building budget {:?}/tile instead of {}/tile. Re-export with current settings first.",
                    meta_budget, req_budget
                ),
            ));
        }
    }

    let expected_sha = val
        .get("sha256")
        .and_then(|v| v.as_str())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| {
            json_err(
                StatusCode::CONFLICT,
                "Integrity receipt is missing a valid SHA-256 checksum. Re-export before installing.",
            )
        })?
        .to_ascii_lowercase();

    // Streaming header + SHA-256 check (never loads full multi-GB .scs into RAM)
    let file = std::fs::File::open(&scs_path).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Failed to read archive for verification: {e}"),
        )
    })?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < 22 {
        return Err(json_err(
            StatusCode::CONFLICT,
            "Archive is truncated or not a valid ZIP/.scs package. Re-export before installing.",
        ));
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Failed to read archive header: {e}"),
        )
    })?;
    if &magic != b"PK\x03\x04" {
        return Err(json_err(
            StatusCode::CONFLICT,
            "Archive is truncated or not a valid ZIP/.scs package. Re-export before installing.",
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(magic);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            json_err(
                StatusCode::CONFLICT,
                format!("Failed to stream archive for verification: {e}"),
            )
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha {
        return Err(json_err(
            StatusCode::CONFLICT,
            format!(
                "Archive SHA-256 checksum mismatch (expected {}, got {}). Refusing to install corrupted archive.",
                &expected_sha[..12],
                &actual_sha[..12]
            ),
        ));
    }

    Ok((scs_path, actual_sha))
}

fn resolve_documents_dir_opt(
    override_dir: Option<&std::path::Path>,
) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    if let Some(dir) = override_dir {
        return Ok(dir.to_path_buf());
    }
    resolve_documents_dir()
}

fn resolve_documents_dir() -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    if let Some(override_dir) = std::env::var_os("WORLDFORGE_DOCUMENTS_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        return Ok(override_dir);
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let user_profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
        // Only bypass the Windows Shell Folders Registry when USERPROFILE has been explicitly
        // sandboxed inside a temporary directory (e.g., isolated automated QA harnesses) so real
        // domain home drives and OneDrive-redirected Documents folders are always respected.
        // Canonicalize both paths so Windows 8.3 short names (e.g. ZHENLI~1 vs Zhen Li) always match!
        if let Some(ref up) = user_profile {
            let up_canon = std::fs::canonicalize(up).unwrap_or_else(|_| up.clone());
            let up_norm = up_canon.to_string_lossy().to_ascii_lowercase();
            let mut temp_roots = vec![std::env::temp_dir()];
            for k in ["TEMP", "TMP"] {
                if let Some(v) = std::env::var_os(k) {
                    temp_roots.push(PathBuf::from(v));
                }
            }
            let in_temp = temp_roots.into_iter().any(|t| {
                let tc = std::fs::canonicalize(&t).unwrap_or(t);
                let t_norm = tc.to_string_lossy().to_ascii_lowercase();
                !t_norm.is_empty() && up_norm.starts_with(&t_norm)
            });
            if in_temp {
                return Ok(up.join("Documents"));
            }
        }

        // Prefer Windows Shell Folders Registry (handles OneDrive and domain redirection for desktop users)
        if let Ok(out) = std::process::Command::new("reg")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
                "/v",
                "Personal",
            ])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("Personal") {
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    if parts.len() >= 2 {
                        let raw_val = rest
                            .find(parts[0])
                            .map(|i| rest[i + parts[0].len()..].trim())
                            .unwrap_or("");
                        let expanded = if let Some(ref up) = user_profile {
                            raw_val.replace("%USERPROFILE%", &up.to_string_lossy())
                        } else {
                            raw_val.to_string()
                        };
                        let candidate = PathBuf::from(expanded);
                        if candidate.is_dir() {
                            return Ok(candidate);
                        }
                    }
                }
            }
        }
        let user_profile = user_profile
            .ok_or_else(|| json_err(StatusCode::INTERNAL_SERVER_ERROR, "USERPROFILE not set"))?;
        let onedrive_docs = user_profile.join("OneDrive").join("Documents");
        if onedrive_docs.is_dir() {
            return Ok(onedrive_docs);
        }
        Ok(user_profile.join("Documents"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| json_err(StatusCode::INTERNAL_SERVER_ERROR, "HOME not set"))?;
        Ok(home.join("Documents"))
    }
}

fn parse_steam_library_folders_vdf(vdf_text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut rest = vdf_text;
    while let Some(pos) = rest.find("\"path\"") {
        rest = &rest[pos + "\"path\"".len()..];
        let trimmed = rest.trim_start();
        if let Some(after_open) = trimmed.strip_prefix('"') {
            let mut val = String::new();
            let mut chars = after_open.chars();
            let mut escaped = false;
            let mut consumed = 0usize;
            for ch in chars.by_ref() {
                consumed += ch.len_utf8();
                if escaped {
                    val.push(ch);
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    break;
                } else {
                    val.push(ch);
                }
            }
            if !val.is_empty() {
                paths.push(PathBuf::from(val));
            }
            rest = &after_open[consumed..];
        }
    }
    paths
}

fn find_steam_game_exe(game: &str) -> Option<PathBuf> {
    let is_ats = game == "ats";
    let (folder, rel_exe) = if is_ats {
        ("American Truck Simulator", "bin/win_x64/amtrucks.exe")
    } else {
        ("Euro Truck Simulator 2", "bin/win_x64/eurotrucks2.exe")
    };

    let mut steam_roots: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(out) = std::process::Command::new("reg")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("SteamPath") {
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    if parts.len() >= 2 {
                        let raw_val = rest
                            .find(parts[0])
                            .map(|i| rest[i + parts[0].len()..].trim())
                            .unwrap_or("");
                        if !raw_val.is_empty() {
                            steam_roots.push(PathBuf::from(raw_val.replace('/', "\\")));
                        }
                    }
                }
            }
        }
        steam_roots.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
        steam_roots.push(PathBuf::from(r"C:\Program Files\Steam"));
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        steam_roots.push(home.join(".local/share/Steam"));
        steam_roots.push(home.join(".steam/steam"));
        steam_roots.push(home.join("Library/Application Support/Steam"));
    }

    let mut libraries: Vec<PathBuf> = Vec::new();
    for root in steam_roots {
        if !libraries.contains(&root) {
            libraries.push(root.clone());
        }
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            for lib in parse_steam_library_folders_vdf(&text) {
                if !libraries.contains(&lib) {
                    libraries.push(lib);
                }
            }
        }
    }

    for lib in libraries {
        let candidate = lib
            .join("steamapps")
            .join("common")
            .join(folder)
            .join(rel_exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn install_verified_scs_atomic(
    src_scs: &std::path::Path,
    expected_sha: &str,
    mod_dir: &std::path::Path,
    id: &str,
    game: &str,
) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    if let Some(game_home) = mod_dir.parent() {
        ensure_dir_chain_no_reparse(game_home, mod_dir)?;
    }
    std::fs::create_dir_all(mod_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    ensure_not_symlink_or_reparse_strict(mod_dir, true)?;

    let mut rand_bytes = [0u8; 6];
    let _ = getrandom::fill(&mut rand_bytes);
    let nonce = hex::encode(rand_bytes);
    let dst_scs = mod_dir.join(format!("{id}_{game}.scs"));
    if dst_scs.symlink_metadata().is_ok() {
        ensure_not_symlink_or_reparse_strict(&dst_scs, false)?;
    }
    let staged_scs = mod_dir.join(format!("{id}_{game}.scs.{nonce}.tmp"));
    let backup_scs = mod_dir.join(format!("{id}_{game}.scs.{nonce}.bak"));

    {
        let mut src_f = std::fs::File::open(src_scs).map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to open source archive: {e}"),
            )
        })?;
        let mut dst_f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged_scs)
            .map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to create exclusive staged archive: {e}"),
                )
            })?;
        std::io::copy(&mut src_f, &mut dst_f).map_err(|e| {
            let _ = std::fs::remove_file(&staged_scs);
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to stage archive copy: {e}"),
            )
        })?;
    }

    let staged_sha = compute_file_sha256(&staged_scs)?;
    if staged_sha != expected_sha {
        let _ = std::fs::remove_file(&staged_scs);
        return Err(json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Staged archive checksum mismatch after copy; destination left untouched.",
        ));
    }

    let had_existing = dst_scs.exists();
    if had_existing {
        std::fs::copy(&dst_scs, &backup_scs).map_err(|e| {
            let _ = std::fs::remove_file(&staged_scs);
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to back up existing mod before replace: {e}"),
            )
        })?;
    }

    if let Err(e) = std::fs::rename(&staged_scs, &dst_scs) {
        let _ = std::fs::remove_file(&staged_scs);
        if had_existing && backup_scs.exists() {
            let _ = std::fs::rename(&backup_scs, &dst_scs);
        }
        return Err(json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to finalize installed mod (restored backup): {e}"),
        ));
    }

    if backup_scs.exists() {
        let _ = std::fs::remove_file(&backup_scs);
    }

    Ok(dst_scs)
}

static DESTINATION_MOD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn destination_mod_lock() -> &'static Mutex<()> {
    DESTINATION_MOD_LOCK.get_or_init(|| Mutex::new(()))
}

async fn install_ets2_mod(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let id_clone = id.clone();
    let dlc_clone = q.dlc_mode.clone();
    let perf_clone = q.perf_tier.clone();
    let budget_opt = q.building_budget;
    let docs_override = state.documents_dir_override.clone();

    let (dst_scs, expected_sha) = tokio::task::spawn_blocking(move || {
        let (src_scs, expected_sha) = verify_scs_artifact_for_game(
            &export_dir,
            &id_clone,
            game,
            dlc_clone.as_deref(),
            perf_clone.as_deref(),
            budget_opt,
        )?;
        let _dest_guard = destination_mod_lock().lock().map_err(|_| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Destination lock poisoned",
            )
        })?;
        let docs = resolve_documents_dir_opt(docs_override.as_deref())?;
        let game_folder = if game == "ats" {
            "American Truck Simulator"
        } else {
            "Euro Truck Simulator 2"
        };
        let mod_dir = docs.join(game_folder).join("mod");
        ensure_dir_chain_no_reparse(&docs, &mod_dir)?;
        let dst_scs =
            install_verified_scs_atomic(&src_scs, &expected_sha, &mod_dir, &id_clone, game)?;
        Ok::<(PathBuf, String), (StatusCode, Json<PluginEvent>)>((dst_scs, expected_sha))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Install worker panicked"))??;

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!(
            "Verified & installed {} mod to {} (SHA-256 {})",
            game.to_uppercase(),
            dst_scs.display(),
            &expected_sha[..12]
        ),
        data: None,
    }))
}

#[derive(Deserialize)]
struct InspectPointQuery {
    x: f64,
    z: f64,
    #[serde(default)]
    tile: Option<String>,
}

#[derive(Serialize)]
struct InspectedBuilding {
    id: u64,
    name: String,
    address: String,
    use_kind: String,
    height_m: f32,
    floors: u32,
    roof_shape: String,
    material: String,
    landmark: bool,
    distance_m: f64,
}

#[derive(Serialize)]
struct InspectedRoad {
    id: u64,
    name: String,
    route_ref: String,
    road_class: String,
    lanes: u8,
    speed_kph: u16,
    surface: String,
    bridge_structure: String,
    distance_m: f64,
}

#[derive(Serialize)]
struct InspectedPointResponse {
    tile_id: String,
    lat: Option<f64>,
    lon: Option<f64>,
    building: Option<InspectedBuilding>,
    nearest_road: Option<InspectedRoad>,
}

#[derive(Deserialize)]
struct Route3DQuery {
    #[serde(default)]
    tile: Option<String>,
}

#[derive(Serialize)]
struct Route3DResponse {
    points: Vec<[f32; 3]>,
    source: &'static str,
}

static PREVIEW_QUERY_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

fn preview_query_semaphore() -> Arc<tokio::sync::Semaphore> {
    PREVIEW_QUERY_SEMAPHORE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone()
}

/// Runs a blocking preview worker while holding the owned semaphore permit INSIDE the
/// `spawn_blocking` closure so HTTP request cancellation cannot release the permit early
/// while the blocking thread is still executing.
async fn spawn_preview_blocking<T, F>(
    sem: Arc<tokio::sync::Semaphore>,
    panic_message: &'static str,
    f: F,
) -> Result<T, (StatusCode, Json<PluginEvent>)>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, (StatusCode, Json<PluginEvent>)> + Send + 'static,
{
    let permit = sem.acquire_owned().await.map_err(|_| {
        json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Preview query limiter closed",
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, panic_message))?
}

fn parse_tile_id_strict(tile_id: &str) -> Option<(i32, i32)> {
    let bytes = tile_id.as_bytes();
    if bytes.len() != 11 || bytes[0] != b't' {
        return None;
    }
    if !matches!(bytes[1], b'+' | b'-') || !matches!(bytes[6], b'+' | b'-') {
        return None;
    }
    if !bytes[2..6].iter().all(u8::is_ascii_digit) || !bytes[7..11].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let tx = tile_id[1..6].parse::<i32>().ok()?;
    let ty = tile_id[6..11].parse::<i32>().ok()?;
    if (tx == 0 && bytes[1] == b'-') || (ty == 0 && bytes[6] == b'-') {
        return None;
    }
    Some((tx, ty))
}

fn resolve_contained_tile_dir(
    ir_root: &std::path::Path,
    tile_id: &str,
) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    if parse_tile_id_strict(tile_id).is_none() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Malformed tile id"));
    }
    let tiles_root = ir_root.join("tiles");
    let canon_root = std::fs::canonicalize(&tiles_root)
        .map_err(|_| json_err(StatusCode::NOT_FOUND, "Compiled tiles directory not found"))?;
    let candidate = tiles_root.join(tile_id);
    let canon_tile = std::fs::canonicalize(&candidate)
        .map_err(|_| json_err(StatusCode::NOT_FOUND, format!("Tile '{tile_id}' not found")))?;
    if !canon_tile.starts_with(&canon_root) || !canon_tile.is_dir() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Tile directory escapes project root",
        ));
    }
    Ok(canon_tile)
}

fn point_in_poly_2d(px: f64, pz: f64, ring: &[[f64; 2]]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (xi, zi) = (ring[i][0], ring[i][1]);
        let (xj, zj) = (ring[j][0], ring[j][1]);
        let crosses = (zi > pz) != (zj > pz);
        if crosses {
            let denom = (zj - zi).abs().max(1e-12);
            let x_int = xi + (pz - zi) * (xj - xi) / if zj >= zi { denom } else { -denom };
            if px < x_int {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn point_seg_dist_2d(px: f64, pz: f64, ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    let dx = bx - ax;
    let dz = bz - az;
    let len2 = dx * dx + dz * dz;
    if len2 < 1e-12 {
        return (px - ax).hypot(pz - az);
    }
    let t = (((px - ax) * dx + (pz - az) * dz) / len2).clamp(0.0, 1.0);
    (px - (ax + dx * t)).hypot(pz - (az + dz * t))
}

fn sample_elev_slice(
    width: u32,
    height: u32,
    elevation_m: &[f32],
    tile_size_m: f64,
    x: f64,
    z: f64,
) -> f32 {
    let w = width as usize;
    let h = height as usize;
    if elevation_m.is_empty() || w == 0 || h == 0 || tile_size_m <= 0.0 {
        return 0.0;
    }
    let fx = ((x / tile_size_m) * (w.saturating_sub(1) as f64)).clamp(0.0, (w - 1) as f64);
    let fz = ((z / tile_size_m) * (h.saturating_sub(1) as f64)).clamp(0.0, (h - 1) as f64);
    let x0 = fx.floor() as usize;
    let z0 = fz.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let z1 = (z0 + 1).min(h - 1);
    let tx = (fx - x0 as f64) as f32;
    let tz = (fz - z0 as f64) as f32;
    let e00 = elevation_m[z0 * w + x0];
    let e10 = elevation_m[z0 * w + x1];
    let e01 = elevation_m[z1 * w + x0];
    let e11 = elevation_m[z1 * w + x1];
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    top + (bot - top) * tz
}

fn read_project_bbox_and_route(
    proj_dir: &std::path::Path,
) -> (Option<[f64; 4]>, Option<Vec<[f64; 2]>>) {
    let Ok(text) = std::fs::read_to_string(proj_dir.join("project.json")) else {
        return (None, None);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (None, None);
    };
    let bbox = val.get("bbox").and_then(|b| b.as_array()).and_then(|arr| {
        if arr.len() == 4 {
            Some([
                arr[0].as_f64()?,
                arr[1].as_f64()?,
                arr[2].as_f64()?,
                arr[3].as_f64()?,
            ])
        } else {
            None
        }
    });
    let route = val
        .get("route_waypoints")
        .and_then(|r| serde_json::from_value::<Vec<[f64; 2]>>(r.clone()).ok());
    (bbox, route)
}

async fn inspect_project_point(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<InspectPointQuery>,
) -> Result<Json<InspectedPointResponse>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    if !q.x.is_finite() || !q.z.is_finite() || q.x.abs() > 1e7 || q.z.abs() > 1e7 {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Inspection coordinates must be finite and within world bounds",
        ));
    }
    let req_tile = q.tile.clone().unwrap_or_else(|| "__all__".to_string());
    if req_tile != "__all__" && parse_tile_id_strict(&req_tile).is_none() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid tile id"));
    }
    let proj_dir = state.workspace_root.join("projects").join(&id);
    let ir_root = proj_dir.join("ir/v1");
    let x = q.x;
    let z = q.z;

    let res = spawn_preview_blocking(
        preview_query_semaphore(),
        "Inspect worker panicked",
        move || -> Result<InspectedPointResponse, (StatusCode, Json<PluginEvent>)> {
            let manifest = read_manifest(&ir_root).map_err(|_| {
                json_err(
                    StatusCode::NOT_FOUND,
                    format!("Built World IR not found for project '{id}'"),
                )
            })?;
            if manifest.tiles.is_empty() {
                return Err(json_err(
                    StatusCode::NOT_FOUND,
                    "Project has no compiled tiles",
                ));
            }
            if !manifest.tile_size_m.is_finite() || manifest.tile_size_m <= 0.0 {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Invalid manifest tile_size_m",
                ));
            }

            let mut coords: Vec<(String, i32, i32)> = Vec::with_capacity(manifest.tiles.len());
            for tid in &manifest.tiles {
                let Some((tx, ty)) = parse_tile_id_strict(tid) else {
                    return Err(json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Manifest contains malformed tile id '{tid}'"),
                    ));
                };
                coords.push((tid.clone(), tx, ty));
            }
            let min_tx = coords.iter().map(|c| c.1).min().unwrap_or(0);
            let max_ty = coords.iter().map(|c| c.2).max().unwrap_or(0);
            let ts = manifest.tile_size_m;

            let (resolved_tile, tx, ty, local_x, local_z) = if req_tile == "__all__"
                && coords.len() > 1
            {
                let gx_f = (x / ts).floor();
                let gz_f = (z / ts).floor();
                if !gx_f.is_finite()
                    || !gz_f.is_finite()
                    || !(-10_000.0..=10_000.0).contains(&gx_f)
                    || !(-10_000.0..=10_000.0).contains(&gz_f)
                {
                    return Err(json_err(
                        StatusCode::BAD_REQUEST,
                        "Inspection coordinates outside world grid bounds",
                    ));
                }
                let Some(raw_tx) = min_tx.checked_add(gx_f as i32) else {
                    return Err(json_err(StatusCode::BAD_REQUEST, "Tile X overflow"));
                };
                let Some(raw_ty) = max_ty.checked_sub(gz_f as i32) else {
                    return Err(json_err(StatusCode::BAD_REQUEST, "Tile Y overflow"));
                };
                let Some(picked) = coords.iter().find(|c| c.1 == raw_tx && c.2 == raw_ty) else {
                    return Ok(InspectedPointResponse {
                        tile_id: String::new(),
                        lat: None,
                        lon: None,
                        building: None,
                        nearest_road: None,
                    });
                };
                let lx = x - f64::from(picked.1 - min_tx) * ts;
                let lz = z - f64::from(max_ty - picked.2) * ts;
                (picked.0.clone(), picked.1, picked.2, lx, lz)
            } else {
                let picked = if req_tile == "__all__" {
                    &coords[0]
                } else {
                    coords.iter().find(|c| c.0 == req_tile).ok_or_else(|| {
                        json_err(
                            StatusCode::NOT_FOUND,
                            format!("Tile '{req_tile}' does not belong to project '{id}'"),
                        )
                    })?
                };
                if x < -20.0 || x > ts + 20.0 || z < -20.0 || z > ts + 20.0 {
                    return Err(json_err(
                        StatusCode::BAD_REQUEST,
                        "Inspection coordinates outside active tile bounds",
                    ));
                }
                (picked.0.clone(), picked.1, picked.2, x, z)
            };

            let tile_dir = resolve_contained_tile_dir(&ir_root, &resolved_tile)?;
            let (buildings, roads) = read_tile_buildings_and_roads(&tile_dir).map_err(|_| {
                json_err(
                    StatusCode::NOT_FOUND,
                    format!("Tile '{resolved_tile}' vector tables unavailable"),
                )
            })?;

            let mut best_bld: Option<(f64, &BuildingFeature)> = None;
            for b in &buildings {
                if b.footprint_xy.len() < 3 {
                    continue;
                }
                if point_in_poly_2d(local_x, local_z, &b.footprint_xy) {
                    best_bld = Some((0.0, b));
                    break;
                }
                let cx =
                    b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / b.footprint_xy.len() as f64;
                let cz =
                    b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / b.footprint_xy.len() as f64;
                let d = (local_x - cx).hypot(local_z - cz);
                if d <= 36.0 && best_bld.is_none_or(|(bd, _)| d < bd) {
                    best_bld = Some((d, b));
                }
            }

            let building = best_bld.map(|(dist, b)| InspectedBuilding {
                id: b.id,
                name: b.name.clone(),
                address: b.address.clone(),
                use_kind: b.use_kind.clone(),
                height_m: b.height_m,
                floors: ((b.height_m / 3.3).round() as u32).max(1),
                roof_shape: b.roof_shape.clone(),
                material: b.material.clone(),
                landmark: b.landmark,
                distance_m: (dist * 10.0).round() / 10.0,
            });

            let mut best_road: Option<(f64, &RoadFeature)> = None;
            for r in &roads {
                if r.points_xyz.len() < 2 {
                    continue;
                }
                let mut min_d = f64::INFINITY;
                for w in r.points_xyz.windows(2) {
                    let d = point_seg_dist_2d(local_x, local_z, w[0][0], w[0][2], w[1][0], w[1][2]);
                    if d < min_d {
                        min_d = d;
                    }
                }
                if min_d <= 60.0 && best_road.is_none_or(|(bd, _)| min_d < bd) {
                    best_road = Some((min_d, r));
                }
            }

            let nearest_road = best_road.map(|(dist, r)| InspectedRoad {
                id: r.id,
                name: r.name.clone(),
                route_ref: r.route_ref.clone(),
                road_class: r.class.clone(),
                lanes: r.lanes,
                speed_kph: r.speed_kph,
                surface: r.surface.clone(),
                bridge_structure: r.bridge_structure.clone(),
                distance_m: (dist * 10.0).round() / 10.0,
            });

            let (bbox, _) = read_project_bbox_and_route(&proj_dir);
            let (lat, lon) = if let (Some(sw_lat), Some(sw_lon)) =
                (manifest.origin_sw_lat, manifest.origin_sw_lon)
            {
                let span_lon = manifest
                    .projection_span_lon_deg
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or_else(|| bbox.map_or(0.5, |b| (b[3] - b[1]).abs()));
                let proj = LocalProjector::new_for_span(sw_lat, sw_lon, span_lon);
                let scale_div = manifest.scale.divisor();
                let wx = (f64::from(tx) * ts + local_x) * scale_div;
                let wy = ((f64::from(ty) + 1.0) * ts - local_z) * scale_div;
                let (la, lo) = proj.unproject(wx, wy);
                (
                    Some((la * 1e6).round() / 1e6),
                    Some((lo * 1e6).round() / 1e6),
                )
            } else {
                (None, None)
            };

            Ok(InspectedPointResponse {
                tile_id: resolved_tile,
                lat,
                lon,
                building,
                nearest_road,
            })
        },
    )
    .await?;

    Ok(Json(res))
}

async fn get_project_route_3d(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<Route3DQuery>,
) -> Result<Json<Route3DResponse>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let req_tile = q.tile.clone().unwrap_or_else(|| "__all__".to_string());
    if req_tile != "__all__" && parse_tile_id_strict(&req_tile).is_none() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid tile id"));
    }
    let proj_dir = state.workspace_root.join("projects").join(&id);
    let ir_root = proj_dir.join("ir/v1");

    let res = spawn_preview_blocking(
        preview_query_semaphore(),
        "Route 3D worker panicked",
        move || -> Result<Route3DResponse, (StatusCode, Json<PluginEvent>)> {
            let manifest = read_manifest(&ir_root).map_err(|_| {
                json_err(
                    StatusCode::NOT_FOUND,
                    format!("Built World IR not found for project '{id}'"),
                )
            })?;
            if manifest.tiles.is_empty() {
                return Ok(Route3DResponse {
                    points: Vec::new(),
                    source: "none",
                });
            }
            if !manifest.tile_size_m.is_finite() || manifest.tile_size_m <= 0.0 {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Invalid manifest tile_size_m",
                ));
            }

            let mut coords: Vec<(String, i32, i32)> = Vec::with_capacity(manifest.tiles.len());
            for tid in &manifest.tiles {
                let Some((tx, ty)) = parse_tile_id_strict(tid) else {
                    return Err(json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Manifest contains malformed tile id '{tid}'"),
                    ));
                };
                coords.push((tid.clone(), tx, ty));
            }
            let min_tx = coords.iter().map(|c| c.1).min().unwrap_or(0);
            let max_ty = coords.iter().map(|c| c.2).max().unwrap_or(0);
            let ts = manifest.tile_size_m;
            let is_stitched = req_tile == "__all__" && coords.len() > 1;
            let (single_tid, single_tx, single_ty) = if req_tile == "__all__" {
                (coords[0].0.clone(), coords[0].1, coords[0].2)
            } else {
                let picked = coords.iter().find(|c| c.0 == req_tile).ok_or_else(|| {
                    json_err(
                        StatusCode::NOT_FOUND,
                        format!("Tile '{req_tile}' does not belong to project '{id}'"),
                    )
                })?;
                (picked.0.clone(), picked.1, picked.2)
            };

            let (bbox, route_waypoints) = read_project_bbox_and_route(&proj_dir);
            let mut elev_cache: HashMap<String, (u32, u32, Vec<f32>)> = HashMap::new();

            // 1. If the project has valid saved OSRM route waypoints, project into GLB 3D space (capped <= 512 pts & <= 64 tiles)!
            if let (Some(waypoints), Some(sw_lat), Some(sw_lon)) = (
                route_waypoints.filter(|w| validate_route_waypoints(w).is_ok()),
                manifest.origin_sw_lat,
                manifest.origin_sw_lon,
            ) {
                let span_lon = manifest
                    .projection_span_lon_deg
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or_else(|| bbox.map_or(0.5, |b| (b[3] - b[1]).abs()));
                let proj = LocalProjector::new_for_span(sw_lat, sw_lon, span_lon);
                let scale_div = manifest.scale.divisor();
                let tile_span_m = ts * scale_div;
                let mut pts_3d: Vec<[f32; 3]> = Vec::new();
                for &[lat, lon] in &waypoints {
                    if pts_3d.len() >= MAX_ROUTE_WAYPOINTS {
                        break;
                    }
                    let (wx, wy) = proj.project(lat, lon);
                    let tx_f = (wx / tile_span_m).floor();
                    let ty_f = (wy / tile_span_m).floor();
                    if !tx_f.is_finite()
                        || !ty_f.is_finite()
                        || !(-10_000.0..=10_000.0).contains(&tx_f)
                        || !(-10_000.0..=10_000.0).contains(&ty_f)
                    {
                        continue;
                    }
                    let tx = tx_f as i32;
                    let ty = ty_f as i32;
                    if !is_stitched && (tx != single_tx || ty != single_ty) {
                        continue;
                    }
                    let tid = TileCoord { tx, ty }.to_id();
                    if !coords.iter().any(|c| c.0 == tid) {
                        continue;
                    }
                    let local_x = (wx - f64::from(tx) * tile_span_m) / scale_div;
                    let local_z = (tile_span_m - (wy - f64::from(ty) * tile_span_m)) / scale_div;
                    if !elev_cache.contains_key(&tid)
                        && elev_cache.len() < 64
                        && let Ok(tdir) = resolve_contained_tile_dir(&ir_root, &tid)
                        && let Ok(el) = read_tile_elevation(&tdir)
                    {
                        elev_cache.insert(tid.clone(), el);
                    }
                    let y = elev_cache.get(&tid).map_or(0.0, |(w, h, data)| {
                        sample_elev_slice(*w, *h, data, ts, local_x, local_z)
                    });
                    let (gx, gz) = if is_stitched {
                        (
                            local_x + f64::from(tx - min_tx) * ts,
                            local_z + f64::from(max_ty - ty) * ts,
                        )
                    } else {
                        (local_x, local_z)
                    };
                    if let Some(last) = pts_3d.last()
                        && (f64::from(last[0]) - gx).hypot(f64::from(last[2]) - gz) < 4.0
                    {
                        continue;
                    }
                    pts_3d.push([gx as f32, y, gz as f32]);
                }
                if pts_3d.len() >= 2 {
                    return Ok(Route3DResponse {
                        points: pts_3d,
                        source: "route",
                    });
                }
            }

            // 2. Fallback for city/region builds without explicit waypoints: longest arterial spine (capped <= 512 pts)!
            let (pick_tid, pick_tx, pick_ty) = if is_stitched {
                let mid = &coords[coords.len() / 2];
                (mid.0.clone(), mid.1, mid.2)
            } else {
                (single_tid, single_tx, single_ty)
            };
            let tile_dir = resolve_contained_tile_dir(&ir_root, &pick_tid)?;
            if let Ok(roads) = read_tile_roads(&tile_dir) {
                let best_road = roads
                    .iter()
                    .filter(|r| r.points_xyz.len() >= 2)
                    .max_by(|a, b| {
                        let score = |r: &RoadFeature| -> f64 {
                            let len: f64 = r
                                .points_xyz
                                .windows(2)
                                .map(|w| (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]))
                                .sum();
                            let bonus = match r.class.as_str() {
                                "motorway" | "trunk" | "primary" => 1.5,
                                "secondary" => 1.25,
                                _ => 1.0,
                            };
                            len * bonus
                        };
                        score(a).total_cmp(&score(b))
                    });
                if let Some(rd) = best_road {
                    let off_x = if is_stitched {
                        f64::from(pick_tx - min_tx) * ts
                    } else {
                        0.0
                    };
                    let off_z = if is_stitched {
                        f64::from(max_ty - pick_ty) * ts
                    } else {
                        0.0
                    };
                    let raw_len = rd.points_xyz.len();
                    let stride = (raw_len / MAX_ROUTE_WAYPOINTS).max(1);
                    let mut pts: Vec<[f32; 3]> = rd
                        .points_xyz
                        .iter()
                        .step_by(stride)
                        .take(MAX_ROUTE_WAYPOINTS)
                        .map(|p| [(p[0] + off_x) as f32, p[1] as f32, (p[2] + off_z) as f32])
                        .collect();
                    if let Some(last_raw) = rd.points_xyz.last()
                        && pts.len() < MAX_ROUTE_WAYPOINTS
                    {
                        let last_pt = [
                            (last_raw[0] + off_x) as f32,
                            last_raw[1] as f32,
                            (last_raw[2] + off_z) as f32,
                        ];
                        if pts.last() != Some(&last_pt) {
                            pts.push(last_pt);
                        }
                    }
                    if pts.len() >= 2 {
                        return Ok(Route3DResponse {
                            points: pts,
                            source: "road_spine",
                        });
                    }
                }
            }

            Ok(Route3DResponse {
                points: Vec::new(),
                source: "none",
            })
        },
    )
    .await?;

    Ok(Json(res))
}

fn ensure_not_symlink_or_reparse_strict(
    path: &std::path::Path,
    expect_dir: bool,
) -> Result<(), (StatusCode, Json<PluginEvent>)> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Unable to inspect destination metadata '{}': {e}",
                path.display()
            ),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Refusing to traverse symlink at '{}'", path.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Refusing to traverse Windows reparse point at '{}'",
                    path.display()
                ),
            ));
        }
    }
    if expect_dir && !meta.is_dir() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Expected directory at '{}'", path.display()),
        ));
    }
    if !expect_dir && !meta.is_file() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Expected regular file at '{}'", path.display()),
        ));
    }
    Ok(())
}

/// Validates every existing path component from `base` down to `target` (fail-closed on metadata errors
/// other than `NotFound`, rejecting symlinks, Windows reparse points, and non-directory intermediates).
fn ensure_dir_chain_no_reparse(
    base: &std::path::Path,
    target: &std::path::Path,
) -> Result<(), (StatusCode, Json<PluginEvent>)> {
    let rel = target.strip_prefix(base).unwrap_or(target);
    let mut cur = base.to_path_buf();
    if let Err(e) = std::fs::symlink_metadata(&cur) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Cannot inspect '{}': {e}", cur.display()),
            ));
        }
    } else {
        ensure_not_symlink_or_reparse_strict(&cur, true)?;
    }
    for comp in rel.components() {
        cur.push(comp);
        match std::fs::symlink_metadata(&cur) {
            Ok(_) => ensure_not_symlink_or_reparse_strict(&cur, true)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!("Cannot inspect '{}': {e}", cur.display()),
                ));
            }
        }
    }
    Ok(())
}

fn write_file_exclusive(
    path: &std::path::Path,
    bytes: &[u8],
) -> Result<(), (StatusCode, Json<PluginEvent>)> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to create '{}' exclusively: {e}", path.display()),
            )
        })?;
    file.write_all(bytes).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to write '{}': {e}", path.display()),
        )
    })
}

/// Deterministic 24-bit SHA-256 disambiguated standalone ETS2/ATS career profile name:
/// `WF_<prefix<=9>_<6-hex-sha256>` (<= 19 ASCII chars, paired with ownership marker checks).
fn sanitize_profile_name(project_id: &str) -> String {
    let prefix: String = project_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(9)
        .collect();
    let hash = hex::encode(Sha256::digest(project_id.as_bytes()));
    let suffix = &hash[..6];
    if prefix.is_empty() {
        format!("WF_Map_{suffix}")
    } else {
        format!("WF_{prefix}_{suffix}")
    }
}

async fn create_ets2_profile(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let id_clone = id.clone();
    let dlc_clone = q.dlc_mode.clone();
    let perf_clone = q.perf_tier.clone();
    let budget_opt = q.building_budget;
    let docs_override = state.documents_dir_override.clone();

    let (profile_name, profile_dir, dst_scs, map_module, preserved_existing) =
        tokio::task::spawn_blocking(move || {
            let (src_scs, expected_sha) = verify_scs_artifact_for_game(
                &export_dir,
                &id_clone,
                game,
                dlc_clone.as_deref(),
                perf_clone.as_deref(),
                budget_opt,
            )?;
            let _dest_guard = destination_mod_lock().lock().map_err(|_| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Destination lock poisoned",
                )
            })?;
            let docs = resolve_documents_dir_opt(docs_override.as_deref())?;
            let game_folder = if game == "ats" {
                "American Truck Simulator"
            } else {
                "Euro Truck Simulator 2"
            };
            let game_home = docs.join(game_folder);
            let mod_dir = game_home.join("mod");
            let profiles_dir = game_home.join("profiles");

            // 1. Fail-closed validation of ENTIRE destination hierarchy BEFORE mutating anything!
            ensure_dir_chain_no_reparse(&docs, &mod_dir)?;
            ensure_dir_chain_no_reparse(&docs, &profiles_dir)?;

            let profile_name = sanitize_profile_name(&id_clone);
            let hex_dir_name = hex::encode_upper(profile_name.as_bytes());
            let profile_dir = profiles_dir.join(&hex_dir_name);
            let map_module = format!("/map/{id_clone}.mbd");

            // 2. Ownership & non-clobber check BEFORE installing/updating any mod archive!
            let profile_exists = match std::fs::symlink_metadata(&profile_dir) {
                Ok(_) => {
                    ensure_not_symlink_or_reparse_strict(&profile_dir, true)?;
                    true
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => {
                    return Err(json_err(
                        StatusCode::BAD_REQUEST,
                        format!("Cannot inspect profile directory: {e}"),
                    ));
                }
            };

            if profile_exists {
                let marker_path = profile_dir.join(".worldforge_profile.json");
                ensure_not_symlink_or_reparse_strict(&marker_path, false).map_err(|_| {
                    json_err(
                        StatusCode::CONFLICT,
                        format!(
                            "Profile '{}' already exists and lacks a valid WorldForge ownership marker; refusing to touch it.",
                            profile_name
                        ),
                    )
                })?;
                let marker_text = std::fs::read_to_string(&marker_path).map_err(|_| {
                    json_err(
                        StatusCode::CONFLICT,
                        format!(
                            "Profile '{}' ownership marker is unreadable; refusing to overwrite.",
                            profile_name
                        ),
                    )
                })?;
                let marker_val: serde_json::Value =
                    serde_json::from_str(&marker_text).map_err(|_| {
                        json_err(
                            StatusCode::CONFLICT,
                            format!(
                                "Profile '{}' ownership marker is corrupt; refusing to overwrite.",
                                profile_name
                            ),
                        )
                    })?;
                let owned = marker_val.get("managed_by").and_then(|v| v.as_str())
                    == Some("WorldForge")
                    && marker_val.get("project_id").and_then(|v| v.as_str())
                        == Some(id_clone.as_str())
                    && marker_val.get("game").and_then(|v| v.as_str()) == Some(game);
                if !owned {
                    return Err(json_err(
                        StatusCode::CONFLICT,
                        format!(
                            "Profile '{}' belongs to a different project/game; refusing to overwrite.",
                            profile_name
                        ),
                    ));
                }
                // Existing WorldForge career for this exact project & game: NEVER reset profile.sii or saves!
                // Only update the verified .scs mod archive safely.
                let dst_scs = install_verified_scs_atomic(
                    &src_scs,
                    &expected_sha,
                    &mod_dir,
                    &id_clone,
                    game,
                )?;
                return Ok((profile_name, profile_dir, dst_scs, map_module, true));
            }

            // 3. New profile: stage complete profile directory atomically via exclusive creation!
            std::fs::create_dir_all(&profiles_dir).map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to create profiles directory: {e}"),
                )
            })?;
            ensure_not_symlink_or_reparse_strict(&profiles_dir, true)?;

            let mut rand_bytes = [0u8; 6];
            let _ = getrandom::fill(&mut rand_bytes);
            let nonce = hex::encode(rand_bytes);
            let stage_dir = profiles_dir.join(format!(".wf_stage_{hex_dir_name}_{nonce}"));
            std::fs::create_dir(&stage_dir).map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to reserve staging profile directory: {e}"),
                )
            })?;

            let cleanup_stage = |dir: &std::path::Path| {
                let _ = std::fs::remove_dir_all(dir);
            };

            if let Err(e) = std::fs::create_dir(stage_dir.join("save")) {
                cleanup_stage(&stage_dir);
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to create staged save directory: {e}"),
                ));
            }

            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let game_upper = game.to_uppercase();
            let mod_entry = format!("{id_clone}_{game}|WorldForge ({game_upper}): {id_clone}");
            let brand = if game == "ats" { "peterbilt" } else { "volvo" };
            let profile_sii = format!(
                "SiiNunit\n{{\nuser_profile : _nameless.wf.prof {{\n face: 0\n brand: {brand}\n map_path: \"{map_module}\"\n logo: logo_0\n company_name: \"WorldForge Logistics\"\n male: true\n cached_experience: 0\n cached_distance: 0\n user_data: 0\n active_mods: 1\n active_mods[0]: \"{mod_entry}\"\n customization: 0\n cached_stats: 0\n cached_discovery: 0\n version: 4\n online_user_name: \"\"\n online_password: \"\"\n profile_name: \"{profile_name}\"\n creation_time: {now_unix}\n save_time: {now_unix}\n}}\n}}\n"
            );
            let marker_json = serde_json::json!({
                "managed_by": "WorldForge",
                "version": "0.11.0",
                "project_id": id_clone,
                "game": game,
                "profile_name": profile_name,
                "map_path": map_module,
                "mod_sha256": expected_sha,
            })
            .to_string();

            if let Err(e) =
                write_file_exclusive(&stage_dir.join("profile.sii"), profile_sii.as_bytes())
                    .and_then(|_| {
                        write_file_exclusive(
                            &stage_dir.join("profile.bak.sii"),
                            profile_sii.as_bytes(),
                        )
                    })
                    .and_then(|_| {
                        write_file_exclusive(
                            &stage_dir.join(".worldforge_profile.json"),
                            marker_json.as_bytes(),
                        )
                    })
            {
                cleanup_stage(&stage_dir);
                return Err(e);
            }

            // 4. Back up any pre-existing mod so a concurrent profile rename conflict rolls back cleanly!
            let dst_scs_path = mod_dir.join(format!("{id_clone}_{game}.scs"));
            let had_prev_mod = dst_scs_path.exists();
            let mod_backup_path = mod_dir.join(format!("{id_clone}_{game}.scs.prof_{nonce}.bak"));
            if had_prev_mod {
                ensure_not_symlink_or_reparse_strict(&dst_scs_path, false).inspect_err(|_| {
                    cleanup_stage(&stage_dir);
                })?;
                if let Err(e) = std::fs::copy(&dst_scs_path, &mod_backup_path) {
                    cleanup_stage(&stage_dir);
                    return Err(json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to back up existing mod before profile publish: {e}"),
                    ));
                }
            }

            let dst_scs = match install_verified_scs_atomic(
                &src_scs,
                &expected_sha,
                &mod_dir,
                &id_clone,
                game,
            ) {
                Ok(p) => p,
                Err(e) => {
                    cleanup_stage(&stage_dir);
                    let _ = std::fs::remove_file(&mod_backup_path);
                    return Err(e);
                }
            };

            if let Err(e) = std::fs::rename(&stage_dir, &profile_dir) {
                cleanup_stage(&stage_dir);
                if had_prev_mod && mod_backup_path.is_file() {
                    let _ = std::fs::rename(&mod_backup_path, &dst_scs);
                } else {
                    let _ = std::fs::remove_file(&dst_scs);
                    let _ = std::fs::remove_file(&mod_backup_path);
                }
                return Err(json_err(
                    StatusCode::CONFLICT,
                    format!(
                        "Failed to publish profile directory '{}' (existing profile conflict or lock): {e}",
                        profile_name
                    ),
                ));
            }
            let _ = std::fs::remove_file(&mod_backup_path);

            Ok((profile_name, profile_dir, dst_scs, map_module, false))
        })
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Profile worker panicked"))??;

    let msg = if preserved_existing {
        format!(
            "Career profile '{}' already exists (preserved existing progress & saves); updated {} mod.",
            profile_name,
            game.to_uppercase()
        )
    } else {
        format!(
            "Created local {} career profile '{}' (Steam Cloud OFF, module {}) & installed mod.",
            game.to_uppercase(),
            profile_name,
            map_module
        )
    };

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: msg,
        data: Some(serde_json::json!({
            "profile_name": profile_name,
            "profile_dir": profile_dir.to_string_lossy(),
            "mod_path": dst_scs.to_string_lossy(),
            "map_module": map_module,
            "preserved_existing": preserved_existing,
        })),
    }))
}

async fn launch_ets2_editor(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let id_clone = id.clone();
    let dlc_clone = q.dlc_mode.clone();
    let perf_clone = q.perf_tier.clone();
    let budget_opt = q.building_budget;
    let docs_override = state.documents_dir_override.clone();

    let ets2_exe = tokio::task::spawn_blocking(move || {
        let (src_scs, expected_sha) = verify_scs_artifact_for_game(
            &export_dir,
            &id_clone,
            game,
            dlc_clone.as_deref(),
            perf_clone.as_deref(),
            budget_opt,
        )?;
        let _dest_guard = destination_mod_lock().lock().map_err(|_| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Destination lock poisoned",
            )
        })?;
        let docs = resolve_documents_dir_opt(docs_override.as_deref())?;
        let game_folder = if game == "ats" {
            "American Truck Simulator"
        } else {
            "Euro Truck Simulator 2"
        };
        let mod_dir = docs.join(game_folder).join("mod");
        ensure_dir_chain_no_reparse(&docs, &mod_dir)?;
        let _ = install_verified_scs_atomic(&src_scs, &expected_sha, &mod_dir, &id_clone, game)?;

        let exe = find_steam_game_exe(game).ok_or_else(|| {
            json_err(
                StatusCode::NOT_FOUND,
                format!(
                    "{} executable not found across Steam libraries",
                    game.to_uppercase()
                ),
            )
        })?;
        Ok::<PathBuf, (StatusCode, Json<PluginEvent>)>(exe)
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Launch worker panicked"))??;

    let mut cmd = std::process::Command::new(&ets2_exe);
    if let Some(parent) = ets2_exe.parent() {
        cmd.current_dir(parent);
    }
    cmd.args(["-noworkshop", "-nointro", "-edit", &id])
        .spawn()
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Launched {} Editor for {id}", game.to_uppercase()),
        data: None,
    }))
}

static EDITOR_VALIDATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct ChildKillGuard(Option<std::process::Child>);

impl ChildKillGuard {
    fn terminate(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(80)),
                }
            }
        }
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn log_contains_marker_bounded(
    path: &std::path::Path,
    marker: &str,
    max_bytes: usize,
) -> (bool, bool) {
    let Ok(mut f) = std::fs::File::open(path) else {
        return (false, false);
    };
    let mut buf = Vec::new();
    let mut handle = f.by_ref().take((max_bytes + 1) as u64);
    if handle.read_to_end(&mut buf).is_err() {
        return (false, false);
    }
    let exceeded = buf.len() > max_bytes;
    if exceeded {
        buf.truncate(max_bytes);
    }
    let text = String::from_utf8_lossy(&buf);
    (text.contains(marker), exceeded)
}

async fn validate_ets2_editor_oneshot(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let lock_key = active_build_key(&id);
    let proj_guard = {
        let mut map = state
            .active_builds
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Build lock poisoned"))?;
        if map.contains_key(&lock_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!("Project '{id}' is currently busy with a build, delete, or validation"),
            ));
        }
        map.insert(lock_key.clone(), Arc::new(AtomicBool::new(false)));
        ActiveBuildGuard {
            builds: state.active_builds.clone(),
            key: lock_key,
        }
    };
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let id_clone = id.clone();
    let dlc_clone = q.dlc_mode.clone();
    let perf_clone = q.perf_tier.clone();
    let budget_opt = q.building_budget;

    let ev = tokio::task::spawn_blocking(
        move || -> Result<PluginEvent, (StatusCode, Json<PluginEvent>)> {
            let _proj_guard = proj_guard;
            let editor_lock = EDITOR_VALIDATION_LOCK.get_or_init(|| Mutex::new(()));
            let _editor_guard = editor_lock.try_lock().map_err(|_| {
                json_err(
                    StatusCode::CONFLICT,
                    "Another ETS2/ATS Map Editor validation is already running; wait for it to finish.",
                )
            })?;

            let (src_scs, expected_sha) = verify_scs_artifact_for_game(
                &export_dir,
                &id_clone,
                game,
                dlc_clone.as_deref(),
                perf_clone.as_deref(),
                budget_opt,
            )?;
            let game_folder = if game == "ats" {
                "American Truck Simulator"
            } else {
                "Euro Truck Simulator 2"
            };

            let exe = find_steam_game_exe(game).ok_or_else(|| {
                json_err(
                    StatusCode::NOT_FOUND,
                    format!(
                        "{} executable not found across Steam libraries",
                        game.to_uppercase()
                    ),
                )
            })?;

            // Run native editor in an exclusively created RAII TempDir so the user's real profiles are never touched
            // and cleanup + child termination are guaranteed on every error or unwind!
            let iso_tmp = tempfile::Builder::new()
                .prefix(&format!("wf_edit_{id_clone}_"))
                .tempdir()
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
            let iso_home = iso_tmp.path();
            let iso_game_home = iso_home.join(game_folder);
            let iso_mod_dir = iso_game_home.join("mod");
            let _ = install_verified_scs_atomic(
                &src_scs,
                &expected_sha,
                &iso_mod_dir,
                &id_clone,
                game,
            )?;

            let log_path = iso_game_home.join("editor.log.txt");
            let mut cmd = std::process::Command::new(&exe);
            if let Some(parent) = exe.parent() {
                cmd.current_dir(parent);
            }
            cmd.env(
                "SteamAppId",
                if game == "ats" { "270880" } else { "227300" },
            );
            cmd.args([
                "-homedir",
                &iso_home.to_string_lossy(),
                "-noworkshop",
                "-nointro",
                "-windowed",
                "-unlimitedlog",
                "-edit",
                &id_clone,
            ]);
            let child = cmd.spawn().map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to start editor: {e}"),
                )
            })?;
            let mut child_guard = ChildKillGuard(Some(child));

            const MAX_LOG_BYTES: usize = 16 * 1024 * 1024;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(65);
            while std::time::Instant::now() < deadline {
                if let Some(ref mut ch) = child_guard.0
                    && let Ok(Some(_)) = ch.try_wait()
                {
                    break;
                }
                let (loaded, exceeded) =
                    log_contains_marker_bounded(&log_path, "Map loaded", MAX_LOG_BYTES);
                if loaded {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    break;
                }
                if exceeded {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(600));
            }
            child_guard.terminate();

            // Re-verify artifact SHA-256 right before persisting validation evidence
            let cur_sha = compute_file_sha256(&src_scs)?;
            if cur_sha != expected_sha {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    "Exported archive changed while editor validation was running; rerun validation.",
                ));
            }

            let out_str = export_dir.to_string_lossy().to_string();
            let log_str = log_path.to_string_lossy().to_string();
            run_plugin_command_structured(
                &plugin,
                "verify-log",
                &[
                    "--log", &log_str, "--out", &out_str, "--name", &id_clone, "--game", game,
                ],
            )
            .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))
        },
    )
    .await
    .map_err(|_| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Editor validation worker panicked",
        )
    })??;

    Ok(Json(ev))
}

async fn export_haulpack(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = parse_game_target(&q.game)?;
    let proj_dir = state.workspace_root.join("projects").join(&id);
    let export_dir = proj_dir.join("export");
    let meta_path = export_dir.join(format!("{id}_{game}.scs.meta.json"));
    if !meta_path.is_file() {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            format!(
                "No {} export receipt found for '{}'. Export for {} first.",
                game.to_uppercase(),
                id,
                game.to_uppercase()
            ),
        ));
    }
    let meta_text = std::fs::read_to_string(&meta_path)
        .map_err(|e| json_err(StatusCode::CONFLICT, format!("Failed to read meta: {e}")))?;
    let meta_val: serde_json::Value = serde_json::from_str(&meta_text)
        .map_err(|e| json_err(StatusCode::CONFLICT, format!("Invalid meta JSON: {e}")))?;
    let sha = meta_val
        .get("sha256")
        .and_then(|v| v.as_str())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| json_err(StatusCode::CONFLICT, "Missing valid sha256 in export meta"))?
        .to_ascii_lowercase();

    let display_name = std::fs::read_to_string(proj_dir.join("project.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("selection_name")
                .and_then(|s| s.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| id.clone());
    let package_id = format!("{id}_{game}");
    let exporter_version = meta_val
        .get("exporter_version")
        .and_then(|v| v.as_str())
        .unwrap_or("0.4.0");
    let fingerprint = format!("sha256:{sha}");
    let pack_title = format!("WorldForge ({}): {display_name}", game.to_uppercase());
    let haulpack = serde_json::json!({
        "name": pack_title,
        "game": game,
        "description": format!("Generated by WorldForge Studio v{exporter_version}"),
        "items": [
            {
                "packageId": package_id,
                "displayName": pack_title,
                "enabled": true,
                "source": "local",
                "version": exporter_version,
                "contentFingerprint": fingerprint,
                "mpOptional": false
            }
        ]
    });
    let json_text = serde_json::to_string_pretty(&haulpack).unwrap_or_default();
    let out_path = export_dir.join(format!("{package_id}.haulpack.json"));
    std::fs::create_dir_all(&export_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    std::fs::write(&out_path, &json_text)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Generated HaulPack manifest at {}", out_path.display()),
        data: Some(serde_json::json!({
            "path": out_path.to_string_lossy().to_string(),
            "package_id": package_id,
            "json": json_text,
            "manifest": haulpack
        })),
    }))
}

async fn preview_world_glb(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, StatusCode> {
    if !is_safe_segment(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let preview_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("preview");
    let out_glb = preview_dir.join("world.glb");

    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        std::fs::create_dir_all(&preview_dir)?;
        let manifest = read_manifest(&ir_root)?;
        let mut h = Sha256::new();
        h.update(b"world-glb-v0.11.0");
        for tid in &manifest.tiles {
            h.update(tid.as_bytes());
            if let Ok(th) =
                std::fs::read_to_string(ir_root.join("tiles").join(tid).join(".tile_hash"))
            {
                h.update(th.as_bytes());
            }
        }
        let combined_hash = hex::encode(h.finalize());
        let hash_out = preview_dir.join("world.glb.hash");
        if out_glb.is_file()
            && std::fs::read_to_string(&hash_out).ok().as_deref() == Some(combined_hash.as_str())
        {
            return Ok(std::fs::read(&out_glb)?);
        }

        let (glb, attribution) = export_stitched_world_glb_bytes(
            &ir_root,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )?;
        let mut rand_bytes = [0u8; 6];
        let _ = getrandom::fill(&mut rand_bytes);
        let tmp_glb = preview_dir.join(format!("world.{}.tmp.glb", hex::encode(rand_bytes)));
        std::fs::write(&tmp_glb, &glb)?;
        std::fs::rename(&tmp_glb, &out_glb)?;
        let _ = std::fs::write(preview_dir.join("ATTRIBUTION.txt"), attribution);
        let _ = std::fs::write(&hash_out, combined_hash);
        Ok(glb)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok((
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("model/gltf-binary"),
        )],
        bytes,
    ))
}

async fn preview_glb(
    State(state): State<AppState>,
    Path((id, tile_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, StatusCode> {
    if !is_safe_segment(&id) || !is_safe_segment(&tile_id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let preview_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("preview");
    let out_glb = preview_dir.join(format!("{tile_id}.glb"));

    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        std::fs::create_dir_all(&preview_dir)?;
        let hash_out = preview_dir.join(format!("{tile_id}.glb.hash"));
        let tile_hash_path = ir_root.join("tiles").join(&tile_id).join(".tile_hash");
        let cur_hash = std::fs::read_to_string(&tile_hash_path).ok();
        if let Some(ref ch) = cur_hash
            && out_glb.is_file()
            && std::fs::read_to_string(&hash_out).ok().as_deref() == Some(ch.as_str())
        {
            return Ok(std::fs::read(&out_glb)?);
        }

        let mut rand_bytes = [0u8; 6];
        let _ = getrandom::fill(&mut rand_bytes);
        let nonce = hex::encode(rand_bytes);
        let tmp_glb = preview_dir.join(format!("{tile_id}.{nonce}.tmp.glb"));
        export_tile_glb(
            &ir_root,
            &tile_id,
            &tmp_glb,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )?;
        let data = std::fs::read(&tmp_glb)?;
        std::fs::rename(&tmp_glb, &out_glb)?;
        if let Some(ch) = cur_hash {
            let _ = std::fs::write(&hash_out, ch);
        }
        Ok(data)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok((
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("model/gltf-binary"),
        )],
        bytes,
    ))
}

async fn job_ws(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Query(auth): Query<WsAuthQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if let Some(expected) = state.auth_token.as_deref() {
        let provided = auth.token.as_deref().unwrap_or("");
        if !ct_eq(provided, expected) {
            return (StatusCode::UNAUTHORIZED, "Missing or invalid WS token").into_response();
        }
    }
    let mut rx = state.progress_tx.subscribe();
    ws.on_upgrade(move |mut socket| async move {
        let _ = socket
            .send(axum::extract::ws::Message::Text("connected".into()))
            .await;
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if job_id != "default"
                        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&msg)
                        && val.get("project_id").and_then(|v| v.as_str()) != Some(job_id.as_str())
                    {
                        continue;
                    }
                    if socket
                        .send(axum::extract::ws::Message::Text(msg.into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::{
        compute_grid_slice, inject_token_meta, is_allowed_local_origin,
        parse_steam_library_folders_vdf,
    };

    #[test]
    fn cors_allows_only_exact_bound_origin_and_tauri() {
        let bound = Some("http://127.0.0.1:4173");
        assert!(is_allowed_local_origin("http://127.0.0.1:4173", bound));
        assert!(is_allowed_local_origin("tauri://localhost", bound));
        assert!(is_allowed_local_origin("http://tauri.localhost", bound));
        assert!(is_allowed_local_origin("https://tauri.localhost", bound));

        // Rogue other localhost ports must be rejected!
        assert!(!is_allowed_local_origin("http://127.0.0.1:9999", bound));
        assert!(!is_allowed_local_origin("http://localhost:5173", bound));
        assert!(!is_allowed_local_origin("http://localhost.evil.com", bound));
        assert!(!is_allowed_local_origin(
            "http://127.0.0.1.attacker.tld",
            bound
        ));
        assert!(!is_allowed_local_origin("https://example.com", bound));
        assert!(!is_allowed_local_origin("", bound));
    }

    #[test]
    fn inject_token_meta_places_tag_inside_head() {
        let html = "<!doctype html><html><head><title>WF</title></head><body></body></html>";
        let out = inject_token_meta(html, Some("abc123"));
        assert!(out.contains(r#"<meta name="wf-token" content="abc123" /></head>"#));
    }

    #[test]
    fn parses_steam_libraryfolders_vdf() {
        let vdf = r#"
        "libraryfolders"
        {
            "0" { "path" "C:\\Program Files (x86)\\Steam" }
            "1" { "path" "D:\\SteamLibrary" }
        }"#;
        let libs = parse_steam_library_folders_vdf(vdf);
        assert_eq!(libs.len(), 2);
        assert!(libs[1].to_string_lossy().contains("SteamLibrary"));
    }

    #[test]
    fn grid_slice_uses_full_budget_on_strip_selections() {
        assert_eq!(compute_grid_slice(1, 8, 4), (1, 4));
        assert_eq!(compute_grid_slice(8, 1, 4), (4, 1));
        assert_eq!(compute_grid_slice(10, 10, 4), (2, 2));
        assert_eq!(compute_grid_slice(2, 3, 16), (2, 3));
    }

    #[test]
    fn validate_pbf_path_rejects_unc_and_wrong_extension() {
        use super::validate_pbf_path;
        assert!(validate_pbf_path(r"\\evil-server\share\map.osm.pbf").is_err());
        assert!(validate_pbf_path(r"\\?\UNC\evil-server\share\map.osm.pbf").is_err());
        assert!(validate_pbf_path("//evil-server/share/map.osm.pbf").is_err());
        assert!(validate_pbf_path(r"\??\C:\map.osm.pbf").is_err());
        let dir = tempfile::tempdir().unwrap();
        let bad_ext = dir.path().join("notes.txt");
        std::fs::write(&bad_ext, "hi").unwrap();
        assert!(validate_pbf_path(&bad_ext.to_string_lossy()).is_err());
        let good = dir.path().join("region.osm.pbf");
        std::fs::write(&good, b"pbf").unwrap();
        assert!(validate_pbf_path(&good.to_string_lossy()).is_ok());

        #[cfg(windows)]
        {
            let link = dir.path().join("alias.osm.pbf");
            if std::os::windows::fs::symlink_file(&bad_ext, &link).is_ok() {
                assert!(
                    validate_pbf_path(&link.to_string_lossy()).is_err(),
                    "symlink pointing to non-pbf file must be rejected"
                );
            }
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("alias.osm.pbf");
            std::os::unix::fs::symlink(&bad_ext, &link).unwrap();
            assert!(
                validate_pbf_path(&link.to_string_lossy()).is_err(),
                "symlink pointing to non-pbf file must be rejected"
            );
        }
    }

    #[test]
    fn active_build_key_normalizes_case_on_windows() {
        use super::active_build_key;
        #[cfg(windows)]
        assert_eq!(active_build_key("Demo"), active_build_key("demo"));
        #[cfg(not(windows))]
        assert_ne!(active_build_key("Demo"), active_build_key("demo"));
    }

    #[test]
    fn clip_polygon_to_box_rejects_disjoint_triangle_and_clips_overlap() {
        use super::{clip_polygon_to_box, mix_fragment_id, polygon_area_abs};
        // Triangle whose bbox overlaps [0,100]x[0,100] at the corner without actually intersecting the tile!
        let disjoint = [[-20.0, 80.0], [20.0, 120.0], [-20.0, 120.0]];
        let clipped_none = clip_polygon_to_box(&disjoint, 0.0, 100.0, 0.0, 100.0);
        assert!(
            clipped_none.len() < 3 || polygon_area_abs(&clipped_none) < 1e-6,
            "disjoint corner triangle must not fabricate polygon inside tile"
        );

        // Square straddling eastern tile boundary clips cleanly to exact 50x40=2000 m² rectangle
        let straddle = [[50.0, 20.0], [150.0, 20.0], [150.0, 60.0], [50.0, 60.0]];
        let clipped = clip_polygon_to_box(&straddle, 0.0, 100.0, 0.0, 100.0);
        assert_eq!(clipped.len(), 4);
        assert!((polygon_area_abs(&clipped) - 2000.0).abs() < 1e-3);

        // Fragment ID mixing avoids (0,0,1) vs (0,1,0) XOR collisions
        assert_ne!(mix_fragment_id(42, 0, 0, 1), mix_fragment_id(42, 0, 1, 0));
    }

    #[test]
    fn route_corridor_selects_only_intersected_tiles_and_csp_allows_satellite() {
        use super::{STUDIO_CSP_HEADER, select_corridor_tiles};
        use wf_ir::schema::ScaleMode;
        // Diagonal 20km x 20km route (~5x5 = 25 bbox tiles) should only build ~8-11 corridor tiles!
        let wps = [
            [40.7000, -74.0100],
            [40.7600, -73.9400],
            [40.8200, -73.8700],
        ];
        let (tiles, total, bbox) = select_corridor_tiles(&wps, ScaleMode::OneToOne, 16).unwrap();
        assert!(
            tiles.len() >= 3 && tiles.len() <= 14,
            "expected tight corridor tiles, got {}",
            tiles.len()
        );
        assert_eq!(tiles.len(), total);
        assert!(bbox[0] < 40.70 && bbox[2] > 40.82);
        assert!(STUDIO_CSP_HEADER.contains("https://tiles.maps.eox.at"));
        assert!(STUDIO_CSP_HEADER.contains("https://server.arcgisonline.com"));
        // P1-3: malformed / oversized route_waypoints must be explicitly rejected (never silently dropped)
        assert!(select_corridor_tiles(&[[40.7, -74.0]], ScaleMode::OneToOne, 4).is_err());
        assert!(
            select_corridor_tiles(&[[f64::NAN, -74.0], [40.8, -73.9]], ScaleMode::OneToOne, 4)
                .is_err()
        );
        let too_many = vec![[40.7, -74.0]; 600];
        assert!(select_corridor_tiles(&too_many, ScaleMode::OneToOne, 4).is_err());
        // P1-2: budgeted slice must produce a tight envelope smaller than full route span
        let (sliced, full_cnt, slice_bbox) =
            select_corridor_tiles(&wps, ScaleMode::OneToOne, 2).unwrap();
        assert_eq!(sliced.len(), 2);
        assert!(full_cnt > 2);
        assert!(
            slice_bbox[2] < 40.82,
            "budgeted corridor bbox must stay tight to selected tiles"
        );
    }

    #[test]
    fn parse_tile_id_strict_rejects_negative_zero_and_malformed_ids() {
        use super::parse_tile_id_strict;
        assert_eq!(parse_tile_id_strict("t+0000+0000"), Some((0, 0)));
        assert_eq!(parse_tile_id_strict("t-0001+0042"), Some((-1, 42)));
        assert_eq!(parse_tile_id_strict("t-0000+0000"), None);
        assert_eq!(parse_tile_id_strict("t+0000-0000"), None);
        assert_eq!(parse_tile_id_strict("t-0000-0000"), None);
        assert_eq!(parse_tile_id_strict("../t+0000+0000"), None);
    }

    #[tokio::test]
    async fn preview_blocking_permit_survives_request_cancellation_and_bounds_active_workers() {
        use super::spawn_preview_blocking;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        let sem = Arc::new(tokio::sync::Semaphore::new(4));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));

        // 1. Spawn 4 callers that acquire all 4 permits and block inside spawn_blocking
        let mut first_batch = Vec::new();
        for _ in 0..4 {
            let sem_c = sem.clone();
            let active_c = active.clone();
            let max_c = max_active.clone();
            let entered_c = entered.clone();
            let rel_c = release.clone();
            first_batch.push(tokio::spawn(async move {
                spawn_preview_blocking(sem_c, "worker panicked", move || {
                    let cur = active_c.fetch_add(1, Ordering::SeqCst) + 1;
                    max_c.fetch_max(cur, Ordering::SeqCst);
                    entered_c.fetch_add(1, Ordering::SeqCst);
                    while !rel_c.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    active_c.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .await
            }));
        }

        // Wait until all 4 blocking workers are actively running
        for _ in 0..200 {
            if entered.load(Ordering::SeqCst) == 4 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(entered.load(Ordering::SeqCst), 4);
        assert_eq!(sem.available_permits(), 0);

        // 2. Abort all 4 HTTP caller tasks while their blocking workers are still running!
        for h in first_batch {
            h.abort();
            let _ = h.await;
        }
        // Permits MUST still be held by the running blocking workers (0 available!)
        assert_eq!(
            sem.available_permits(),
            0,
            "cancelling caller futures must not release semaphore permits while workers still run"
        );

        // 3. Launch 4 more callers; NONE may enter until the first batch finishes!
        let mut second_batch = Vec::new();
        for _ in 0..4 {
            let sem_c = sem.clone();
            let active_c = active.clone();
            let max_c = max_active.clone();
            let entered_c = entered.clone();
            second_batch.push(tokio::spawn(async move {
                spawn_preview_blocking(sem_c, "worker panicked", move || {
                    let cur = active_c.fetch_add(1, Ordering::SeqCst) + 1;
                    max_c.fetch_max(cur, Ordering::SeqCst);
                    entered_c.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    active_c.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .await
            }));
        }

        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        assert_eq!(
            entered.load(Ordering::SeqCst),
            4,
            "second batch must stay blocked while cancelled batch workers still run"
        );
        assert_eq!(max_active.load(Ordering::SeqCst), 4);

        // 4. Release first batch; second batch completes and never exceeds 4 active workers!
        release.store(true, Ordering::SeqCst);
        for h in second_batch {
            h.await.unwrap().unwrap();
        }
        assert_eq!(entered.load(Ordering::SeqCst), 8);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(max_active.load(Ordering::SeqCst), 4);
        assert_eq!(sem.available_permits(), 4);
    }
}
