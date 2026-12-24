use crate::plugin::{PluginEvent, PluginManifest, PluginRegistry, run_plugin_command};
use axum::extract::{Path, Query, Request, State, ws::WebSocketUpgrade};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;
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
    ElevationCascade, FlatZeroProvider, TerrariumHttpProvider, sample_elevation_grid_with_projector,
};
use wf_sources::enrichers::AttributionCollector;
use wf_sources::osm::{
    download_geofabrik_pbf, fetch_osm_bbox, rasterize_landcover_from_vectors, read_osm_pbf_bbox,
    supported_geofabrik_countries,
};

#[derive(Clone)]
pub struct AppState {
    pub workspace_root: PathBuf,
    pub ui_dist_dir: PathBuf,
    pub registry: Arc<PluginRegistry>,
    pub progress_tx: broadcast::Sender<String>,
    pub auth_token: Option<String>,
    pub allowed_origin: Option<String>,
    pub ui_error_html: Option<String>,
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

const STUDIO_CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://tiles.openfreemap.org; connect-src 'self' http://127.0.0.1:* ws://127.0.0.1:* https://tiles.openfreemap.org; worker-src 'self' blob:; font-src 'self' data:;";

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

        // 2. Origin check on POST requests when Origin header is present
        if req.method() == Method::POST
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

        // 3. Session token enforcement on POST, WS, and preview.glb
        let path = req.uri().path();
        if req.method() == Method::POST {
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
        } else if (path.starts_with("/api/jobs/") && path.ends_with("/ws"))
            || path.ends_with("/preview.glb")
        {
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
        .route(
            "/api/sources/geofabrik/supported",
            get(list_supported_geofabrik),
        )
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
                .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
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

        let span_lon_deg = req
            .bbox
            .map(|[_, bw, _, be]| (be - bw).abs())
            .unwrap_or(total_span_lon);
        let proj = LocalProjector::new_for_span(south, west, span_lon_deg);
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
            let mut seen_roads: HashSet<u64> = HashSet::new();
            let mut seen_buildings: HashSet<u64> = HashSet::new();
            let mut seen_rails: HashSet<u64> = HashSet::new();
            let mut seen_water: HashSet<u64> = HashSet::new();
            let mut seen_admin: HashSet<u64> = HashSet::new();
            for (idx, tid) in tile_ids.iter().enumerate() {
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
                let _ = state
                    .progress_tx
                    .send(format!("Fetching OSM tile {tid} for {selection_name}..."));
                match fetch_osm_bbox(ts, tw, tn, te, &cache, &proj).await {
                    Ok(v) => {
                        used_live_osm = true;
                        for r in v.roads {
                            if seen_roads.insert(r.id) {
                                merged.roads.push(r);
                            }
                        }
                        for b in v.buildings {
                            if seen_buildings.insert(b.id) {
                                merged.buildings.push(b);
                            }
                        }
                        for rail in v.rails {
                            if seen_rails.insert(rail.id) {
                                merged.rails.push(rail);
                            }
                        }
                        for w in v.water {
                            if seen_water.insert(w.id) {
                                merged.water.push(w);
                            }
                        }
                        for ea in v.economy_admin {
                            if seen_admin.insert(ea.id) {
                                merged.economy_admin.push(ea);
                            }
                        }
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
            let min_x = f64::from(tx) * tile_span_m;
            let min_y = f64::from(ty) * tile_span_m;
            let proj_copy = proj;
            let cache_clone = cache.clone();
            let (elev, tile_used_live_dem) = tokio::task::spawn_blocking(move || {
                let cascade = ElevationCascade::new(vec![
                    Box::new(TerrariumHttpProvider::new(cache_clone, 12)),
                    Box::new(FlatZeroProvider),
                ]);
                sample_elevation_grid_with_projector(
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
        origin_sw_lat: built_bbox.map(|b| b[0]),
        origin_sw_lon: built_bbox.map(|b| b[1]),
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
    let ir_root_compile = ir_root.clone();
    let manifest_compile = manifest.clone();
    tokio::task::spawn_blocking(move || {
        compile_tiles_parallel(&ir_root_compile, &manifest_compile, inputs)
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Compile worker panicked"))?
    .map_err(|e| {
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
                let out_zip = export_dir.join(format!("{id}_minecraft.zip"));
                let out_clone = out_zip.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    export_minecraft_zip(&ir_root, &out_clone, &id_owned)
                })
                .await
                .map_err(|_| {
                    json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Minecraft worker panicked",
                    )
                })?
                .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
                return Ok(Json(PluginEvent {
                    status: "ok".to_string(),
                    message: format!("Exported {}", out_zip.display()),
                    data: Some(serde_json::to_value(summary).unwrap_or_default()),
                }));
            }
            _ => {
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
    let plugin_export = plugin.clone();
    let ev = tokio::task::spawn_blocking(move || {
        let ev = run_plugin_command(
            &plugin_export,
            "export",
            &[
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
            ],
        )?;
        Ok::<(PluginEvent, String, String), anyhow::Error>((ev, out_str, id_clone))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Plugin export panicked"))?
    .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))?;

    let (export_ev, out_str, id_clone) = ev;
    tokio::task::spawn_blocking(move || {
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
    Ok(Json(export_ev))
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

fn resolve_documents_dir() -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    #[cfg(target_os = "windows")]
    {
        // Prefer Windows Shell Folders Registry (handles OneDrive redirection)
        if let Ok(out) = std::process::Command::new("reg")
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
                        let expanded = if let Ok(up) = std::env::var("USERPROFILE") {
                            raw_val.replace("%USERPROFILE%", &up)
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
        let user_profile = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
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
        if let Ok(out) = std::process::Command::new("reg")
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
    std::fs::create_dir_all(mod_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    let mut rand_bytes = [0u8; 6];
    let _ = getrandom::fill(&mut rand_bytes);
    let nonce = hex::encode(rand_bytes);
    let dst_scs = mod_dir.join(format!("{id}_{game}.scs"));
    let staged_scs = mod_dir.join(format!("{id}_{game}.scs.{nonce}.tmp"));
    let backup_scs = mod_dir.join(format!("{id}_{game}.scs.{nonce}.bak"));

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

    let (dst_scs, expected_sha) = tokio::task::spawn_blocking(move || {
        let (src_scs, expected_sha) = verify_scs_artifact_for_game(
            &export_dir,
            &id_clone,
            game,
            dlc_clone.as_deref(),
            perf_clone.as_deref(),
        )?;
        let docs = resolve_documents_dir()?;
        let game_folder = if game == "ats" {
            "American Truck Simulator"
        } else {
            "Euro Truck Simulator 2"
        };
        let mod_dir = docs.join(game_folder).join("mod");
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

    let ets2_exe = tokio::task::spawn_blocking(move || {
        let (src_scs, expected_sha) = verify_scs_artifact_for_game(
            &export_dir,
            &id_clone,
            game,
            dlc_clone.as_deref(),
            perf_clone.as_deref(),
        )?;
        let docs = resolve_documents_dir()?;
        let game_folder = if game == "ats" {
            "American Truck Simulator"
        } else {
            "Euro Truck Simulator 2"
        };
        let mod_dir = docs.join(game_folder).join("mod");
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
}
