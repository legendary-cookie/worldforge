use crate::plugin::{PluginEvent, PluginManifest, PluginRegistry, run_plugin_command};
use axum::extract::{Path, Query, State, ws::WebSocketUpgrade};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use wf_compiler::pipeline::{TileInput, compile_tiles_parallel};
use wf_export_gltf::{GlbExportOptions, LodLevel, export_tile_glb};
use wf_exporters::{export_beamng_zip, export_fs25_zip, export_minecraft_zip};
use wf_ir::projection::{LocalProjector, TileCoord};
use wf_ir::schema::{
    AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
    TileVectors, WorldManifest,
};
use wf_sources::cache::DiskCache;
use wf_sources::elevation::{
    ElevationCascade, FlatZeroProvider, TerrariumHttpProvider, sample_elevation_grid_tracked,
};
use wf_sources::enrichers::AttributionCollector;
use wf_sources::osm::{
    download_geofabrik_pbf, fetch_osm_bbox, rasterize_landcover_from_vectors, read_osm_pbf_bbox,
};

#[derive(Clone)]
pub struct AppState {
    pub workspace_root: PathBuf,
    pub ui_dist_dir: PathBuf,
    pub registry: Arc<PluginRegistry>,
    pub progress_tx: broadcast::Sender<String>,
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

fn normalize_game_target(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("ats") {
        "ats"
    } else {
        "ets2"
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

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
}

fn is_allowed_local_origin(origin: &str) -> bool {
    if matches!(
        origin,
        "tauri://localhost"
            | "http://tauri.localhost"
            | "https://tauri.localhost"
            | "http://localhost"
            | "http://127.0.0.1"
    ) {
        return true;
    }
    if let Some(port_str) = origin
        .strip_prefix("http://localhost:")
        .or_else(|| origin.strip_prefix("http://127.0.0.1:"))
    {
        return !port_str.is_empty() && port_str.parse::<u16>().is_ok();
    }
    false
}

pub fn build_router(state: AppState) -> Router {
    let ui_dist = state.ui_dist_dir.clone();
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/atlas/search", get(atlas_search))
        .route("/api/sources/geofabrik", post(fetch_geofabrik))
        .route("/api/dialog/pick-pbf", post(pick_pbf_dialog))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", post(create_project))
        .route("/api/projects/{id}/build", post(build_project))
        .route("/api/projects/{id}/export", post(export_project))
        .route("/api/projects/{id}/open-export", post(open_export_folder))
        .route("/api/projects/{id}/install-ets2", post(install_ets2_mod))
        .route(
            "/api/projects/{id}/launch-ets2-editor",
            post(launch_ets2_editor),
        )
        .route(
            "/api/projects/{id}/tiles/{tile_id}/preview.glb",
            get(preview_glb),
        )
        .route("/api/jobs/{job_id}/ws", get(job_ws))
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
                    is_allowed_local_origin(origin.to_str().unwrap_or(""))
                }))
                .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
                .allow_headers([header::CONTENT_TYPE]),
        )
        .with_state(state);

    if ui_dist.exists() {
        let index = ui_dist.join("index.html");
        router = router
            .fallback_service(ServeDir::new(ui_dist).not_found_service(ServeFile::new(index)));
    }
    router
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
        .user_agent("WorldForge/0.1 (+https://github.com/worldforge)")
        .timeout(std::time::Duration::from_secs(12))
        .build()
    else {
        return Json(Vec::new());
    };

    let Ok(resp) = client
        .get("https://nominatim.openstreetmap.org/search")
        .query(&[
            ("format", "jsonv2"),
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
            let geojson = item.get("geojson").cloned();
            Some(AtlasSearchResult {
                name,
                display_name,
                scope,
                country_code: None,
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
        let out = tokio::task::spawn_blocking(|| {
            std::process::Command::new("powershell")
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
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, format!("Unknown plugin: {id}")))?;
    let game_target = normalize_game_target(&q.game);
    let args: Vec<&str> = if id == "scs" {
        vec!["--game", game_target]
    } else {
        vec![]
    };
    let ev = run_plugin_command(plugin, "probe", &args)
        .map_err(|e| json_err(StatusCode::BAD_GATEWAY, format!("{e}")))?;
    Ok(Json(ev))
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
    let _ = state.progress_tx.send(format!("Starting build for {id}"));

    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let tiles_root = ir_root.join("tiles");

    let max_tiles = req.max_tiles.unwrap_or(4).clamp(1, 64);
    let (tile_ids, total_estimated_tiles) = if let Some([south, west, north, east]) = req.bbox {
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
        (ids, total)
    } else {
        (vec!["t+0000+0000".to_string()], 1)
    };

    let selection_name = req.selection_name.clone().unwrap_or_else(|| id.clone());
    let dem_res: u32 = match req.preset {
        DataPreset::Fast => 64,
        DataPreset::Balanced => 96,
        DataPreset::Ultra => 128,
    };

    let mut used_live_osm = false;
    let mut used_live_dem = false;
    let mut fallback_reason: Option<String> = None;
    let mut failed_tiles: Vec<String> = Vec::new();
    let mut built_bbox: Option<[f64; 4]> = req.bbox;
    let inputs: Vec<TileInput> = if req.offline_demo {
        let _ = state.progress_tx.send(format!(
            "Generating {} ({} tile(s), offline demo, {:?} preset)...",
            selection_name,
            tile_ids.len(),
            req.preset
        ));
        let demo_grid = match req.preset {
            DataPreset::Fast => 12,
            DataPreset::Balanced => 16,
            DataPreset::Ultra => 24,
        };
        let (base_rasters, base_vectors) = build_demo_tile_data(demo_grid);
        tile_ids
            .iter()
            .map(|tid| TileInput {
                tile_id: tid.clone(),
                rasters: base_rasters.clone(),
                vectors: base_vectors.clone(),
            })
            .collect()
    } else {
        let _ = state.progress_tx.send(format!(
            "Fetching OSM + Terrarium DEM ({dem_res}×{dem_res}) for {}...",
            selection_name
        ));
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
        let total_span_lon = (f64::from(side_cols) * tile_span_m)
            / (111_320.0 * req.origin_lat.to_radians().cos().max(0.1));
        let (south, west) = if let Some([bs, bw, bn, be]) = req.bbox
            && (bn - bs).abs() <= total_span_lat * 1.15
            && (be - bw).abs() <= total_span_lon * 1.15
        {
            (bs.clamp(-85.0, 85.0), bw.clamp(-180.0, 180.0))
        } else {
            (
                (req.origin_lat - total_span_lat * 0.5).clamp(-85.0, 85.0),
                (req.origin_lon - total_span_lon * 0.5).clamp(-180.0, 180.0),
            )
        };

        let proj = LocalProjector::new(south, west);
        let (proj_north, proj_east) = proj.unproject(
            f64::from(side_cols) * tile_span_m,
            f64::from(side_rows) * tile_span_m,
        );
        let (north, east) = if let Some([_bs, _bw, bn, be]) = req.bbox {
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
        let mut raw_vectors = if let Some(pbf_str) =
            req.pbf_path.as_deref().filter(|s| !s.trim().is_empty())
        {
            let pbf_file = PathBuf::from(pbf_str);
            if !pbf_file.exists() {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!("Local .osm.pbf file not found: {pbf_str}"),
                ));
            }
            let proj_copy = proj;
            let _ = state
                .progress_tx
                .send(format!("Reading local .osm.pbf for {selection_name}..."));
            match tokio::task::spawn_blocking(move || {
                read_osm_pbf_bbox(&pbf_file, &proj_copy, south, west, north, east)
            })
            .await
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF worker panicked"))?
            {
                Ok(v) => {
                    if v.roads.is_empty() && v.buildings.is_empty() {
                        return Err(json_err(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            format!(
                                "Local PBF '{}' contains 0 roads and 0 buildings for '{}'. It likely covers a different region — clear the PBF path or download the matching country extract.",
                                pbf_str, selection_name
                            ),
                        ));
                    }
                    used_live_osm = true;
                    v
                }
                Err(e) => {
                    return Err(json_err(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        format!("Failed to read local .osm.pbf '{pbf_str}': {e}"),
                    ));
                }
            }
        } else if span_deg > 0.35 {
            let mut merged = TileVectors::default();
            for tid in &tile_ids {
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
                let _ = state
                    .progress_tx
                    .send(format!("Fetching OSM tile {tid} for {selection_name}..."));
                match fetch_osm_bbox(ts, tw, tn, te, &cache, &proj).await {
                    Ok(v) => {
                        used_live_osm = true;
                        merged.roads.extend(v.roads);
                        merged.buildings.extend(v.buildings);
                        merged.rails.extend(v.rails);
                        merged.water.extend(v.water);
                        merged.economy_admin.extend(v.economy_admin);
                    }
                    Err(e) => {
                        let msg = format!("Overpass tile {tid} failed: {e}");
                        let _ = state.progress_tx.send(msg.clone());
                        failed_tiles.push(tid.clone());
                        if fallback_reason.is_none() {
                            fallback_reason = Some(msg);
                        }
                    }
                }
            }
            if used_live_osm {
                merged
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
            match fetch_osm_bbox(south, west, north, east, &cache, &proj).await {
                Ok(v) => {
                    used_live_osm = true;
                    v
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
        for tid in &tile_ids {
            let tx = tid
                .get(1..6)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let ty = tid
                .get(6..11)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let (tile_south, tile_west) =
                proj.unproject(f64::from(tx) * tile_span_m, f64::from(ty) * tile_span_m);
            let cache_clone = cache.clone();
            let (elev, tile_used_live_dem) = tokio::task::spawn_blocking(move || {
                let cascade = ElevationCascade::new(vec![
                    Box::new(TerrariumHttpProvider::new(cache_clone, 12)),
                    Box::new(FlatZeroProvider),
                ]);
                sample_elevation_grid_tracked(
                    &cascade,
                    tile_south,
                    tile_west,
                    dem_res,
                    dem_res,
                    tile_span_m,
                )
            })
            .await
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "DEM worker panicked"))?;
            if tile_used_live_dem {
                used_live_dem = true;
            }
            tile_dems.push((tid.clone(), tx, ty, elev));
        }

        let min_elev = tile_dems
            .iter()
            .flat_map(|(_, _, _, e)| e.iter().copied())
            .fold(f32::INFINITY, f32::min);
        let base_elev = if min_elev.is_finite() { min_elev } else { 0.0 };

        let mut built_inputs = Vec::with_capacity(tile_dems.len());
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
                let Some(first) = b.footprint_xy.first() else {
                    continue;
                };
                let b_tx = (first[0] / tile_span_m).floor() as i32;
                let b_ty = (first[1] / tile_span_m).floor() as i32;
                if b_tx != tx || b_ty != ty {
                    continue;
                }
                let mut bf = b.clone();
                for pt in &mut bf.footprint_xy {
                    pt[0] -= min_x;
                    pt[1] = tile_span_m - (pt[1] - min_y);
                }
                let cx = bf.footprint_xy.iter().map(|p| p[0]).sum::<f64>()
                    / (bf.footprint_xy.len().max(1) as f64);
                let cz = bf.footprint_xy.iter().map(|p| p[1]).sum::<f64>()
                    / (bf.footprint_xy.len().max(1) as f64);
                bf.ground_y = sample_grid_elev(&elev, dem_res, dem_res, tile_span_m, cx, cz) as f32;
                tv.buildings.push(bf);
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
                let Some(first) = w.points_xy.first() else {
                    continue;
                };
                let w_tx = (first[0] / tile_span_m).floor() as i32;
                let w_ty = (first[1] / tile_span_m).floor() as i32;
                if w_tx != tx || w_ty != ty {
                    continue;
                }
                let mut wf = w.clone();
                for pt in &mut wf.points_xy {
                    pt[0] -= min_x;
                    pt[1] = tile_span_m - (pt[1] - min_y);
                }
                tv.water.push(wf);
            }

            let landcover =
                rasterize_landcover_from_vectors(&tv, &elev, dem_res, dem_res, tile_span_m);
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
        built_inputs
    };

    let attribution = AttributionCollector::for_actual_sources(
        used_live_osm,
        used_live_dem,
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
        scale: req.scale,
        preset: req.preset,
        tile_size_m: 4000.0,
        tiles: tile_ids.clone(),
        attribution: attribution.clone(),
    };

    let road_count: usize = inputs.iter().map(|t| t.vectors.roads.len()).sum();
    let building_count: usize = inputs.iter().map(|t| t.vectors.buildings.len()).sum();

    let _ = state
        .progress_tx
        .send("Compiling World IR (smoothing, junctions, buildings)...".to_string());
    compile_tiles_parallel(&ir_root, &manifest, inputs).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Compile failed: {e}"),
        )
    })?;

    // Prune stale tiles only AFTER compilation succeeds cleanly
    if tiles_root.exists()
        && let Ok(entries) = std::fs::read_dir(&tiles_root)
    {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && !tile_ids.iter().any(|t| t == name)
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    let _ = state.progress_tx.send(format!("Build complete for {id}"));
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
    if elev.is_empty() || w == 0 || h == 0 {
        return 0.0;
    }
    let px = ((x / tile_size_m) * f64::from(w - 1)).clamp(0.0, f64::from(w - 1)) as usize;
    let py = ((z / tile_size_m) * f64::from(h - 1)).clamp(0.0, f64::from(h - 1)) as usize;
    f64::from(elev[py * (w as usize) + px])
}

fn build_demo_tile_data(grid_size: u32) -> (TileRasters, TileVectors) {
    let w = grid_size.max(4);
    let h = grid_size.max(4);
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
        let bx = 300.0 + (i as f64) * 180.0;
        let by = 450.0 + ((i % 2) as f64) * 140.0;
        buildings.push(BuildingFeature {
            id: (i + 100) as u64,
            height_m: 10.0 + (i as f32) * 2.5,
            ground_y: 0.0,
            floors: 3 + (i as u16 % 4),
            roof_shape: if i % 2 == 0 { "gabled" } else { "flat" }.to_string(),
            roof_color: "#8b4513".to_string(),
            material: "brick".to_string(),
            use_kind: "residential".to_string(),
            landmark: i == 0,
            footprint_xy: vec![
                [bx, by],
                [bx + 45.0, by],
                [bx + 45.0, by + 35.0],
                [bx, by + 35.0],
            ],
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
                    [100.0, 5.0, 200.0],
                    [1800.0, 12.0, 200.0],
                    [3600.0, 15.0, 200.0],
                ],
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
                    [1800.0, 12.0, 50.0],
                    [1800.0, 12.0, 200.0],
                    [1800.0, 14.0, 2400.0],
                ],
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
    let plugin = state.registry.get(&req.plugin_id).ok_or_else(|| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("Unknown exporter plugin: {}", req.plugin_id),
        )
    })?;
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
        match plugin.id.as_str() {
            "beamng" => {
                let out_zip = export_dir.join(format!("{id}_beamng.zip"));
                let summary = export_beamng_zip(&ir_root, &out_zip, &id)
                    .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            "fs25" => {
                let out_zip = export_dir.join(format!("{id}_fs25.zip"));
                let summary = export_fs25_zip(&ir_root, &out_zip, &id)
                    .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            "minecraft" => {
                let out_zip = export_dir.join(format!("{id}_minecraft.zip"));
                let summary = export_minecraft_zip(&ir_root, &out_zip, &id)
                    .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            _ => {
                let out_glb = export_dir.join(format!("{}.glb", req.tile_id));
                export_tile_glb(
                    &ir_root,
                    &req.tile_id,
                    &out_glb,
                    GlbExportOptions {
                        lod: LodLevel::Lod0,
                    },
                )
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
    let game_target = normalize_game_target(&req.game_target);
    let ev = run_plugin_command(
        plugin,
        "export",
        &[
            "--ir",
            &ir_str,
            "--out",
            &out_str,
            "--name",
            &id,
            "--dlc-mode",
            &req.dlc_mode,
            "--perf",
            &req.perf_tier,
            "--game",
            game_target,
        ],
    )
    .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))?;
    let _ = run_plugin_command(
        plugin,
        "verify",
        &["--out", &out_str, "--name", &id, "--game", game_target],
    )
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Verify failed: {e}"),
        )
    })?;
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
    let bytes = std::fs::read(path).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to read {}: {e}", path.display()),
        )
    })?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

fn verify_scs_artifact_for_game(
    export_dir: &std::path::Path,
    id: &str,
    game: &str,
    expected_dlc_mode: Option<&str>,
    expected_perf_tier: Option<&str>,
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

    let raw_bytes = std::fs::read(&scs_path).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Failed to read archive for verification: {e}"),
        )
    })?;
    if raw_bytes.len() < 22 || !raw_bytes.starts_with(b"PK\x03\x04") {
        return Err(json_err(
            StatusCode::CONFLICT,
            "Archive is truncated or not a valid ZIP/.scs package. Re-export before installing.",
        ));
    }
    let actual_sha = hex::encode(Sha256::digest(&raw_bytes));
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

fn install_verified_scs_atomic(
    src_scs: &std::path::Path,
    expected_sha: &str,
    mod_dir: &std::path::Path,
    id: &str,
    game: &str,
) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    std::fs::create_dir_all(mod_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    let dst_scs = mod_dir.join(format!("{id}_{game}.scs"));
    let staged_scs = mod_dir.join(format!("{id}_{game}.scs.tmp"));
    let backup_scs = mod_dir.join(format!("{id}_{game}.scs.bak"));

    std::fs::copy(src_scs, &staged_scs).map_err(|e| {
        let _ = std::fs::remove_file(&staged_scs);
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to stage archive copy: {e}"),
        )
    })?;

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
        std::fs::remove_file(&dst_scs).map_err(|e| {
            let _ = std::fs::remove_file(&staged_scs);
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to replace existing mod: {e}"),
            )
        })?;
    }

    if let Err(e) = std::fs::rename(&staged_scs, &dst_scs) {
        let _ = std::fs::remove_file(&staged_scs);
        if had_existing && backup_scs.exists() {
            let _ = std::fs::copy(&backup_scs, &dst_scs);
        }
        return Err(json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to finalize installed mod (restored backup): {e}"),
        ));
    }

    Ok(dst_scs)
}

async fn install_ets2_mod(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = normalize_game_target(&q.game);
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let (src_scs, expected_sha) = verify_scs_artifact_for_game(
        &export_dir,
        &id,
        game,
        q.dlc_mode.as_deref(),
        q.perf_tier.as_deref(),
    )?;

    let user_profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or_else(|| json_err(StatusCode::INTERNAL_SERVER_ERROR, "USERPROFILE not set"))?;
    let game_folder = if game == "ats" {
        "American Truck Simulator"
    } else {
        "Euro Truck Simulator 2"
    };
    let mod_dir = user_profile.join("Documents").join(game_folder).join("mod");
    let dst_scs = install_verified_scs_atomic(&src_scs, &expected_sha, &mod_dir, &id, game)?;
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

async fn launch_ets2_editor(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GameTargetQuery>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let game = normalize_game_target(&q.game);
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");
    let (src_scs, expected_sha) = verify_scs_artifact_for_game(
        &export_dir,
        &id,
        game,
        q.dlc_mode.as_deref(),
        q.perf_tier.as_deref(),
    )?;

    let user_profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or_else(|| json_err(StatusCode::INTERNAL_SERVER_ERROR, "USERPROFILE not set"))?;
    let is_ats = game == "ats";
    let game_folder = if is_ats {
        "American Truck Simulator"
    } else {
        "Euro Truck Simulator 2"
    };
    let mod_dir = user_profile.join("Documents").join(game_folder).join("mod");
    let _ = install_verified_scs_atomic(&src_scs, &expected_sha, &mod_dir, &id, game)?;

    let ets2_exe = if is_ats {
        PathBuf::from(
            r"C:\Program Files (x86)\Steam\steamapps\common\American Truck Simulator\bin\win_x64\amtrucks.exe",
        )
    } else {
        PathBuf::from(
            r"C:\Program Files (x86)\Steam\steamapps\common\Euro Truck Simulator 2\bin\win_x64\eurotrucks2.exe",
        )
    };
    if !ets2_exe.exists() {
        return Err(json_err(
            StatusCode::NOT_FOUND,
            format!(
                "{} executable not found at {}",
                game.to_uppercase(),
                ets2_exe.display()
            ),
        ));
    }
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
    let out_glb = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("preview")
        .join(format!("{tile_id}.glb"));
    export_tile_glb(
        &ir_root,
        &tile_id,
        &out_glb,
        GlbExportOptions {
            lod: LodLevel::Lod0,
        },
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let bytes = std::fs::read(&out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("model/gltf-binary"),
        )],
        bytes,
    ))
}

async fn job_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    let mut rx = state.progress_tx.subscribe();
    ws.on_upgrade(move |mut socket| async move {
        let _ = socket
            .send(axum::extract::ws::Message::Text("connected".into()))
            .await;
        while let Ok(msg) = rx.recv().await {
            if socket
                .send(axum::extract::ws::Message::Text(msg.into()))
                .await
                .is_err()
            {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{compute_grid_slice, is_allowed_local_origin};

    #[test]
    fn cors_allows_only_exact_local_origins() {
        assert!(is_allowed_local_origin("http://localhost:4173"));
        assert!(is_allowed_local_origin("http://127.0.0.1:5173"));
        assert!(is_allowed_local_origin("http://localhost"));
        assert!(is_allowed_local_origin("http://127.0.0.1"));
        assert!(is_allowed_local_origin("tauri://localhost"));
        assert!(is_allowed_local_origin("http://tauri.localhost"));
        assert!(is_allowed_local_origin("https://tauri.localhost"));

        assert!(!is_allowed_local_origin("http://localhost.evil.com"));
        assert!(!is_allowed_local_origin("http://127.0.0.1.attacker.tld"));
        assert!(!is_allowed_local_origin("http://localhost:notaport"));
        assert!(!is_allowed_local_origin("https://example.com"));
        assert!(!is_allowed_local_origin(""));
    }

    #[test]
    fn grid_slice_uses_full_budget_on_strip_selections() {
        assert_eq!(compute_grid_slice(1, 8, 4), (1, 4));
        assert_eq!(compute_grid_slice(8, 1, 4), (4, 1));
        assert_eq!(compute_grid_slice(10, 10, 4), (2, 2));
        assert_eq!(compute_grid_slice(2, 3, 16), (2, 3));
    }
}
