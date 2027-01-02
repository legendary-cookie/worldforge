use crate::atlas19::{
    ATLAS_WORLD_SCALE, ATLAS19_CURATED_REGIONS, Atlas19CoreRecord, Atlas19PartRecord,
    Atlas19Registry, DEFAULT_ATLAS_WORLD, allocate_atlas19_slot, allocate_next_custom_part_tag,
    atlas19_root, canonical_core_archive_base, canonical_core_archive_name,
    canonical_part_archive_base, canonical_part_archive_name, compute_core_input_fingerprint,
    compute_full_rect_sectors_19, compute_local_tile_bounds, infer_continent_from_lat_lon,
    is_core_fresh_for_parts, is_valid_gateway_ferry_token, is_valid_part_tag,
    load_registry_checked as load_atlas19_registry, normalize_atlas_slug,
    preferred_anchor_for_lat_lon, resolve_curated_region_for_origin,
    resolve_registered_part_region, save_registry_atomic as save_atlas19_registry,
};
use crate::plugin::{
    PluginEvent, PluginManifest, PluginRegistry, run_plugin_command, run_plugin_command_structured,
};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State, ws::WebSocketUpgrade};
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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
use wf_ir::projection::{
    LocalProjector, MAX_MERCATOR_LAT_DEG, TileCoord, compute_bbox_projected_grid_bounds,
    parse_tile_id,
};
use wf_ir::schema::{
    AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
    TileVectors, WorldManifest,
};
use wf_sources::aerial::{
    EOX_SENTINEL2_2024_ATTRIBUTION, EOX_SENTINEL2_2024_LICENSE, EoxSentinel2Provider,
    flip_rgba_rows_in_place, select_aerial_zoom,
};
use wf_sources::cache::DiskCache;
use wf_sources::elevation::{
    CopernicusGlo30Provider, ElevationCascade, FlatZeroProvider, TerrariumHttpProvider,
    sample_elevation_grid_with_projector_cancellable, select_terrarium_zoom,
};
use wf_sources::enrichers::AttributionCollector;
use wf_sources::osm::{
    LandcoverPolygon, MAX_PBF_STREAMS, PbfDownloadProgress, PbfStreamOptions, ThroughputMeter,
    compute_eta_seconds, discard_pbf_partial, download_geofabrik_pbf_with_progress,
    fetch_osm_bbox_full, geofabrik_spec_for_key, pbf_cache_paths, pbf_canonical_stem,
    pbf_extract_catalog, rasterize_landcover_with_polygons, read_osm_pbf_streaming,
    read_pbf_cache_metadata, read_pbf_partial_progress, resolve_auto_pbf_streams,
    supported_geofabrik_countries,
};
use wf_sources::pbf_delta::{
    PbfDeltaApplyResult, PbfDeltaCheckResult, apply_pbf_delta_updates, check_pbf_delta_update,
    inspect_pbf_local_replication_info, is_pbf_delta_lock_conflict_error,
    remove_pbf_delta_sidecars,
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

/// Cross-process OS lock protecting a single project's IR across `build_project`,
/// `delete_project`, and `atlas19_export_part` even when two Studio processes share a workspace (P3-P1-04).
struct ProjectOsLock(std::fs::File);

impl ProjectOsLock {
    fn try_acquire(
        workspace_root: &std::path::Path,
        project_id: &str,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        let locks_dir = workspace_root.join("projects").join(".locks");
        ensure_dir_chain_no_reparse(workspace_root, &locks_dir)?;
        std::fs::create_dir_all(&locks_dir)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        ensure_dir_chain_no_reparse(workspace_root, &locks_dir)?;
        let key = active_build_key(project_id);
        let lock_path = locks_dir.join(format!("{key}.lock"));
        if lock_path.symlink_metadata().is_ok() {
            ensure_not_symlink_or_reparse_strict(&lock_path, false)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to open cross-process project lockfile: {e}"),
                )
            })?;
        file.try_lock().map_err(|err| match err {
            std::fs::TryLockError::WouldBlock => json_err(
                StatusCode::CONFLICT,
                format!(
                    "Another WorldForge Studio process is currently building, deleting, or exporting project '{project_id}'; wait for it to finish."
                ),
            ),
            std::fs::TryLockError::Error(io_err) => json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to acquire project OS lock: {io_err}"),
            ),
        })?;
        Ok(Self(file))
    }
}

impl Drop for ProjectOsLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

struct ActiveBuildGuard {
    builds: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    key: String,
    _os_lock: Option<ProjectOsLock>,
}

impl ActiveBuildGuard {
    fn try_acquire(
        builds: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
        workspace_root: &std::path::Path,
        project_id: &str,
        cancel_flag: Arc<AtomicBool>,
        busy_msg: String,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        let key = active_build_key(project_id);
        {
            let mut map = builds
                .lock()
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Build lock poisoned"))?;
            if map.contains_key(&key) {
                return Err(json_err(StatusCode::CONFLICT, busy_msg));
            }
            map.insert(key.clone(), cancel_flag);
        }
        let os_lock = match ProjectOsLock::try_acquire(workspace_root, project_id) {
            Ok(l) => Some(l),
            Err(err) => {
                if let Ok(mut map) = builds.lock() {
                    map.remove(&key);
                }
                return Err(err);
            }
        };
        Ok(Self {
            builds: builds.clone(),
            key,
            _os_lock: os_lock,
        })
    }
}

impl Drop for ActiveBuildGuard {
    fn drop(&mut self) {
        let _ = self._os_lock.take();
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

fn format_eta_short(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{h}h {m:02}m")
    }
}

fn format_speed_short(bps: f64) -> String {
    if !bps.is_finite() || bps <= 0.0 {
        return String::new();
    }
    if bps >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.0} B/s", bps)
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_transfer_progress(
    tx: &broadcast::Sender<String>,
    project_id: &str,
    stage: &str,
    pct: usize,
    message: &str,
    p: PbfDownloadProgress,
) {
    let payload = serde_json::json!({
        "type": "progress",
        "project_id": project_id,
        "stage": stage,
        "current": pct.min(100),
        "total": 100usize,
        "pct": pct.min(100),
        "message": message,
        "downloaded_bytes": p.downloaded_bytes,
        "total_bytes": p.total_bytes,
        "resumed_bytes": p.resumed_bytes,
        "speed_bps": p.speed_bps,
        "eta_seconds": p.eta_seconds,
        "active_streams": p.active_streams,
        "target_streams": p.target_streams,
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
    #[serde(default)]
    pub has_boundary: bool,
    #[serde(default)]
    pub boundary_missing: bool,
    #[serde(default)]
    pub clip_to_boundary: Option<bool>,
    #[serde(default)]
    pub offline_demo: Option<bool>,
    #[serde(default)]
    pub include_non_commercial: Option<bool>,
    #[serde(default)]
    pub attribution: Vec<AttributionEntry>,
    #[serde(default)]
    pub has_non_commercial: bool,
    #[serde(default)]
    pub metadata_consistent: bool,
    #[serde(default)]
    pub pbf_path: Option<String>,
    #[serde(default)]
    pub pbf_generation_key: Option<String>,
    #[serde(default)]
    pub selection_bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub selection_center: Option<[f64; 2]>,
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
    #[serde(default)]
    pub boundary_geojson: Option<serde_json::Value>,
    #[serde(default)]
    pub clip_to_boundary: Option<bool>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pbf_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pbf_generation_key: Option<String>,
}

#[derive(Deserialize)]
pub struct AtlasSearchQuery {
    pub q: String,
}

#[derive(Deserialize)]
pub struct AtlasBoundaryQuery {
    pub q: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub clip_south: Option<f64>,
    #[serde(default)]
    pub clip_west: Option<f64>,
    #[serde(default)]
    pub clip_north: Option<f64>,
    #[serde(default)]
    pub clip_east: Option<f64>,
}

#[derive(Deserialize)]
pub struct AtlasPlanSectorsRequest {
    pub boundary_geojson: serde_json::Value,
    pub anchor_lat: f64,
    pub anchor_lon: f64,
    pub scale: ScaleMode,
    #[serde(default)]
    pub max_tiles: Option<usize>,
}

#[derive(Serialize)]
pub struct AtlasPlanSectorsResponse {
    pub total_land_tiles: usize,
    pub selected_tiles: usize,
    pub is_exact: bool,
    pub tile_ids: Vec<String>,
    pub preview_rects: Vec<[f64; 4]>,
    pub preview_sectors: Vec<Vec<[f64; 4]>>,
    pub query_bbox: [f64; 4],
    pub query_bboxes: Vec<[f64; 4]>,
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
    #[serde(default)]
    pub force_refresh: bool,
    /// Parallel HTTP Range connections (`None` or `0` = Auto: 24 on Planet/S3, 4 on Geofabrik; `1..=100` explicit).
    #[serde(default)]
    pub streams: Option<usize>,
}

#[derive(Deserialize, Default)]
pub struct CancelGeofabrikRequest {
    #[serde(default)]
    pub country_code: Option<String>,
}

#[derive(Deserialize)]
pub struct DiscardPartialRequest {
    pub country_code: String,
}

#[derive(Serialize)]
pub struct GeofabrikResponse {
    pub path: String,
    pub bytes: u64,
    pub cached: bool,
    pub verified_online: bool,
    pub resumed_bytes: u64,
    pub streams_used: usize,
    pub last_modified: Option<String>,
    pub key: String,
    pub label: String,
}

#[derive(Serialize)]
pub struct PbfCatalogEntry {
    pub key: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub canonical_filename: String,
    pub browse_url: &'static str,
    pub approx_mb: u32,
    pub scope: &'static str,
    pub local_path: Option<String>,
    pub local_bytes: Option<u64>,
    pub partial_bytes: Option<u64>,
    pub partial_total_bytes: Option<u64>,
    pub recommended_streams: usize,
    pub last_modified: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct AppUpdateQuery {
    #[serde(default)]
    pub force: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_bytes: Option<u64>,
    pub has_sha256: bool,
    pub in_place_supported: bool,
    pub check_error: Option<String>,
}

#[derive(Serialize)]
pub struct AppUpdateInstallResponse {
    pub version: String,
    pub installer_path: String,
    pub bytes: u64,
    pub sha256: String,
    pub launched: bool,
    pub release_url: String,
}

#[derive(Serialize)]
pub struct PickPbfResponse {
    pub path: Option<String>,
}

fn default_settings_version() -> u32 {
    1
}

fn default_preferred_source_kind() -> String {
    "live".to_string()
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_atlas19_auto_install_map() -> HashMap<String, bool> {
    HashMap::from([("ets2".to_string(), true), ("ats".to_string(), true)])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_settings_version")]
    pub version: u32,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub default_pbf_path: Option<String>,
    #[serde(default)]
    pub saved_pbf_paths: Vec<String>,
    #[serde(default = "default_preferred_source_kind")]
    pub preferred_source_kind: String,
    #[serde(default)]
    pub pbf_streams: usize,
    #[serde(default = "default_game_target")]
    pub game_target: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_atlas19_auto_install_map")]
    pub atlas19_auto_install_by_game: HashMap<String, bool>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: default_settings_version(),
            revision: 0,
            default_pbf_path: None,
            saved_pbf_paths: Vec::new(),
            preferred_source_kind: default_preferred_source_kind(),
            pbf_streams: 0,
            game_target: default_game_target(),
            theme: default_theme(),
            atlas19_auto_install_by_game: default_atlas19_auto_install_map(),
        }
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct UpdateAppSettingsRequest {
    #[serde(default)]
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub default_pbf_path: Option<String>,
    #[serde(default)]
    pub clear_default_pbf_path: Option<bool>,
    #[serde(default)]
    pub saved_pbf_paths: Option<Vec<String>>,
    #[serde(default)]
    pub remove_saved_pbf_path: Option<String>,
    #[serde(default)]
    pub preferred_source_kind: Option<String>,
    #[serde(default)]
    pub pbf_streams: Option<usize>,
    #[serde(default)]
    pub game_target: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub atlas19_auto_install_by_game: Option<HashMap<String, bool>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CachedPbfEntry {
    pub path: String,
    pub filename: String,
    pub bytes: u64,
    pub exists: bool,
    pub in_cache: bool,
    pub base_timestamp_unix: Option<i64>,
    pub replication_supported: bool,
    pub cadence: String,
    pub delta_active: bool,
    pub delta_sequence: Option<u64>,
    pub delta_timestamp_unix: Option<i64>,
    pub delta_applied_diffs: u64,
    pub delta_bytes: u64,
    pub pbf_generation_key: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AppSettingsResponse {
    pub settings: AppSettings,
    pub effective_pbf_path: Option<String>,
    pub saved_pbf_missing: bool,
    pub case_insensitive_paths: bool,
    pub cached_pbfs: Vec<CachedPbfEntry>,
}

#[derive(Debug, Deserialize)]
pub struct PbfDeltaPathRequest {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct PbfDeltaApplyRequest {
    pub path: String,
    #[serde(default)]
    pub op_id: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct PbfDeltaCancelRequest {
    #[serde(default)]
    pub op_id: Option<String>,
    #[serde(default)]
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
const MAX_BUILD_TILES: usize = 4096;
const MAX_LIVE_OVERPASS_TILES: usize = 64;
const MAX_ROUTE_TILES: usize = 512;
const MAX_BOUNDARY_POLYS: usize = 4096;
const MAX_BOUNDARY_VERTS: usize = 250_000;
const MAX_PLANNER_EXACT_CELLS: i64 = 250_000;
const MAX_PLANNER_OPS: usize = 24_000_000;
const MAX_HTTP_BOUNDARY_BYTES: usize = 8 * 1024 * 1024;
const MAX_TERRARIUM_DOWNLOADS_PER_BUILD: usize = 512;
const MAX_AERIAL_DOWNLOADS_PER_BUILD: usize = 256;

type SingleflightOutcome = Result<Vec<u8>, (u16, String)>;
type SingleflightWatch = tokio::sync::watch::Receiver<Option<SingleflightOutcome>>;

static GLOBAL_BUILD_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static PLANNER_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static BOUNDARY_LOOKUP_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static INFLIGHT_BOUNDARY_LOOKUPS: OnceLock<Mutex<HashMap<String, SingleflightWatch>>> =
    OnceLock::new();

/// Shared lease retaining BOTH per-project mutex and global build permit across EVERY blocking
/// worker (planner, PBF, DEM, compile) so disconnected requests can never leak concurrency (P0-C).
struct BuildSlotLease {
    _project: ActiveBuildGuard,
    _global: tokio::sync::OwnedSemaphorePermit,
}

fn global_build_semaphore() -> Arc<tokio::sync::Semaphore> {
    GLOBAL_BUILD_SEMAPHORE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
}

fn planner_semaphore() -> Arc<tokio::sync::Semaphore> {
    PLANNER_SEMAPHORE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone()
}

fn boundary_lookup_semaphore() -> Arc<tokio::sync::Semaphore> {
    BOUNDARY_LOOKUP_SEMAPHORE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone()
}

fn inflight_boundary_lookups() -> &'static Mutex<HashMap<String, SingleflightWatch>> {
    INFLIGHT_BOUNDARY_LOOKUPS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct InflightLookupGuard {
    key: String,
    tx: tokio::sync::watch::Sender<Option<SingleflightOutcome>>,
    published: bool,
}

impl InflightLookupGuard {
    fn publish(&mut self, outcome: SingleflightOutcome) {
        self.published = true;
        let _ = self.tx.send(Some(outcome));
    }
}

impl Drop for InflightLookupGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = inflight_boundary_lookups().lock() {
            map.remove(&self.key);
        }
        if !self.published {
            let _ = self.tx.send(Some(Err((
                StatusCode::BAD_GATEWAY.as_u16(),
                "Upstream lookup cancelled before completion".to_string(),
            ))));
        }
    }
}

/// Shared area-prop classification used consistently by BOTH boundary clipping and tile clipping (P1-F).
fn is_area_prop_kind(kind: &str) -> bool {
    matches!(
        kind,
        "park"
            | "playground"
            | "pitch"
            | "plaza"
            | "parking"
            | "parking_lot"
            | "campus"
            | "beach"
            | "cemetery"
            | "forest"
            | "meadow"
            | "garden"
            | "recreation_ground"
            | "nature_reserve"
            | "industrial"
            | "commercial"
            | "retail"
            | "square"
            | "wood"
            | "sand"
            | "grass"
    )
}

/// Streams an HTTP response body with a strict byte ceiling BEFORE JSON deserialization (P1-10).
async fn read_response_bytes_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Upstream returned HTTP {}", status.as_u16()));
    }
    if let Some(cl) = resp.content_length()
        && cl as usize > max_bytes
    {
        return Err(format!(
            "Upstream response ({cl} bytes) exceeds limit of {max_bytes} bytes"
        ));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading upstream body: {e}"))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "Upstream response exceeded maximum size of {max_bytes} bytes"
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct BoundaryPolygon {
    outer: Vec<[f64; 2]>, // [lon, lat], normalized open ring (>= 3 distinct vertices, non-zero area)
    holes: Vec<Vec<[f64; 2]>>,
    total_ring_verts: usize,
    min_lon: f64,
    min_lat: f64,
    max_lon: f64,
    max_lat: f64,
}

#[derive(Debug, Clone)]
struct PolygonTilePlan {
    tile_ids: Vec<String>,
    total_land_tiles: usize,
    is_exact: bool,
    proj_sw_lat: f64,
    proj_sw_lon: f64,
    proj_span_lon: f64,
    query_bbox: [f64; 4],
    query_bboxes: Vec<[f64; 4]>,
    preview_rects: Vec<[f64; 4]>,
    preview_sectors: Vec<Vec<[f64; 4]>>,
}

fn ring_area_abs(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut acc = 0.0f64;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        acc += (ring[j][0] + ring[i][0]) * (ring[j][1] - ring[i][1]);
        j = i;
    }
    (acc * 0.5).abs()
}

/// Parses and normalizes a GeoJSON `[lon, lat]` ring (P2-04):
/// - Validates finite coordinates within `[-180, 180] × [-85.0512, 85.0512]`
/// - Deduplicates consecutive coincident vertices and normalizes closing vertex
/// - Rejects degenerate / zero-area rings (`< 3` distinct vertices or `area <= 1e-10`)
fn parse_lon_lat_ring(
    raw: &serde_json::Value,
    vert_budget: &mut usize,
) -> Result<Vec<[f64; 2]>, String> {
    let arr = raw
        .as_array()
        .ok_or_else(|| "Boundary ring must be a JSON array".to_string())?;
    if arr.len() < 3 {
        return Err("Boundary ring must have at least 3 vertices".to_string());
    }
    if *vert_budget + arr.len() > MAX_BOUNDARY_VERTS {
        return Err(format!(
            "Boundary GeoJSON exceeds maximum of {MAX_BOUNDARY_VERTS} vertices"
        ));
    }
    *vert_budget += arr.len();
    let mut ring: Vec<[f64; 2]> = Vec::with_capacity(arr.len());
    for pt in arr {
        let pair = pt
            .as_array()
            .ok_or_else(|| "Boundary coordinate must be [lon, lat]".to_string())?;
        if pair.len() < 2 {
            return Err("Boundary coordinate must have at least 2 numbers".to_string());
        }
        let lon = pair[0]
            .as_f64()
            .ok_or_else(|| "Boundary longitude must be a number".to_string())?;
        let lat = pair[1]
            .as_f64()
            .ok_or_else(|| "Boundary latitude must be a number".to_string())?;
        if !lon.is_finite()
            || !lat.is_finite()
            || !(-180.0..=180.0).contains(&lon)
            || !(-85.0512..=85.0512).contains(&lat)
        {
            return Err(format!(
                "Boundary coordinate out of range: lon={lon}, lat={lat}"
            ));
        }
        if let Some(&prev) = ring.last()
            && (prev[0] - lon).abs() <= 1e-12
            && (prev[1] - lat).abs() <= 1e-12
        {
            continue;
        }
        ring.push([lon, lat]);
    }
    if ring.len() >= 2 {
        let first = ring[0];
        let last = ring[ring.len() - 1];
        if (first[0] - last[0]).abs() <= 1e-12 && (first[1] - last[1]).abs() <= 1e-12 {
            ring.pop();
        }
    }
    if ring.len() < 3 || ring_area_abs(&ring) <= 1e-10 {
        return Err(
            "Boundary ring is degenerate (requires at least 3 distinct non-collinear vertices)"
                .to_string(),
        );
    }
    Ok(ring)
}

fn push_polygon_coords(
    coords: &serde_json::Value,
    out: &mut Vec<BoundaryPolygon>,
    vert_budget: &mut usize,
) -> Result<(), String> {
    if out.len() >= MAX_BOUNDARY_POLYS {
        return Err(format!(
            "Boundary GeoJSON exceeds maximum of {MAX_BOUNDARY_POLYS} polygons"
        ));
    }
    let rings = coords
        .as_array()
        .ok_or_else(|| "Polygon coordinates must be an array of rings".to_string())?;
    if rings.is_empty() {
        return Err("Polygon must contain an outer ring".to_string());
    }
    let outer = parse_lon_lat_ring(&rings[0], vert_budget)?;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    for &[lon, lat] in &outer {
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
        min_lat = min_lat.min(lat);
        max_lat = max_lat.max(lat);
    }
    let mut holes = Vec::with_capacity(rings.len().saturating_sub(1));
    let mut total_ring_verts = outer.len();
    for hole in rings.iter().skip(1) {
        let h = parse_lon_lat_ring(hole, vert_budget)?;
        total_ring_verts = total_ring_verts.saturating_add(h.len());
        holes.push(h);
    }
    out.push(BoundaryPolygon {
        outer,
        holes,
        total_ring_verts,
        min_lon,
        min_lat,
        max_lon,
        max_lat,
    });
    Ok(())
}

fn collect_boundary_geojson(
    val: &serde_json::Value,
    out: &mut Vec<BoundaryPolygon>,
    vert_budget: &mut usize,
    depth: u8,
) -> Result<(), String> {
    if depth > 4 {
        return Err("Boundary GeoJSON nesting too deep".to_string());
    }
    let obj = val
        .as_object()
        .ok_or_else(|| "Boundary GeoJSON must be a JSON object".to_string())?;
    let gtype = obj
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Boundary GeoJSON missing 'type'".to_string())?;
    match gtype {
        "Polygon" => {
            let coords = obj
                .get("coordinates")
                .ok_or_else(|| "Polygon missing 'coordinates'".to_string())?;
            push_polygon_coords(coords, out, vert_budget)?;
        }
        "MultiPolygon" => {
            let polys = obj
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "MultiPolygon missing 'coordinates' array".to_string())?;
            for poly in polys {
                push_polygon_coords(poly, out, vert_budget)?;
            }
        }
        "Feature" => {
            if let Some(geom) = obj.get("geometry")
                && !geom.is_null()
            {
                collect_boundary_geojson(geom, out, vert_budget, depth + 1)?;
            }
        }
        "FeatureCollection" => {
            let feats = obj
                .get("features")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "FeatureCollection missing 'features' array".to_string())?;
            for f in feats {
                collect_boundary_geojson(f, out, vert_budget, depth + 1)?;
            }
        }
        "GeometryCollection" => {
            let geoms = obj
                .get("geometries")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "GeometryCollection missing 'geometries' array".to_string())?;
            for g in geoms {
                collect_boundary_geojson(g, out, vert_budget, depth + 1)?;
            }
        }
        other => {
            return Err(format!(
                "Unsupported boundary GeoJSON geometry type '{other}' (expected Polygon or MultiPolygon)"
            ));
        }
    }
    Ok(())
}

fn parse_boundary_polygons(val: &serde_json::Value) -> Result<Vec<BoundaryPolygon>, String> {
    let mut out = Vec::new();
    let mut vert_budget = 0usize;
    collect_boundary_geojson(val, &mut out, &mut vert_budget, 0)?;
    if out.is_empty() {
        return Err("Boundary GeoJSON contained no polygon geometries".to_string());
    }
    Ok(out)
}

fn point_in_boundary_polygons(lon: f64, lat: f64, polys: &[BoundaryPolygon]) -> bool {
    for poly in polys {
        if lon < poly.min_lon || lon > poly.max_lon || lat < poly.min_lat || lat > poly.max_lat {
            continue;
        }
        if point_in_poly_2d(lon, lat, &poly.outer)
            && !poly.holes.iter().any(|h| point_in_poly_2d(lon, lat, h))
        {
            return true;
        }
    }
    false
}

fn segments_intersect_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let on_seg = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> bool {
        q[0] >= p[0].min(r[0]) - 1e-12
            && q[0] <= p[0].max(r[0]) + 1e-12
            && q[1] >= p[1].min(r[1]) - 1e-12
            && q[1] <= p[1].max(r[1]) + 1e-12
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0) {
        return true;
    }
    (o1.abs() < 1e-12 && on_seg(a, c, b))
        || (o2.abs() < 1e-12 && on_seg(a, d, b))
        || (o3.abs() < 1e-12 && on_seg(c, a, d))
        || (o4.abs() < 1e-12 && on_seg(c, b, d))
}

/// Parametric intersection `t` along segment `a -> b` against segment `c -> d`, returning `Some(t)` in `[0, 1]`.
fn segment_intersection_t(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<f64> {
    let rx = b[0] - a[0];
    let ry = b[1] - a[1];
    let sx = d[0] - c[0];
    let sy = d[1] - c[1];
    let denom = rx * sy - ry * sx;
    if denom.abs() < 1e-15 {
        return None;
    }
    let qpx = c[0] - a[0];
    let qpy = c[1] - a[1];
    let t = (qpx * sy - qpy * sx) / denom;
    let u = (qpx * ry - qpy * rx) / denom;
    if (-1e-12..=1.0 + 1e-12).contains(&t) && (-1e-12..=1.0 + 1e-12).contains(&u) {
        Some(t.clamp(0.0, 1.0))
    } else {
        None
    }
}

fn point_in_boundary_polygons_counted(
    lon: f64,
    lat: f64,
    polys: &[BoundaryPolygon],
    ops: &mut usize,
) -> Result<bool, String> {
    for poly in polys {
        *ops = ops.saturating_add(1);
        if lon < poly.min_lon || lon > poly.max_lon || lat < poly.min_lat || lat > poly.max_lat {
            continue;
        }
        *ops = ops.saturating_add(poly.total_ring_verts);
        if *ops > MAX_PLANNER_OPS {
            return Err(
                "Boundary geometry exceeded safe planning work budget; simplify the polygon or choose a coarser scale"
                    .to_string(),
            );
        }
        if point_in_poly_2d(lon, lat, &poly.outer)
            && !poly.holes.iter().any(|h| point_in_poly_2d(lon, lat, h))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Clips a non-wrapping geographic segment `a -> b` (`[lon, lat]`) to the union of boundary polygons (respecting holes!).
fn clip_segment_nonwrapping_to_boundary(
    a: [f64; 2],
    b: [f64; 2],
    polys: &[BoundaryPolygon],
) -> Vec<(f64, f64)> {
    let seg_min_x = a[0].min(b[0]);
    let seg_max_x = a[0].max(b[0]);
    let seg_min_y = a[1].min(b[1]);
    let seg_max_y = a[1].max(b[1]);

    let mut ts: Vec<f64> = vec![0.0, 1.0];
    for poly in polys {
        if poly.max_lon < seg_min_x
            || poly.min_lon > seg_max_x
            || poly.max_lat < seg_min_y
            || poly.min_lat > seg_max_y
        {
            continue;
        }
        let rings = std::iter::once(&poly.outer).chain(poly.holes.iter());
        for ring in rings {
            let n = ring.len();
            for i in 0..n {
                let c = ring[i];
                let d = ring[(i + 1) % n];
                if c[0].max(d[0]) < seg_min_x
                    || c[0].min(d[0]) > seg_max_x
                    || c[1].max(d[1]) < seg_min_y
                    || c[1].min(d[1]) > seg_max_y
                {
                    continue;
                }
                if let Some(t) = segment_intersection_t(a, b, c, d) {
                    ts.push(t);
                }
            }
        }
    }
    ts.sort_by(|x, y| x.total_cmp(y));
    let mut dedup: Vec<f64> = Vec::with_capacity(ts.len());
    for t in ts {
        if dedup.last().is_none_or(|&prev| (t - prev) > 1e-9) {
            dedup.push(t);
        }
    }
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for win in dedup.windows(2) {
        let t0 = win[0];
        let t1 = win[1];
        if t1 - t0 <= 1e-9 {
            continue;
        }
        let tm = (t0 + t1) * 0.5;
        let mlon = a[0] + (b[0] - a[0]) * tm;
        let mlat = a[1] + (b[1] - a[1]) * tm;
        if point_in_boundary_polygons(mlon, mlat, polys) {
            if let Some(last) = kept.last_mut()
                && (t0 - last.1).abs() <= 1e-7
            {
                last.1 = t1;
            } else {
                kept.push((t0, t1));
            }
        }
    }
    kept
}

/// Clips segment `a -> b` (`[lon, lat]`) to the union of boundary polygons (respecting holes AND
/// splitting shortest-path ±180° antimeridian crossings cleanly instead of spanning 360°! P1-02/P1-04).
fn clip_segment_to_boundary_polygons(
    a: [f64; 2],
    b: [f64; 2],
    polys: &[BoundaryPolygon],
) -> Vec<(f64, f64)> {
    let raw_dlon = b[0] - a[0];
    if raw_dlon.abs() > 180.0 {
        // Shortest path crosses the ±180° dateline: unwrap b relative to a, split at ±180°, clip both halves!
        let (b_unwrapped, cross_edge_a, cross_edge_b) = if raw_dlon < -180.0 {
            (b[0] + 360.0, 180.0, -180.0)
        } else {
            (b[0] - 360.0, -180.0, 180.0)
        };
        let span = b_unwrapped - a[0];
        if span.abs() > 1e-12 {
            let t_split = ((cross_edge_a - a[0]) / span).clamp(0.0, 1.0);
            let lat_split = a[1] + (b[1] - a[1]) * t_split;
            let mut out: Vec<(f64, f64)> = Vec::new();
            if t_split > 1e-9 {
                for (u0, u1) in
                    clip_segment_nonwrapping_to_boundary(a, [cross_edge_a, lat_split], polys)
                {
                    out.push((u0 * t_split, u1 * t_split));
                }
            }
            if 1.0 - t_split > 1e-9 {
                for (u0, u1) in
                    clip_segment_nonwrapping_to_boundary([cross_edge_b, lat_split], b, polys)
                {
                    let g0 = t_split + u0 * (1.0 - t_split);
                    let g1 = t_split + u1 * (1.0 - t_split);
                    if let Some(last) = out.last_mut()
                        && (g0 - last.1).abs() <= 1e-7
                    {
                        last.1 = g1;
                    } else {
                        out.push((g0, g1));
                    }
                }
            }
            return out;
        }
    }
    clip_segment_nonwrapping_to_boundary(a, b, polys)
}

fn clip_polyline_xyz_to_boundary(
    pts_xyz: &[[f64; 3]],
    proj: &LocalProjector,
    polys: &[BoundaryPolygon],
) -> Vec<Vec<[f64; 3]>> {
    if pts_xyz.len() < 2 {
        return Vec::new();
    }
    let mut out: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut cur: Vec<[f64; 3]> = Vec::new();
    for win in pts_xyz.windows(2) {
        let (lat0, lon0) = proj.unproject(win[0][0], win[0][2]);
        let (lat1, lon1) = proj.unproject(win[1][0], win[1][2]);
        let segs = clip_segment_to_boundary_polygons([lon0, lat0], [lon1, lat1], polys);
        if segs.is_empty() {
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            continue;
        }
        for (t0, t1) in segs {
            let p0 = [
                win[0][0] + (win[1][0] - win[0][0]) * t0,
                win[0][1] + (win[1][1] - win[0][1]) * t0,
                win[0][2] + (win[1][2] - win[0][2]) * t0,
            ];
            let p1 = [
                win[0][0] + (win[1][0] - win[0][0]) * t1,
                win[0][1] + (win[1][1] - win[0][1]) * t1,
                win[0][2] + (win[1][2] - win[0][2]) * t1,
            ];
            if cur.is_empty() {
                cur.push(p0);
            } else {
                let last = cur[cur.len() - 1];
                if (last[0] - p0[0]).hypot(last[2] - p0[2]) > 1.0 {
                    if cur.len() >= 2 {
                        out.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                    cur.push(p0);
                }
            }
            cur.push(p1);
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

fn clip_polyline_xy_to_boundary(
    pts_xy: &[[f64; 2]],
    proj: &LocalProjector,
    polys: &[BoundaryPolygon],
) -> Vec<Vec<[f64; 2]>> {
    if pts_xy.len() < 2 {
        return Vec::new();
    }
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();
    for win in pts_xy.windows(2) {
        let (lat0, lon0) = proj.unproject(win[0][0], win[0][1]);
        let (lat1, lon1) = proj.unproject(win[1][0], win[1][1]);
        let segs = clip_segment_to_boundary_polygons([lon0, lat0], [lon1, lat1], polys);
        if segs.is_empty() {
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            continue;
        }
        for (t0, t1) in segs {
            let p0 = [
                win[0][0] + (win[1][0] - win[0][0]) * t0,
                win[0][1] + (win[1][1] - win[0][1]) * t0,
            ];
            let p1 = [
                win[0][0] + (win[1][0] - win[0][0]) * t1,
                win[0][1] + (win[1][1] - win[0][1]) * t1,
            ];
            if cur.is_empty() {
                cur.push(p0);
            } else {
                let last = cur[cur.len() - 1];
                if (last[0] - p0[0]).hypot(last[1] - p0[1]) > 1.0 {
                    if cur.len() >= 2 {
                        out.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                    cur.push(p0);
                }
            }
            cur.push(p1);
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// Hole-aware polygon-vs-boundary intersection test for lakes, parks, and landcover polygons (P1-04).
fn polygon_intersects_boundary(
    pts_xy: &[[f64; 2]],
    proj: &LocalProjector,
    polys: &[BoundaryPolygon],
) -> bool {
    if pts_xy.len() < 3 {
        return false;
    }
    let mut ring_ll: Vec<[f64; 2]> = Vec::with_capacity(pts_xy.len());
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut sum_lon = 0.0;
    let mut sum_lat = 0.0;
    for pt in pts_xy {
        let (lat, lon) = proj.unproject(pt[0], pt[1]);
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
        min_lat = min_lat.min(lat);
        max_lat = max_lat.max(lat);
        sum_lon += lon;
        sum_lat += lat;
        ring_ll.push([lon, lat]);
    }
    let n = ring_ll.len() as f64;
    if point_in_boundary_polygons(sum_lon / n, sum_lat / n, polys) {
        return true;
    }
    if ring_ll
        .iter()
        .any(|&[lon, lat]| point_in_boundary_polygons(lon, lat, polys))
    {
        return true;
    }
    // Check edge intersections that actually enter the valid boundary interior (respecting holes!)
    for i in 0..ring_ll.len() {
        let a = ring_ll[i];
        let b = ring_ll[(i + 1) % ring_ll.len()];
        if !clip_segment_to_boundary_polygons(a, b, polys).is_empty() {
            return true;
        }
    }
    // Check if the feature polygon completely contains a boundary polygon outer vertex
    for poly in polys {
        if poly.max_lon < min_lon
            || poly.min_lon > max_lon
            || poly.max_lat < min_lat
            || poly.min_lat > max_lat
        {
            continue;
        }
        if let Some(&[blon, blat]) = poly.outer.first()
            && point_in_poly_2d(blon, blat, &ring_ll)
        {
            return true;
        }
    }
    false
}

/// 2D spatial bucket index over boundary polygons to keep large grid scans O(land) instead of O(cells × polys) (P0-01).
struct BoundarySpatialIndex<'a> {
    polys: &'a [BoundaryPolygon],
    min_lon: f64,
    min_lat: f64,
    inv_dx: f64,
    inv_dy: f64,
    grid_n: usize,
    buckets: Vec<Vec<usize>>,
}

impl<'a> BoundarySpatialIndex<'a> {
    fn new(polys: &'a [BoundaryPolygon], west: f64, south: f64, east: f64, north: f64) -> Self {
        let grid_n = 64usize;
        let dx = (east - west).abs().max(1e-6);
        let dy = (north - south).abs().max(1e-6);
        let inv_dx = grid_n as f64 / dx;
        let inv_dy = grid_n as f64 / dy;
        let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); grid_n * grid_n];
        for (idx, poly) in polys.iter().enumerate() {
            let bx0 = (((poly.min_lon - west) * inv_dx).floor() as isize)
                .clamp(0, grid_n as isize - 1) as usize;
            let bx1 = (((poly.max_lon - west) * inv_dx).floor() as isize)
                .clamp(0, grid_n as isize - 1) as usize;
            let by0 = (((poly.min_lat - south) * inv_dy).floor() as isize)
                .clamp(0, grid_n as isize - 1) as usize;
            let by1 = (((poly.max_lat - south) * inv_dy).floor() as isize)
                .clamp(0, grid_n as isize - 1) as usize;
            for by in by0..=by1 {
                let row = by * grid_n;
                for bx in bx0..=bx1 {
                    buckets[row + bx].push(idx);
                }
            }
        }
        Self {
            polys,
            min_lon: west,
            min_lat: south,
            inv_dx,
            inv_dy,
            grid_n,
            buckets,
        }
    }

    fn avg_bucket_verts(&self) -> f64 {
        let total: usize = self
            .buckets
            .iter()
            .map(|b| {
                b.iter()
                    .map(|&idx| self.polys[idx].total_ring_verts)
                    .sum::<usize>()
            })
            .sum();
        total as f64 / self.buckets.len().max(1) as f64
    }

    fn rect_intersects(
        &self,
        rect: [f64; 4], // [w, s, e, n]
        stamps: &mut [u32],
        cur_stamp: u32,
        ops: &mut usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        let [w, s, e, n] = rect;
        let bx0 = (((w - self.min_lon) * self.inv_dx).floor() as isize)
            .clamp(0, self.grid_n as isize - 1) as usize;
        let bx1 = (((e - self.min_lon) * self.inv_dx).floor() as isize)
            .clamp(0, self.grid_n as isize - 1) as usize;
        let by0 = (((s - self.min_lat) * self.inv_dy).floor() as isize)
            .clamp(0, self.grid_n as isize - 1) as usize;
        let by1 = (((n - self.min_lat) * self.inv_dy).floor() as isize)
            .clamp(0, self.grid_n as isize - 1) as usize;

        let cx = (w + e) * 0.5;
        let cy = (s + n) * 0.5;
        let rect_edges = [
            ([w, s], [e, s]),
            ([e, s], [e, n]),
            ([e, n], [w, n]),
            ([w, n], [w, s]),
        ];

        for by in by0..=by1 {
            let row = by * self.grid_n;
            for bx in bx0..=bx1 {
                for &pidx in &self.buckets[row + bx] {
                    if stamps[pidx] == cur_stamp {
                        continue;
                    }
                    stamps[pidx] = cur_stamp;
                    *ops = ops.saturating_add(1);
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return Err("Build cancelled by user".to_string());
                    }
                    let poly = &self.polys[pidx];
                    if poly.max_lon < w || poly.min_lon > e || poly.max_lat < s || poly.min_lat > n
                    {
                        continue;
                    }
                    // 1. Center inside polygon (Jordan Curve Theorem: if center is outside and no
                    //    vertex lies in rect and no edge crosses rect boundary, the entire rect is
                    //    outside — avoiding 4 redundant corner point-in-polygon scans = 3x faster!)
                    *ops = ops.saturating_add(poly.total_ring_verts);
                    if *ops > MAX_PLANNER_OPS {
                        return Err(
                            "Boundary geometry exceeded safe planning work budget; simplify the polygon or choose a coarser scale"
                                .to_string(),
                        );
                    }
                    if point_in_poly_2d(cx, cy, &poly.outer)
                        && !poly.holes.iter().any(|h| point_in_poly_2d(cx, cy, h))
                    {
                        return Ok(true);
                    }
                    // 2. Any outer OR hole ring vertex strictly inside / on rectangle (catches land strips between holes! P1-A)
                    *ops = ops.saturating_add(poly.total_ring_verts);
                    if *ops > MAX_PLANNER_OPS {
                        return Err(
                            "Boundary geometry exceeded safe planning work budget; simplify the polygon or choose a coarser scale"
                                .to_string(),
                        );
                    }
                    let all_rings = std::iter::once(&poly.outer).chain(poly.holes.iter());
                    for ring in all_rings {
                        if ring
                            .iter()
                            .any(|&[vx, vy]| vx >= w && vx <= e && vy >= s && vy <= n)
                        {
                            return Ok(true);
                        }
                    }
                    // 3. Any outer OR hole ring edge crosses rectangle boundary (P1-A + hole ops accounting P0-B)
                    let all_rings_edges = std::iter::once(&poly.outer).chain(poly.holes.iter());
                    for ring in all_rings_edges {
                        let len = ring.len();
                        for i in 0..len {
                            let p0 = ring[i];
                            let p1 = ring[(i + 1) % len];
                            if p0[0].max(p1[0]) < w
                                || p0[0].min(p1[0]) > e
                                || p0[1].max(p1[1]) < s
                                || p0[1].min(p1[1]) > n
                            {
                                continue;
                            }
                            *ops = ops.saturating_add(4);
                            if *ops > MAX_PLANNER_OPS {
                                return Err(
                                    "Boundary geometry exceeded safe planning work budget; simplify the polygon or choose a coarser scale"
                                        .to_string(),
                                );
                            }
                            for &(r0, r1) in &rect_edges {
                                if segments_intersect_2d(p0, p1, r0, r1) {
                                    return Ok(true);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(false)
    }
}

/// Computes the exact non-wrapping geographic bounding box(es) `[south, west, north, east]` for a
/// projected tile `(tx, ty)` by unprojecting all 4 corners + edge midpoints (handling curved TM
/// edges AND splitting antimeridian-straddling tiles into BOTH eastern & western fragments! P1-02/P1-03).
fn cell_geo_intervals(proj: &LocalProjector, tx: i32, ty: i32, tile_span_m: f64) -> Vec<[f64; 4]> {
    let x0 = f64::from(tx) * tile_span_m;
    let y0 = f64::from(ty) * tile_span_m;
    let x1 = x0 + tile_span_m;
    let y1 = y0 + tile_span_m;
    let xm = x0 + tile_span_m * 0.5;
    let ym = y0 + tile_span_m * 0.5;
    let samples = [
        proj.unproject(x0, y0),
        proj.unproject(x1, y0),
        proj.unproject(x1, y1),
        proj.unproject(x0, y1),
        proj.unproject(xm, y0),
        proj.unproject(xm, y1),
        proj.unproject(x0, ym),
        proj.unproject(x1, ym),
    ];
    let mut cell_s = f64::INFINITY;
    let mut cell_n = f64::NEG_INFINITY;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    for &(lat, lon) in &samples {
        cell_s = cell_s.min(lat);
        cell_n = cell_n.max(lat);
        min_lon = min_lon.min(lon);
        max_lon = max_lon.max(lon);
    }
    cell_s = cell_s.clamp(-85.0, 84.999);
    cell_n = cell_n.clamp(cell_s + 1e-6, 85.0);

    if (max_lon - min_lon) > 180.0 {
        let mut east_w = f64::INFINITY;
        let mut west_e = f64::NEG_INFINITY;
        for &(_, lon) in &samples {
            if lon >= 0.0 {
                east_w = east_w.min(lon);
            } else {
                west_e = west_e.max(lon);
            }
        }
        let mut out = Vec::with_capacity(2);
        if east_w.is_finite() && east_w < 180.0 - 1e-6 {
            out.push([cell_s, east_w.clamp(-180.0, 179.999), cell_n, 180.0]);
        }
        if west_e.is_finite() && west_e > -180.0 + 1e-6 {
            out.push([cell_s, -180.0, cell_n, west_e.clamp(-179.999, 180.0)]);
        }
        if out.is_empty() {
            out.push([cell_s, -180.0, cell_n, 180.0]);
        }
        out
    } else {
        let w = min_lon.clamp(-180.0, 179.999);
        let e = max_lon.clamp(w + 1e-6, 180.0);
        vec![[cell_s, w, cell_n, e]]
    }
}

/// Aggregates a list of non-wrapping `[s, w, n, e]` tile intervals into 1 or 2 tight query boxes
/// (splitting eastern & western antimeridian clusters when there is an open longitudinal gap > 30°).
fn aggregate_query_bboxes(intervals: &[[f64; 4]]) -> ([f64; 4], Vec<[f64; 4]>) {
    if intervals.is_empty() {
        let fb = [-85.0, -180.0, 85.0, 180.0];
        return (fb, vec![fb]);
    }
    let mut s = f64::INFINITY;
    let mut w = f64::INFINITY;
    let mut n = f64::NEG_INFINITY;
    let mut e = f64::NEG_INFINITY;
    let mut has_east_edge = false;
    let mut has_west_edge = false;
    let mut pos_s = f64::INFINITY;
    let mut pos_w = f64::INFINITY;
    let mut pos_n = f64::NEG_INFINITY;
    let mut pos_e = f64::NEG_INFINITY;
    let mut neg_s = f64::INFINITY;
    let mut neg_w = f64::INFINITY;
    let mut neg_n = f64::NEG_INFINITY;
    let mut neg_e = f64::NEG_INFINITY;
    for &[is, iw, in_, ie] in intervals {
        s = s.min(is);
        n = n.max(in_);
        w = w.min(iw);
        e = e.max(ie);
        if ie >= 179.5 {
            has_east_edge = true;
        }
        if iw <= -179.5 {
            has_west_edge = true;
        }
        if iw >= 0.0 {
            pos_s = pos_s.min(is);
            pos_w = pos_w.min(iw);
            pos_n = pos_n.max(in_);
            pos_e = pos_e.max(ie);
        } else if ie <= 0.0 {
            neg_s = neg_s.min(is);
            neg_w = neg_w.min(iw);
            neg_n = neg_n.max(in_);
            neg_e = neg_e.max(ie);
        }
    }
    let full_bbox = [
        s.clamp(-85.0, 84.999),
        w.clamp(-180.0, 179.999),
        n.clamp(s.clamp(-85.0, 84.999) + 1e-4, 85.0),
        e.clamp(w.clamp(-180.0, 179.999) + 1e-4, 180.0),
    ];
    // If tiles touch both ±180° with a clear empty central longitude gap (e.g. Fiji/Chukotka/Bering),
    // return two separate tight boxes instead of a single globe-wide [-180, 180] box!
    if has_east_edge
        && has_west_edge
        && pos_w.is_finite()
        && neg_e.is_finite()
        && (pos_w - neg_e) > 30.0
        && !intervals.iter().any(|&[_, iw, _, ie]| iw < 0.0 && ie > 0.0)
    {
        let east_box = [
            pos_s.clamp(-85.0, 84.999),
            pos_w.clamp(-180.0, 179.999),
            pos_n.clamp(pos_s.clamp(-85.0, 84.999) + 1e-4, 85.0),
            pos_e.clamp(pos_w.clamp(-180.0, 179.999) + 1e-4, 180.0),
        ];
        let west_box = [
            neg_s.clamp(-85.0, 84.999),
            neg_w.clamp(-180.0, 179.999),
            neg_n.clamp(neg_s.clamp(-85.0, 84.999) + 1e-4, 85.0),
            neg_e.clamp(neg_w.clamp(-180.0, 179.999) + 1e-4, 180.0),
        ];
        (full_bbox, vec![east_box, west_box])
    } else {
        (full_bbox, vec![full_bbox])
    }
}

/// Selects ONLY the 4 km × 4 km tiles that actually intersect the real boundary polygon(s),
/// with spatial indexing, all-vertex Transverse Mercator bounds, antimeridian dual intervals,
/// work-budget enforcement, and cancellation checkpoints (P0-01, P1-01, P1-02, P1-03).
fn select_polygon_tiles_cancellable(
    polys: &[BoundaryPolygon],
    anchor_lat: f64,
    anchor_lon: f64,
    scale: ScaleMode,
    max_tiles: usize,
    cancel: Option<&AtomicBool>,
) -> Result<PolygonTilePlan, String> {
    let tile_span_m = 4000.0 * scale.divisor();
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    for p in polys {
        min_lat = min_lat.min(p.min_lat);
        max_lat = max_lat.max(p.max_lat);
        min_lon = min_lon.min(p.min_lon);
        max_lon = max_lon.max(p.max_lon);
    }
    let south = min_lat.clamp(-85.0, 84.9);
    let north = max_lat.clamp(south + 1e-4, 85.0);
    let west = min_lon.clamp(-180.0, 179.9);
    let east = max_lon.clamp(west + 1e-4, 180.0);
    let span_lon = (east - west).abs();

    let proj = LocalProjector::new_for_span(south, west, span_lon);

    // Project ALL polygon outer vertices + bbox corners/midpoints so curved Transverse Mercator
    // southern edges never escape the grid bounds (P1-03)!
    let mut min_px = f64::INFINITY;
    let mut max_px = f64::NEG_INFINITY;
    let mut min_py = f64::INFINITY;
    let mut max_py = f64::NEG_INFINITY;
    let mid_lon = (west + east) * 0.5;
    let mid_lat = (south + north) * 0.5;
    for &(lat, lon) in &[
        (south, west),
        (south, east),
        (north, west),
        (north, east),
        (south, mid_lon),
        (north, mid_lon),
        (mid_lat, west),
        (mid_lat, east),
    ] {
        let (px, py) = proj.project(lat, lon);
        min_px = min_px.min(px);
        max_px = max_px.max(px);
        min_py = min_py.min(py);
        max_py = max_py.max(py);
    }
    for p in polys {
        for &[lon, lat] in &p.outer {
            let (px, py) = proj.project(lat, lon);
            min_px = min_px.min(px);
            max_px = max_px.max(px);
            min_py = min_py.min(py);
            max_py = max_py.max(py);
        }
    }
    let tx_grid_min = (min_px / tile_span_m).floor() as i32;
    let tx_grid_max = (((max_px / tile_span_m).ceil() as i32) - 1).max(tx_grid_min);
    let ty_grid_min = (min_py / tile_span_m).floor() as i32;
    let ty_grid_max = (((max_py / tile_span_m).ceil() as i32) - 1).max(ty_grid_min);

    let total_cols = i64::from(tx_grid_max) - i64::from(tx_grid_min) + 1;
    let total_rows = i64::from(ty_grid_max) - i64::from(ty_grid_min) + 1;
    let total_cells = total_cols.saturating_mul(total_rows);

    let (ax, ay) = proj.project(anchor_lat.clamp(south, north), anchor_lon.clamp(west, east));
    let anchor_tx = ((ax / tile_span_m).floor() as i32).clamp(tx_grid_min, tx_grid_max);
    let anchor_ty = ((ay / tile_span_m).floor() as i32).clamp(ty_grid_min, ty_grid_max);

    let budget = max_tiles.clamp(1, MAX_BUILD_TILES);
    let spatial = BoundarySpatialIndex::new(polys, west, south, east, north);
    let mut ops: usize = 0;
    let total_poly_verts: usize = polys.iter().map(|p| p.total_ring_verts).sum();
    let avg_verts = spatial.avg_bucket_verts().max(1.0);
    // Conservative estimate + graceful fallback at 1/2 of MAX_PLANNER_OPS so large 50m countries
    // (China, Canada, Russia, Brazil, Norway, etc.) seamlessly switch to anchor-windowed spiral
    // planning without burning the budget, while keeping total work strictly <= MAX_PLANNER_OPS.
    const EXACT_FALLBACK_OPS: usize = MAX_PLANNER_OPS / 2;
    let est_exact_ops = (total_cells.max(0) as f64) * avg_verts * 2.5;
    let use_exact =
        total_cells <= MAX_PLANNER_EXACT_CELLS && est_exact_ops <= (MAX_PLANNER_OPS as f64 * 0.5);

    let mut is_exact = use_exact;
    let mut estimated_total_override: Option<usize> = None;
    let mut matched: Vec<(i32, i32)> = Vec::new();
    let mut stamps: Vec<u32> = vec![0; polys.len()];
    let mut cur_stamp: u32 = 0;
    let mut cells_scanned: usize = 0;

    let mut test_cell = |tx: i32, ty: i32, ops: &mut usize| -> Result<bool, String> {
        cells_scanned += 1;
        if cells_scanned.is_multiple_of(256) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("Build cancelled by user".to_string());
        }
        if *ops > MAX_PLANNER_OPS {
            return Err(
                "Boundary geometry exceeded safe planning work budget; simplify the polygon or choose a coarser scale"
                    .to_string(),
            );
        }
        let intervals = cell_geo_intervals(&proj, tx, ty, tile_span_m);
        for &[cs, cw, cn, ce] in &intervals {
            cur_stamp = cur_stamp.wrapping_add(1);
            if cur_stamp == 0 {
                stamps.fill(0);
                cur_stamp = 1;
            }
            if spatial.rect_intersects([cw, cs, ce, cn], &mut stamps, cur_stamp, ops, cancel)? {
                return Ok(true);
            }
        }
        Ok(false)
    };

    let mut run_approx = !use_exact;
    if use_exact {
        'exact_scan: for ty in ty_grid_min..=ty_grid_max {
            for tx in tx_grid_min..=tx_grid_max {
                if ops > EXACT_FALLBACK_OPS {
                    matched.clear();
                    is_exact = false;
                    run_approx = true;
                    break 'exact_scan;
                }
                match test_cell(tx, ty, &mut ops) {
                    Ok(true) => matched.push((tx, ty)),
                    Ok(false) => {}
                    Err(e) => {
                        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                            return Err(e);
                        }
                        matched.clear();
                        is_exact = false;
                        run_approx = true;
                        break 'exact_scan;
                    }
                }
            }
        }
    }
    if run_approx {
        // Anchor-windowed approximate path (NEW-P1-1): handles fine-scale large countries & high-vertex
        // Nominatim borders (e.g. France 1:1, Brazil 1:19, 5k-15k vertex regions) in milliseconds while
        // still enforcing the single monotonic MAX_PLANNER_OPS ceiling against adversarial overload (P0-B).
        let remaining_ops = MAX_PLANNER_OPS.saturating_sub(ops);
        let max_sample_pts = (remaining_ops / 4) / total_poly_verts.max(1);
        let samples: usize = if total_poly_verts > 8_000 || max_sample_pts < 256 {
            8
        } else if total_poly_verts > 2_000 || max_sample_pts < 1024 {
            16
        } else {
            32
        };
        let mut hits = 0usize;
        for sy in 0..samples {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("Build cancelled by user".to_string());
            }
            let fy = (sy as f64 + 0.5) / samples as f64;
            let lat = south + (north - south) * fy;
            for sx in 0..samples {
                let fx = (sx as f64 + 0.5) / samples as f64;
                let lon = west + (east - west) * fx;
                if point_in_boundary_polygons_counted(lon, lat, polys, &mut ops)? {
                    hits += 1;
                }
            }
        }
        let ratio = (hits as f64 / (samples * samples) as f64).clamp(0.03, 1.0);
        estimated_total_override =
            Some(((total_cells as f64 * ratio).round() as usize).max(budget));

        let half = ((budget as f64).sqrt().ceil() as i32 * 3).clamp(16, 128);
        let x0 = (anchor_tx - half).max(tx_grid_min);
        let x1 = (anchor_tx + half).min(tx_grid_max);
        let y0 = (anchor_ty - half).max(ty_grid_min);
        let y1 = (anchor_ty + half).min(ty_grid_max);
        let max_r = (anchor_tx - x0)
            .max(x1 - anchor_tx)
            .max(anchor_ty - y0)
            .max(y1 - anchor_ty)
            .max(0);

        const SPIRAL_SOFT_OPS: usize = (MAX_PLANNER_OPS * 7) / 8;
        let min_soft_matches = budget.min(64);
        let allow_soft_stop = total_poly_verts <= 15_000;
        let mut stop_ring: Option<i32> = None;
        'spiral: for r in 0..=max_r {
            if r == 0 {
                if anchor_tx >= x0
                    && anchor_tx <= x1
                    && anchor_ty >= y0
                    && anchor_ty <= y1
                    && test_cell(anchor_tx, anchor_ty, &mut ops)?
                {
                    matched.push((anchor_tx, anchor_ty));
                }
            } else {
                let rx0 = (anchor_tx - r).max(x0);
                let rx1 = (anchor_tx + r).min(x1);
                let ry0 = (anchor_ty - r).max(y0);
                let ry1 = (anchor_ty + r).min(y1);
                if anchor_ty - r >= y0 {
                    for tx in rx0..=rx1 {
                        if allow_soft_stop
                            && ops >= SPIRAL_SOFT_OPS
                            && matched.len() >= min_soft_matches
                        {
                            break 'spiral;
                        }
                        if test_cell(tx, anchor_ty - r, &mut ops)? {
                            matched.push((tx, anchor_ty - r));
                        }
                    }
                }
                if anchor_ty + r <= y1 {
                    for tx in rx0..=rx1 {
                        if allow_soft_stop
                            && ops >= SPIRAL_SOFT_OPS
                            && matched.len() >= min_soft_matches
                        {
                            break 'spiral;
                        }
                        if test_cell(tx, anchor_ty + r, &mut ops)? {
                            matched.push((tx, anchor_ty + r));
                        }
                    }
                }
                let inner_y0 = (anchor_ty - r + 1).max(ry0);
                let inner_y1 = (anchor_ty + r - 1).min(ry1);
                if inner_y0 <= inner_y1 {
                    if anchor_tx - r >= x0 {
                        for ty in inner_y0..=inner_y1 {
                            if allow_soft_stop
                                && ops >= SPIRAL_SOFT_OPS
                                && matched.len() >= min_soft_matches
                            {
                                break 'spiral;
                            }
                            if test_cell(anchor_tx - r, ty, &mut ops)? {
                                matched.push((anchor_tx - r, ty));
                            }
                        }
                    }
                    if anchor_tx + r <= x1 {
                        for ty in inner_y0..=inner_y1 {
                            if allow_soft_stop
                                && ops >= SPIRAL_SOFT_OPS
                                && matched.len() >= min_soft_matches
                            {
                                break 'spiral;
                            }
                            if test_cell(anchor_tx + r, ty, &mut ops)? {
                                matched.push((anchor_tx + r, ty));
                            }
                        }
                    }
                }
            }
            if matched.len() >= budget && stop_ring.is_none() {
                stop_ring = Some((((r as f64) * 1.15).ceil() as i32).min(r + 6));
            }
            if let Some(sr) = stop_ring
                && r >= sr
            {
                break;
            }
        }
    }

    if matched.is_empty() {
        // An empty-match fallback snap must NEVER claim exact coverage (P1-C)!
        is_exact = false;
        let mut best_pt = (anchor_lat.clamp(south, north), anchor_lon.clamp(west, east));
        let mut best_d2 = f64::INFINITY;
        for p in polys {
            for &[lon, lat] in &p.outer {
                let d2 = (lat - anchor_lat).powi(2) + (lon - anchor_lon).powi(2);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_pt = (lat, lon);
                }
            }
        }
        let (bx, by) = proj.project(best_pt.0.clamp(south, north), best_pt.1.clamp(west, east));
        let snap_tx = ((bx / tile_span_m).floor() as i32).clamp(tx_grid_min, tx_grid_max);
        let snap_ty = ((by / tile_span_m).floor() as i32).clamp(ty_grid_min, ty_grid_max);
        matched.push((snap_tx, snap_ty));
    }

    let total_land_tiles = estimated_total_override
        .unwrap_or(matched.len())
        .max(matched.len());
    if matched.len() > budget {
        matched.sort_by_key(|&(tx, ty)| {
            let dx = i64::from(tx - anchor_tx);
            let dy = i64::from(ty - anchor_ty);
            (dx * dx + dy * dy, ty, tx)
        });
        matched.truncate(budget);
    }
    matched.sort_by_key(|&(tx, ty)| (ty, tx));

    let mut preview_rects: Vec<[f64; 4]> = Vec::with_capacity(matched.len());
    let mut preview_sectors: Vec<Vec<[f64; 4]>> = Vec::with_capacity(matched.len());
    for &(tx, ty) in &matched {
        let ivs = cell_geo_intervals(&proj, tx, ty, tile_span_m);
        for &iv in &ivs {
            preview_rects.push(iv);
        }
        preview_sectors.push(ivs);
    }
    let (query_bbox, query_bboxes) = aggregate_query_bboxes(&preview_rects);

    Ok(PolygonTilePlan {
        tile_ids: matched
            .into_iter()
            .map(|(tx, ty)| TileCoord { tx, ty }.to_id())
            .collect(),
        total_land_tiles,
        is_exact,
        proj_sw_lat: south,
        proj_sw_lon: west,
        proj_span_lon: span_lon,
        query_bbox,
        query_bboxes,
        preview_rects,
        preview_sectors,
    })
}

#[cfg(test)]
fn select_polygon_tiles(
    polys: &[BoundaryPolygon],
    anchor_lat: f64,
    anchor_lon: f64,
    scale: ScaleMode,
    max_tiles: usize,
) -> PolygonTilePlan {
    select_polygon_tiles_cancellable(polys, anchor_lat, anchor_lon, scale, max_tiles, None)
        .expect("select_polygon_tiles test fixture should fit within work budget")
}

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

/// Unwraps adjacent ±circumference jumps across the ±180° antimeridian and aligns
/// projected Web Mercator vectors (from Overpass or local `.osm.pbf`) into the exact
/// planned IR tile X ranges so eastern (+179.9°E), western (-179.9°W), and dateline-crossing
/// features all survive in their intended IR tiles (P1-B).
fn align_wrapped_vectors_to_tiles(
    vectors: &mut TileVectors,
    landcover: &mut Vec<wf_sources::osm::LandcoverPolygon>,
    tile_ids: &[String],
    tile_span_m: f64,
    circ: f64,
) {
    let mut planned_tx: Vec<i32> = tile_ids
        .iter()
        .filter_map(|tid| parse_tile_id(tid).map(|(tx, _)| tx))
        .collect();
    if planned_tx.is_empty() || !circ.is_finite() || circ <= 0.0 {
        return;
    }
    planned_tx.sort_unstable();
    planned_tx.dedup();

    let overlaps_planned = |min_x: f64, max_x: f64| -> bool {
        let tx_lo = (min_x / tile_span_m).floor() as i32;
        let tx_hi = (max_x / tile_span_m).floor() as i32;
        let idx = planned_tx.partition_point(|&t| t < tx_lo);
        idx < planned_tx.len() && planned_tx[idx] <= tx_hi
    };

    let matching_shifts = |min_x: f64, max_x: f64| -> Vec<f64> {
        let mut shifts = Vec::with_capacity(3);
        for shift in [0.0, circ, -circ] {
            if overlaps_planned(min_x + shift, max_x + shift) {
                shifts.push(shift);
            }
        }
        shifts
    };

    let unwrap_3d = |pts: &mut [[f64; 3]]| {
        for i in 1..pts.len() {
            while pts[i][0] - pts[i - 1][0] > circ * 0.5 {
                pts[i][0] -= circ;
            }
            while pts[i][0] - pts[i - 1][0] < -circ * 0.5 {
                pts[i][0] += circ;
            }
        }
    };

    let unwrap_2d = |pts: &mut [[f64; 2]]| {
        for i in 1..pts.len() {
            while pts[i][0] - pts[i - 1][0] > circ * 0.5 {
                pts[i][0] -= circ;
            }
            while pts[i][0] - pts[i - 1][0] < -circ * 0.5 {
                pts[i][0] += circ;
            }
        }
    };

    let mut extra_roads = Vec::new();
    for r in &mut vectors.roads {
        if r.points_xyz.is_empty() {
            continue;
        }
        unwrap_3d(&mut r.points_xyz);
        let min_x = r
            .points_xyz
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = r
            .points_xyz
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let shifts = matching_shifts(min_x, max_x);
        if let Some(&s0) = shifts.first() {
            for (si, &s) in shifts.iter().enumerate().skip(1) {
                let mut dup = r.clone();
                dup.id = mix_fragment_id(r.id, 777, si as i32, 0);
                for pt in &mut dup.points_xyz {
                    pt[0] += s;
                }
                extra_roads.push(dup);
            }
            if s0 != 0.0 {
                for pt in &mut r.points_xyz {
                    pt[0] += s0;
                }
            }
        }
    }
    vectors.roads.extend(extra_roads);

    let mut extra_rails = Vec::new();
    for rail in &mut vectors.rails {
        if rail.points_xyz.is_empty() {
            continue;
        }
        unwrap_3d(&mut rail.points_xyz);
        let min_x = rail
            .points_xyz
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = rail
            .points_xyz
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let shifts = matching_shifts(min_x, max_x);
        if let Some(&s0) = shifts.first() {
            for (si, &s) in shifts.iter().enumerate().skip(1) {
                let mut dup = rail.clone();
                dup.id = mix_fragment_id(rail.id, 778, si as i32, 0);
                for pt in &mut dup.points_xyz {
                    pt[0] += s;
                }
                extra_rails.push(dup);
            }
            if s0 != 0.0 {
                for pt in &mut rail.points_xyz {
                    pt[0] += s0;
                }
            }
        }
    }
    vectors.rails.extend(extra_rails);

    let mut extra_buildings = Vec::new();
    for b in &mut vectors.buildings {
        if b.footprint_xy.is_empty() {
            continue;
        }
        unwrap_2d(&mut b.footprint_xy);
        let min_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let shifts = matching_shifts(min_x, max_x);
        if let Some(&s0) = shifts.first() {
            for (si, &s) in shifts.iter().enumerate().skip(1) {
                let mut dup = b.clone();
                dup.id = mix_fragment_id(b.id, 779, si as i32, 0);
                for pt in &mut dup.footprint_xy {
                    pt[0] += s;
                }
                extra_buildings.push(dup);
            }
            if s0 != 0.0 {
                for pt in &mut b.footprint_xy {
                    pt[0] += s0;
                }
            }
        }
    }
    vectors.buildings.extend(extra_buildings);

    let mut extra_water = Vec::new();
    for w in &mut vectors.water {
        if w.points_xy.is_empty() {
            continue;
        }
        unwrap_2d(&mut w.points_xy);
        let min_x = w
            .points_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = w
            .points_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let shifts = matching_shifts(min_x, max_x);
        if let Some(&s0) = shifts.first() {
            for (si, &s) in shifts.iter().enumerate().skip(1) {
                let mut dup = w.clone();
                dup.id = mix_fragment_id(w.id, 780, si as i32, 0);
                for pt in &mut dup.points_xy {
                    pt[0] += s;
                }
                extra_water.push(dup);
            }
            if s0 != 0.0 {
                for pt in &mut w.points_xy {
                    pt[0] += s0;
                }
            }
        }
    }
    vectors.water.extend(extra_water);

    let mut extra_props = Vec::new();
    for p in &mut vectors.props {
        if p.points_xy.len() >= 2 {
            unwrap_2d(&mut p.points_xy);
            let min_x = p
                .points_xy
                .iter()
                .map(|pt| pt[0])
                .fold(f64::INFINITY, f64::min);
            let max_x = p
                .points_xy
                .iter()
                .map(|pt| pt[0])
                .fold(f64::NEG_INFINITY, f64::max);
            let shifts = matching_shifts(min_x, max_x);
            if let Some(&s0) = shifts.first() {
                for (si, &s) in shifts.iter().enumerate().skip(1) {
                    let mut dup = p.clone();
                    dup.id = mix_fragment_id(p.id, 781, si as i32, 0);
                    for pt in &mut dup.points_xy {
                        pt[0] += s;
                    }
                    let n = dup.points_xy.len() as f64;
                    dup.x = dup.points_xy.iter().map(|pt| pt[0]).sum::<f64>() / n;
                    extra_props.push(dup);
                }
                if s0 != 0.0 {
                    for pt in &mut p.points_xy {
                        pt[0] += s0;
                    }
                }
                let n = p.points_xy.len() as f64;
                p.x = p.points_xy.iter().map(|pt| pt[0]).sum::<f64>() / n;
            }
        } else if let Some(&s0) = matching_shifts(p.x, p.x).first()
            && s0 != 0.0
        {
            p.x += s0;
            for pt in &mut p.points_xy {
                pt[0] += s0;
            }
        }
    }
    vectors.props.extend(extra_props);

    for ea in &mut vectors.economy_admin {
        if let Some(&s0) = matching_shifts(ea.x, ea.x).first()
            && s0 != 0.0
        {
            ea.x += s0;
        }
    }

    let mut extra_lc = Vec::new();
    for lp in landcover.iter_mut() {
        if lp.points_xy.is_empty() {
            continue;
        }
        unwrap_2d(&mut lp.points_xy);
        let min_x = lp
            .points_xy
            .iter()
            .map(|pt| pt[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = lp
            .points_xy
            .iter()
            .map(|pt| pt[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let shifts = matching_shifts(min_x, max_x);
        if let Some(&s0) = shifts.first() {
            for &s in shifts.iter().skip(1) {
                let mut dup = lp.clone();
                for pt in &mut dup.points_xy {
                    pt[0] += s;
                }
                extra_lc.push(dup);
            }
            if s0 != 0.0 {
                for pt in &mut lp.points_xy {
                    pt[0] += s0;
                }
            }
        }
    }
    landcover.extend(extra_lc);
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
    let budget = max_tiles.clamp(1, MAX_ROUTE_TILES);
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

/// Unified canonical-path operation registry serializing full downloads, partial discards,
/// incremental delta applications, and delta resets on the exact same `.osm.pbf` file (P0-01).
enum ActivePbfOp {
    Download {
        stem: String,
        cancel: Arc<AtomicBool>,
    },
    Discard(Arc<AtomicBool>),
    DeltaApply {
        op_id: String,
        cancel: Arc<AtomicBool>,
    },
    DeltaDelete(Arc<AtomicBool>),
}

impl ActivePbfOp {
    fn same_token(&self, token: &Arc<AtomicBool>) -> bool {
        match self {
            ActivePbfOp::Download { cancel: f, .. }
            | ActivePbfOp::Discard(f)
            | ActivePbfOp::DeltaApply { cancel: f, .. }
            | ActivePbfOp::DeltaDelete(f) => Arc::ptr_eq(f, token),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            ActivePbfOp::Download { .. } => "a full .osm.pbf download",
            ActivePbfOp::Discard(_) => "a partial-download discard",
            ActivePbfOp::DeltaApply { .. } => "an incremental delta update",
            ActivePbfOp::DeltaDelete(_) => "a delta overlay reset",
        }
    }
}

fn active_pbf_ops() -> &'static Mutex<HashMap<String, ActivePbfOp>> {
    static MAP: OnceLock<Mutex<HashMap<String, ActivePbfOp>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn canonical_pbf_op_key(pbf_path: &std::path::Path) -> String {
    if let Ok(canon) = std::fs::canonicalize(pbf_path) {
        return path_dedup_key(&strip_windows_verbatim_prefix(&canon));
    }
    if let (Some(parent), Some(fname)) = (pbf_path.parent(), pbf_path.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return path_dedup_key(&strip_windows_verbatim_prefix(&canon_parent.join(fname)));
    }
    path_dedup_key(&strip_windows_verbatim_prefix(pbf_path))
}

fn cancel_active_pbf_downloads_for(target: Option<&str>) -> usize {
    let mut cancelled_count = 0usize;
    if let Ok(map) = active_pbf_ops().lock() {
        for op in map.values() {
            if let ActivePbfOp::Download { stem, cancel } = op
                && target.is_none_or(|t| t == stem)
            {
                cancel.store(true, Ordering::Relaxed);
                cancelled_count += 1;
            }
        }
    }
    cancelled_count
}

fn global_pbf_download_semaphore() -> Arc<tokio::sync::Semaphore> {
    static SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
}

struct PbfDownloadLease {
    key: String,
    cancel: Arc<AtomicBool>,
    _global_permit: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for PbfDownloadLease {
    fn drop(&mut self) {
        if let Ok(mut map) = active_pbf_ops().lock()
            && map
                .get(&self.key)
                .is_some_and(|existing| existing.same_token(&self.cancel))
        {
            map.remove(&self.key);
        }
    }
}

struct PbfOpSentinelGuard {
    key: String,
    token: Arc<AtomicBool>,
}

impl Drop for PbfOpSentinelGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = active_pbf_ops().lock()
            && map
                .get(&self.key)
                .is_some_and(|existing| existing.same_token(&self.token))
        {
            map.remove(&self.key);
        }
    }
}

struct PbfDisconnectCancel {
    cancel: Arc<AtomicBool>,
    completed: bool,
}

impl Drop for PbfDisconnectCancel {
    fn drop(&mut self) {
        if !self.completed {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }
}

async fn list_geofabrik_catalog(State(state): State<AppState>) -> Json<Vec<PbfCatalogEntry>> {
    let pbf_dir = state.workspace_root.join("pbf_cache");
    let entries = tokio::task::spawn_blocking(move || {
        pbf_extract_catalog()
            .iter()
            .map(|spec| {
                let (pbf_path, meta_path) = pbf_cache_paths(spec, &pbf_dir);
                let local_meta = std::fs::metadata(&pbf_path)
                    .ok()
                    .filter(|m| m.is_file() && m.len() > 1024);
                let saved = if local_meta.is_some() {
                    read_pbf_cache_metadata(&meta_path)
                } else {
                    None
                };
                let partial = read_pbf_partial_progress(spec, &pbf_dir);
                PbfCatalogEntry {
                    key: spec.key,
                    label: spec.label,
                    url: spec.url,
                    canonical_filename: format!(
                        "{}.osm.pbf",
                        pbf_canonical_stem(spec).to_ascii_lowercase()
                    ),
                    browse_url: spec.browse_url,
                    approx_mb: spec.approx_mb,
                    scope: spec.scope,
                    local_path: local_meta.as_ref().map(|_| {
                        let resolved =
                            std::fs::canonicalize(&pbf_path).unwrap_or_else(|_| pbf_path.clone());
                        strip_windows_verbatim_prefix(&resolved)
                    }),
                    local_bytes: local_meta.map(|m| m.len()),
                    partial_bytes: partial.map(|(d, _)| d),
                    partial_total_bytes: partial.map(|(_, t)| t),
                    recommended_streams: resolve_auto_pbf_streams(spec.url, None),
                    last_modified: saved.and_then(|s| s.last_modified),
                }
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(entries)
}

pub fn build_router(state: AppState) -> Router {
    let ui_dist = state.ui_dist_dir.clone();
    let allowed_origin = state.allowed_origin.clone();
    let has_ui_error = state.ui_error_html.is_some();
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/app/settings",
            get(get_app_settings).put(put_app_settings),
        )
        .route("/api/app/update-check", get(app_update_check))
        .route("/api/app/update-install", post(app_update_install))
        .route("/api/atlas/search", get(atlas_search))
        .route("/api/atlas/boundary", get(atlas_boundary))
        .route(
            "/api/atlas/plan-sectors",
            post(atlas_plan_sectors).layer(DefaultBodyLimit::max(MAX_HTTP_BOUNDARY_BYTES)),
        )
        .route("/api/atlas/route", post(atlas_route))
        .route("/api/atlas19/status", get(atlas19_status))
        .route("/api/atlas19/export-part", post(atlas19_export_part))
        .route("/api/atlas19/toggle-part", post(atlas19_toggle_part))
        .route("/api/atlas19/remove-part", post(atlas19_remove_part))
        .route("/api/atlas19/rebuild-core", post(atlas19_rebuild_core))
        .route("/api/atlas19/verify-combo", post(atlas19_verify_combo))
        .route("/api/atlas19/install-ets2", post(atlas19_install_ets2))
        .route(
            "/api/atlas19/validate-editor",
            post(atlas19_validate_editor),
        )
        .route(
            "/api/sources/geofabrik/supported",
            get(list_supported_geofabrik),
        )
        .route(
            "/api/sources/geofabrik/catalog",
            get(list_geofabrik_catalog),
        )
        .route("/api/sources/geofabrik", post(fetch_geofabrik))
        .route(
            "/api/sources/geofabrik/cancel",
            post(cancel_geofabrik_download),
        )
        .route(
            "/api/sources/geofabrik/discard-partial",
            post(discard_geofabrik_partial),
        )
        .route("/api/sources/pbf/delta-check", post(pbf_delta_check))
        .route("/api/sources/pbf/delta-apply", post(pbf_delta_apply))
        .route("/api/sources/pbf/delta-cancel", post(pbf_delta_cancel))
        .route("/api/sources/pbf/delta", delete(pbf_delta_delete))
        .route("/api/dialog/pick-pbf", post(pick_pbf_dialog))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/{id}", delete(delete_project))
        .route("/api/projects/{id}/boundary", get(get_project_boundary))
        .route(
            "/api/projects/{id}/build",
            post(build_project).layer(DefaultBodyLimit::max(MAX_HTTP_BOUNDARY_BYTES)),
        )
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

fn parse_validated_boundary_geom(item: &serde_json::Value) -> Option<serde_json::Value> {
    let geom = item.get("geojson")?;
    let gtype = geom.get("type").and_then(|v| v.as_str())?;
    if gtype != "Polygon" && gtype != "MultiPolygon" {
        return None;
    }
    if parse_boundary_polygons(geom).is_err() {
        return None;
    }
    Some(geom.clone())
}

/// Explicit administrative scope classifier so parks, buildings, shops, and industrial
/// sites are NEVER misclassified as municipal city boundaries (P1-H).
fn classify_nominatim_scope(addresstype: &str, class: &str) -> Option<&'static str> {
    match addresstype {
        "continent" => Some("continent"),
        "country" => Some("country"),
        "state" | "region" | "province" | "county" | "state_district" | "territory" => {
            Some("region")
        }
        "city" | "town" | "village" | "municipality" | "borough" | "suburb" | "city_district"
        | "quarter" | "hamlet" | "island" | "archipelago" => Some("city"),
        "administrative" if class == "boundary" => Some("city"),
        _ => None,
    }
}

fn score_boundary_candidate(
    item: &serde_json::Value,
    scope_hint: &str,
    cc_hint: Option<&str>,
    lat_hint: Option<f64>,
    lon_hint: Option<f64>,
) -> Option<(i32, AtlasSearchResult)> {
    let geom = parse_validated_boundary_geom(item)?;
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
    let class = item
        .get("class")
        .or_else(|| item.get("category"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    // Reject non-administrative features (parks, buildings, industrial sites, POIs) cleanly (P1-H)
    let scope = classify_nominatim_scope(addresstype, class)?.to_string();
    let country_code = item
        .get("address")
        .and_then(|a| a.get("country_code"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());

    // Enforce scope consistency when a scope hint was explicitly requested (P1-07)
    let mut score: i32 = 0;
    if !scope_hint.is_empty() {
        if scope == scope_hint {
            score += 100;
        } else if scope_hint == "city"
            && scope == "region"
            && (north - south).abs() < 1.5
            && (east - west).abs() < 2.0
        {
            // City-states & municipal regions (e.g. Berlin, Hamburg, Tokyo Prefecture, London)
            score += 65;
        } else {
            return None;
        }
    }
    if let Some(expected_cc) = cc_hint
        && let Some(ref cand_cc) = country_code
    {
        if cand_cc.eq_ignore_ascii_case(expected_cc) {
            score += 40;
        } else {
            return None;
        }
    }
    if let (Some(hlat), Some(hlon)) = (lat_hint, lon_hint)
        && hlat.is_finite()
        && hlon.is_finite()
    {
        let dist_km = haversine_km(hlat, hlon, lat, lon);
        if scope_hint == "city" && dist_km > 250.0 {
            return None;
        }
        if scope_hint == "region" && dist_km > 1500.0 {
            return None;
        }
        score += (50.0 - (dist_km / 40.0).min(50.0)).round() as i32;
    }
    if let Some(imp) = item.get("importance").and_then(|v| v.as_f64()) {
        score += (imp.clamp(0.0, 1.0) * 15.0).round() as i32;
    }
    Some((
        score,
        AtlasSearchResult {
            name,
            display_name,
            scope,
            country_code,
            bbox: [south, west, north, east],
            center: [lat, lon],
            geojson: Some(geom),
        },
    ))
}

async fn atlas_search(
    State(state): State<AppState>,
    Query(query): Query<AtlasSearchQuery>,
) -> Json<Vec<AtlasSearchResult>> {
    let q = query.q.trim();
    if q.len() < 2 || q.len() > 120 {
        return Json(Vec::new());
    }
    let cache = DiskCache::new(state.workspace_root.join("http_cache"));
    let cache_key = format!("v3:{}", q.to_lowercase());
    if let Ok(Some(bytes)) = cache.get_bytes("nominatim", &cache_key)
        && let Ok(cached) = serde_json::from_slice::<Vec<AtlasSearchResult>>(&bytes)
    {
        return Json(cached);
    }

    // Watch-based singleflight coalescing: followers never miss wakeups or depend on cache disk writes (P2-C)
    let inflight_key = format!("search:{cache_key}");
    let leader_or_waiter = {
        let mut map = match inflight_boundary_lookups().lock() {
            Ok(m) => m,
            Err(_) => return Json(Vec::new()),
        };
        if let Some(existing_rx) = map.get(&inflight_key) {
            Err(existing_rx.clone())
        } else {
            let (tx, rx) = tokio::sync::watch::channel::<Option<SingleflightOutcome>>(None);
            map.insert(inflight_key.clone(), rx);
            Ok(tx)
        }
    };
    let mut inflight_guard = match leader_or_waiter {
        Err(mut rx) => {
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(14),
                rx.wait_for(|v| v.is_some()),
            )
            .await;
            if let Ok(Ok(guard)) = outcome
                && let Some(Ok(bytes)) = guard.as_ref()
                && let Ok(parsed) = serde_json::from_slice::<Vec<AtlasSearchResult>>(bytes)
            {
                return Json(parsed);
            }
            return Json(Vec::new());
        }
        Ok(tx) => InflightLookupGuard {
            key: inflight_key,
            tx,
            published: false,
        },
    };

    let Ok(_sem_permit) = boundary_lookup_semaphore().acquire_owned().await else {
        return Json(Vec::new());
    };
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

    let Ok(raw_bytes) = read_response_bytes_bounded(resp, MAX_HTTP_BOUNDARY_BYTES).await else {
        return Json(Vec::new());
    };
    let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&raw_bytes) else {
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
            let class = item
                .get("class")
                .or_else(|| item.get("category"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let admin_scope = classify_nominatim_scope(addresstype, class);
            let scope = admin_scope.unwrap_or("city").to_string();
            let country_code = item
                .get("address")
                .and_then(|a| a.get("country_code"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty());
            // Forward Polygon/MultiPolygon GeoJSON ONLY for genuine administrative places (P1-07/P1-H)
            let geojson = if admin_scope.is_some() {
                parse_validated_boundary_geom(&item)
            } else {
                None
            };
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
        inflight_guard.publish(Ok(bytes));
    }
    Json(results)
}

fn sq_seg_dist_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let mut x = a[0];
    let mut y = a[1];
    let dx = b[0] - x;
    let dy = b[1] - y;
    if dx != 0.0 || dy != 0.0 {
        let t = (((p[0] - x) * dx + (p[1] - y) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        x += dx * t;
        y += dy * t;
    }
    let ex = p[0] - x;
    let ey = p[1] - y;
    ex * ex + ey * ey
}

fn simplify_ring_rdp(ring: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    if ring.len() <= 10 || tol <= 0.0 {
        return ring.to_vec();
    }
    let sq_tol = tol * tol;
    let mut keep = vec![false; ring.len()];
    keep[0] = true;
    keep[ring.len() - 1] = true;
    let (mut i_min_x, mut i_max_x, mut i_min_y, mut i_max_y) = (0usize, 0usize, 0usize, 0usize);
    for (i, pt) in ring.iter().enumerate().take(ring.len() - 1).skip(1) {
        if pt[0] < ring[i_min_x][0] {
            i_min_x = i;
        }
        if pt[0] > ring[i_max_x][0] {
            i_max_x = i;
        }
        if pt[1] < ring[i_min_y][1] {
            i_min_y = i;
        }
        if pt[1] > ring[i_max_y][1] {
            i_max_y = i;
        }
    }
    keep[i_min_x] = true;
    keep[i_max_x] = true;
    keep[i_min_y] = true;
    keep[i_max_y] = true;

    let mut stack = vec![(0usize, ring.len() - 1)];
    while let Some((first, last)) = stack.pop() {
        let mut max_sq = 0.0f64;
        let mut idx = None;
        for (i, &pt) in ring.iter().enumerate().take(last).skip(first + 1) {
            let sq = sq_seg_dist_2d(pt, ring[first], ring[last]);
            if sq > max_sq {
                max_sq = sq;
                idx = Some(i);
            }
        }
        if max_sq > sq_tol
            && let Some(mid) = idx
        {
            keep[mid] = true;
            stack.push((first, mid));
            stack.push((mid, last));
        }
    }
    let mut out: Vec<[f64; 2]> = ring
        .iter()
        .enumerate()
        .filter_map(|(i, &pt)| if keep[i] { Some(pt) } else { None })
        .collect();
    if out.len() < 4 {
        return ring.to_vec();
    }
    if out.first() != out.last()
        && let Some(&first) = out.first()
    {
        out.push(first);
    }
    out
}

/// Filters overseas territories outside an expected country bounding box (e.g. keeping
/// Metropolitan France + Corsica without French Guiana) and applies light RDP simplification
/// only if total vertex count exceeds `max_verts` so borders stay pixel-crisp and fast!
fn refine_boundary_geojson(
    geom: &serde_json::Value,
    clip_bbox: Option<[f64; 4]>,
    max_verts: usize,
) -> Option<(serde_json::Value, [f64; 4])> {
    let mut polys = parse_boundary_polygons(geom).ok()?;
    if polys.is_empty() {
        return None;
    }
    if let Some([cs, cw, cn, ce]) = clip_bbox {
        let pad = 1.5;
        let filtered: Vec<BoundaryPolygon> = polys
            .iter()
            .filter(|p| {
                p.max_lat >= cs - pad
                    && p.min_lat <= cn + pad
                    && p.max_lon >= cw - pad
                    && p.min_lon <= ce + pad
            })
            .cloned()
            .collect();
        if !filtered.is_empty() {
            polys = filtered;
        }
    }

    let count_verts = |ps: &[BoundaryPolygon]| -> usize {
        ps.iter()
            .map(|p| p.outer.len() + p.holes.iter().map(Vec::len).sum::<usize>())
            .sum()
    };
    let mut tol = 0.0005f64;
    for _ in 0..8 {
        if count_verts(&polys) <= max_verts {
            break;
        }
        for p in &mut polys {
            p.outer = simplify_ring_rdp(&p.outer, tol);
            for h in &mut p.holes {
                *h = simplify_ring_rdp(h, tol);
            }
        }
        tol *= 1.8;
    }

    let finalize_rounded_ring = |pts: &[[f64; 2]]| -> Option<Vec<[f64; 2]>> {
        let mut clean: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
        for &[lon, lat] in pts {
            let rlon = (lon * 10000.0).round() / 10000.0;
            let rlat = (lat * 10000.0).round() / 10000.0;
            if let Some(&prev) = clean.last()
                && (prev[0] - rlon).abs() <= 1e-12
                && (prev[1] - rlat).abs() <= 1e-12
            {
                continue;
            }
            clean.push([rlon, rlat]);
        }
        if clean.len() >= 2 {
            let first = clean[0];
            let last = clean[clean.len() - 1];
            if (first[0] - last[0]).abs() <= 1e-12 && (first[1] - last[1]).abs() <= 1e-12 {
                clean.pop();
            }
        }
        if clean.len() < 3 || ring_area_abs(&clean) <= 1e-10 {
            return None;
        }
        clean.push(clean[0]);
        Some(clean)
    };

    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    let mut json_polys: Vec<serde_json::Value> = Vec::with_capacity(polys.len());
    for p in &polys {
        let Some(outer_clean) = finalize_rounded_ring(&p.outer) else {
            continue;
        };
        for &[rlon, rlat] in &outer_clean {
            min_lat = min_lat.min(rlat);
            max_lat = max_lat.max(rlat);
            min_lon = min_lon.min(rlon);
            max_lon = max_lon.max(rlon);
        }
        let mut rings: Vec<serde_json::Value> = Vec::with_capacity(1 + p.holes.len());
        rings.push(serde_json::Value::Array(
            outer_clean
                .into_iter()
                .map(|[rlon, rlat]| serde_json::json!([rlon, rlat]))
                .collect(),
        ));
        for h in &p.holes {
            if let Some(h_clean) = finalize_rounded_ring(h) {
                rings.push(serde_json::Value::Array(
                    h_clean
                        .into_iter()
                        .map(|[rlon, rlat]| serde_json::json!([rlon, rlat]))
                        .collect(),
                ));
            }
        }
        json_polys.push(serde_json::Value::Array(rings));
    }
    if json_polys.is_empty() || !min_lat.is_finite() {
        return None;
    }
    let refined = if json_polys.len() == 1 {
        serde_json::json!({ "type": "Polygon", "coordinates": json_polys.remove(0) })
    } else {
        serde_json::json!({ "type": "MultiPolygon", "coordinates": json_polys })
    };
    Some((refined, [min_lat, min_lon, max_lat, max_lon]))
}

async fn atlas_boundary(
    State(state): State<AppState>,
    Query(query): Query<AtlasBoundaryQuery>,
) -> Result<Json<AtlasSearchResult>, (StatusCode, Json<PluginEvent>)> {
    let q = query.q.trim();
    if q.len() < 2 || q.len() > 120 {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Boundary query must be between 2 and 120 characters",
        ));
    }
    let cc = query
        .country_code
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()));
    let scope_hint = query
        .scope
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "continent" | "country" | "region" | "city"))
        .unwrap_or_default();
    let lat_hint = query
        .lat
        .filter(|v| v.is_finite() && (-85.0..=85.0).contains(v));
    let lon_hint = query
        .lon
        .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v));
    let clip_bbox = match (
        query.clip_south,
        query.clip_west,
        query.clip_north,
        query.clip_east,
    ) {
        (Some(s), Some(w), Some(n), Some(e))
            if s.is_finite()
                && w.is_finite()
                && n.is_finite()
                && e.is_finite()
                && n > s
                && e > w
                && (e - w) < 170.0 =>
        {
            Some([
                s.clamp(-85.0, 85.0),
                w.clamp(-180.0, 180.0),
                n.clamp(-85.0, 85.0),
                e.clamp(-180.0, 180.0),
            ])
        }
        _ => None,
    };

    let cache = DiskCache::new(state.workspace_root.join("http_cache"));
    let clip_tag = clip_bbox
        .map(|b| format!("{:.2},{:.2},{:.2},{:.2}", b[0], b[1], b[2], b[3]))
        .unwrap_or_default();
    let cache_key = format!(
        "v4:{}:{}:{}:{}:{}:{}",
        q.to_lowercase(),
        scope_hint,
        cc.as_deref().unwrap_or(""),
        lat_hint.map(|v| format!("{v:.2}")).unwrap_or_default(),
        lon_hint.map(|v| format!("{v:.2}")).unwrap_or_default(),
        clip_tag,
    );
    if let Ok(Some(bytes)) = cache.get_bytes("nominatim_boundary", &cache_key)
        && let Ok(cached) = serde_json::from_slice::<AtlasSearchResult>(&bytes)
    {
        return Ok(Json(cached));
    }

    // Watch-based singleflight coalescing with exact status/error propagation (P2-C, P1-10)
    let inflight_key = format!("boundary:{cache_key}");
    let leader_or_waiter = {
        let mut map = inflight_boundary_lookups()
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Lookup lock poisoned"))?;
        if let Some(existing_rx) = map.get(&inflight_key) {
            Err(existing_rx.clone())
        } else {
            let (tx, rx) = tokio::sync::watch::channel::<Option<SingleflightOutcome>>(None);
            map.insert(inflight_key.clone(), rx);
            Ok(tx)
        }
    };
    let mut inflight_guard = match leader_or_waiter {
        Err(mut rx) => {
            let waited = tokio::time::timeout(
                std::time::Duration::from_secs(14),
                rx.wait_for(|v| v.is_some()),
            )
            .await;
            return match waited {
                Ok(Ok(guard)) => match guard.as_ref() {
                    Some(Ok(bytes)) => {
                        let parsed: AtlasSearchResult =
                            serde_json::from_slice(bytes).map_err(|_| {
                                json_err(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "Invalid coalesced boundary payload",
                                )
                            })?;
                        Ok(Json(parsed))
                    }
                    Some(Err((code, msg))) => Err(json_err(
                        StatusCode::from_u16(*code).unwrap_or(StatusCode::BAD_GATEWAY),
                        msg.clone(),
                    )),
                    None => Err(json_err(
                        StatusCode::BAD_GATEWAY,
                        "Coalesced boundary lookup produced no outcome",
                    )),
                },
                _ => Err(json_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Coalesced boundary lookup timed out",
                )),
            };
        }
        Ok(tx) => InflightLookupGuard {
            key: inflight_key,
            tx,
            published: false,
        },
    };

    let _sem_permit = boundary_lookup_semaphore()
        .acquire_owned()
        .await
        .map_err(|_| {
            let msg = "Boundary lookup limiter closed".to_string();
            inflight_guard.publish(Err((StatusCode::SERVICE_UNAVAILABLE.as_u16(), msg.clone())));
            json_err(StatusCode::SERVICE_UNAVAILABLE, msg)
        })?;

    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "WorldForge/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/legendary-cookie/worldforge)"
        ))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| {
            let msg = "HTTP client error".to_string();
            inflight_guard.publish(Err((
                StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
                msg.clone(),
            )));
            json_err(StatusCode::INTERNAL_SERVER_ERROR, msg)
        })?;

    let threshold = match scope_hint.as_str() {
        "city" => "0.0005",
        "region" => "0.0012",
        "country" => "0.0015",
        _ => "0.002",
    };
    let mut params: Vec<(&str, String)> = vec![
        ("format", "jsonv2".to_string()),
        ("addressdetails", "1".to_string()),
        ("polygon_geojson", "1".to_string()),
        ("polygon_threshold", threshold.to_string()),
        ("limit", "8".to_string()),
        ("q", q.to_string()),
    ];
    if let Some(ref code) = cc {
        params.push(("countrycodes", code.clone()));
    }

    let resp = client
        .get("https://nominatim.openstreetmap.org/search")
        .query(&params)
        .send()
        .await
        .map_err(|_| {
            let msg = "Boundary lookup unavailable".to_string();
            inflight_guard.publish(Err((StatusCode::BAD_GATEWAY.as_u16(), msg.clone())));
            json_err(StatusCode::BAD_GATEWAY, msg)
        })?;

    let raw_bytes = read_response_bytes_bounded(resp, MAX_HTTP_BOUNDARY_BYTES)
        .await
        .map_err(|msg| {
            inflight_guard.publish(Err((StatusCode::BAD_GATEWAY.as_u16(), msg.clone())));
            json_err(StatusCode::BAD_GATEWAY, msg)
        })?;

    let items = serde_json::from_slice::<Vec<serde_json::Value>>(&raw_bytes).map_err(|_| {
        let msg = "Invalid boundary response".to_string();
        inflight_guard.publish(Err((StatusCode::BAD_GATEWAY.as_u16(), msg.clone())));
        json_err(StatusCode::BAD_GATEWAY, msg)
    })?;

    let picked = items
        .iter()
        .filter_map(|item| {
            score_boundary_candidate(item, &scope_hint, cc.as_deref(), lat_hint, lon_hint)
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, res)| res);

    let Some(mut result) = picked else {
        let msg = format!("No administrative polygon boundary matching scope found for '{q}'");
        inflight_guard.publish(Err((StatusCode::NOT_FOUND.as_u16(), msg.clone())));
        return Err(json_err(StatusCode::NOT_FOUND, msg));
    };

    if let Some(ref raw_geom) = result.geojson
        && let Some((refined_geom, refined_bbox)) =
            refine_boundary_geojson(raw_geom, clip_bbox, 4_000)
    {
        result.geojson = Some(refined_geom);
        if clip_bbox.is_some() {
            result.bbox = refined_bbox;
        }
    }

    if let Ok(bytes) = serde_json::to_vec(&result) {
        let _ = cache.put_bytes("nominatim_boundary", &cache_key, &bytes);
        inflight_guard.publish(Ok(bytes));
    }
    Ok(Json(result))
}

/// Authoritative Rust sector planner endpoint so Studio UI matches backend exact counts,
/// Transverse Mercator projection, and antimeridian splits 1:1 (P1-01, P1-02, P1-03, P2-F).
async fn atlas_plan_sectors(
    Json(req): Json<AtlasPlanSectorsRequest>,
) -> Result<Json<AtlasPlanSectorsResponse>, (StatusCode, Json<PluginEvent>)> {
    if !req.anchor_lat.is_finite()
        || !req.anchor_lon.is_finite()
        || !(-85.0512..=85.0512).contains(&req.anchor_lat)
        || !(-180.0..=180.0).contains(&req.anchor_lon)
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Invalid anchor_lat / anchor_lon coordinates",
        ));
    }
    let polys = parse_boundary_polygons(&req.boundary_geojson)
        .map_err(|msg| json_err(StatusCode::BAD_REQUEST, msg))?;
    let max_tiles = req
        .max_tiles
        .unwrap_or(MAX_BUILD_TILES)
        .clamp(1, MAX_BUILD_TILES);
    let anchor_lat = req.anchor_lat;
    let anchor_lon = req.anchor_lon;
    let scale = req.scale;

    let plan = spawn_preview_blocking(
        planner_semaphore(),
        "Sector planner worker panicked",
        move || {
            select_polygon_tiles_cancellable(&polys, anchor_lat, anchor_lon, scale, max_tiles, None)
                .map_err(|msg| json_err(StatusCode::UNPROCESSABLE_ENTITY, msg))
        },
    )
    .await?;

    Ok(Json(AtlasPlanSectorsResponse {
        total_land_tiles: plan.total_land_tiles,
        selected_tiles: plan.tile_ids.len(),
        is_exact: plan.is_exact,
        tile_ids: plan.tile_ids,
        preview_rects: plan.preview_rects,
        preview_sectors: plan.preview_sectors,
        query_bbox: plan.query_bbox,
        query_bboxes: plan.query_bboxes,
    }))
}

async fn get_project_boundary(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&id) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid project id"));
    }
    let proj_dir = state.workspace_root.join("projects").join(&id);
    let boundary_path = proj_dir.join("boundary.geojson");
    let meta = std::fs::symlink_metadata(&boundary_path).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("No saved boundary geometry for project '{id}'"),
        )
    })?;
    if !meta.is_file() || meta.len() > (16 * 1024 * 1024) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Invalid boundary sidecar file",
        ));
    }
    let raw = std::fs::read_to_string(&boundary_path)
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to read boundary"))?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Corrupt boundary JSON"))?;
    Ok(Json(val))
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

    let max_tiles = req.max_tiles.unwrap_or(8).clamp(1, MAX_ROUTE_TILES);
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
) -> Result<Json<GeofabrikResponse>, (StatusCode, Json<PluginEvent>)> {
    let Some(spec) = geofabrik_spec_for_key(&req.country_code) else {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "No direct Geofabrik/OSM extract mapped for '{}'. Download a custom regional .osm.pbf from https://download.geofabrik.de/ and select it via Browse.",
                req.country_code
            ),
        ));
    };

    let global_permit = global_pbf_download_semaphore()
        .try_acquire_owned()
        .map_err(|_| {
            json_err(
                StatusCode::TOO_MANY_REQUESTS,
                "At most 2 .osm.pbf downloads may run simultaneously; wait or cancel an active download first",
            )
        })?;

    let dest_dir = state.workspace_root.join("pbf_cache");
    let _ = std::fs::create_dir_all(&dest_dir);
    let (target_pbf_path, _) = pbf_cache_paths(spec, &dest_dir);
    let op_key = canonical_pbf_op_key(&target_pbf_path);
    let stem = pbf_canonical_stem(spec);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut map = active_pbf_ops()
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF op lock poisoned"))?;
        if let Some(existing) = map.get(&op_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Cannot start download for {} (.osm.pbf) while {} is already active on this file",
                    spec.label,
                    existing.label()
                ),
            ));
        }
        map.insert(
            op_key.clone(),
            ActivePbfOp::Download {
                stem,
                cancel: cancel.clone(),
            },
        );
    }
    let lease = Arc::new(PbfDownloadLease {
        key: op_key,
        cancel: cancel.clone(),
        _global_permit: global_permit,
    });
    let mut disconnect_guard = PbfDisconnectCancel {
        cancel: cancel.clone(),
        completed: false,
    };
    let requested_streams = req
        .streams
        .filter(|&n| n >= 1)
        .map(|n| n.min(MAX_PBF_STREAMS));
    let stream_hint = requested_streams.unwrap_or_else(|| resolve_auto_pbf_streams(spec.url, None));
    let progress_id = format!("pbf_download:{}", spec.key);
    emit_transfer_progress(
        &state.progress_tx,
        &progress_id,
        "pbf",
        0,
        &format!(
            "Checking latest {} .osm.pbf ({}, {} streams)...",
            spec.label,
            if spec.approx_mb >= 1024 {
                format!("~{:.1} GB", spec.approx_mb as f64 / 1024.0)
            } else {
                format!("~{} MB", spec.approx_mb)
            },
            stream_hint
        ),
        PbfDownloadProgress {
            target_streams: stream_hint,
            ..Default::default()
        },
    );

    let tx_prog = state.progress_tx.clone();
    let label = spec.label;
    let lease_for_worker = lease.clone();
    let progress_id_worker = progress_id.clone();
    let dl_res = download_geofabrik_pbf_with_progress(
        spec.key,
        &dest_dir,
        req.force_refresh,
        requested_streams,
        Some(cancel.clone()),
        move |p| {
            let _hold_lease = &lease_for_worker;
            let done_mb = p.downloaded_bytes as f64 / (1024.0 * 1024.0);
            let speed_txt = format_speed_short(p.speed_bps);
            let eta_txt = p
                .eta_seconds
                .map(|s| format!("ETA {}", format_eta_short(s)))
                .unwrap_or_default();
            let stream_txt = if p.active_streams > 1 {
                format!("{} streams", p.active_streams)
            } else if p.active_streams == 1 {
                "1 stream".to_string()
            } else {
                String::new()
            };
            let extras: Vec<String> = [speed_txt, stream_txt, eta_txt]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            let suffix = if extras.is_empty() {
                String::new()
            } else {
                format!(" · {}", extras.join(" · "))
            };
            let (pct, msg) = if let Some(total) = p.total_bytes.filter(|&t| t > 0) {
                let pct_f = ((p.downloaded_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
                let total_str = if total >= 1024 * 1024 * 1024 {
                    format!("{:.2} GB", total as f64 / (1024.0 * 1024.0 * 1024.0))
                } else {
                    format!("{:.1} MB", total as f64 / (1024.0 * 1024.0))
                };
                let done_str = if p.downloaded_bytes >= 1024 * 1024 * 1024 {
                    format!(
                        "{:.2} GB",
                        p.downloaded_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                    )
                } else {
                    format!("{done_mb:.1} MB")
                };
                (
                    pct_f.round() as usize,
                    format!(
                        "Downloading latest {label} .osm.pbf: {done_str} / {total_str} ({pct_f:.1}%){suffix}"
                    ),
                )
            } else {
                (
                    0usize,
                    format!("Downloading latest {label} .osm.pbf: {done_mb:.1} MB{suffix}..."),
                )
            };
            emit_transfer_progress(&tx_prog, &progress_id_worker, "pbf", pct, &msg, p);
        },
    )
    .await;

    disconnect_guard.completed = true;
    drop(lease);

    let res = match dl_res {
        Ok(r) => r,
        Err(e) => {
            if cancel.load(Ordering::Relaxed) {
                return Err(json_err(StatusCode::CONFLICT, e.to_string()));
            }
            if wf_sources::osm::is_pbf_lock_conflict_error(&e) {
                return Err(json_err(StatusCode::CONFLICT, e.to_string()));
            }
            return Err(json_err(
                StatusCode::BAD_GATEWAY,
                format!("Failed to download latest {} .osm.pbf: {e}", spec.label),
            ));
        }
    };

    let cache_note = if res.cached {
        if res.verified_online {
            ", already up to date"
        } else {
            ", cached offline (freshness check unreachable)"
        }
    } else if res.resumed_bytes > 0 {
        ", resumed & completed"
    } else {
        ""
    };
    emit_transfer_progress(
        &state.progress_tx,
        "pbf_download",
        "pbf",
        100,
        &format!(
            "{} latest .osm.pbf ready ({:.1} MB{cache_note})",
            res.label,
            res.bytes as f64 / (1024.0 * 1024.0),
        ),
        PbfDownloadProgress {
            downloaded_bytes: res.bytes,
            total_bytes: Some(res.bytes),
            resumed_bytes: res.resumed_bytes,
            speed_bps: 0.0,
            eta_seconds: Some(0),
            active_streams: 0,
            target_streams: res.streams_used,
        },
    );
    let resolved_res_path = std::fs::canonicalize(&res.path).unwrap_or_else(|_| res.path.clone());
    let display_path = strip_windows_verbatim_prefix(&resolved_res_path);
    {
        let ws = state.workspace_root.clone();
        let dp = display_path.clone();
        let _ = tokio::task::spawn_blocking(move || remember_pbf_in_settings(&ws, &dp)).await;
    }
    Ok(Json(GeofabrikResponse {
        path: display_path,
        bytes: res.bytes,
        cached: res.cached,
        verified_online: res.verified_online,
        resumed_bytes: res.resumed_bytes,
        streams_used: res.streams_used,
        last_modified: res.last_modified,
        key: res.key.to_string(),
        label: res.label.to_string(),
    }))
}

async fn discard_geofabrik_partial(
    State(state): State<AppState>,
    Json(req): Json<DiscardPartialRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let trimmed = req.country_code.trim();
    let Some(spec) = geofabrik_spec_for_key(trimmed) else {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Unknown .osm.pbf extract key '{trimmed}'"),
        ));
    };
    let pbf_dir = state.workspace_root.join("pbf_cache");
    let (target_pbf_path, _) = pbf_cache_paths(spec, &pbf_dir);
    let op_key = canonical_pbf_op_key(&target_pbf_path);
    let sentinel = Arc::new(AtomicBool::new(false));
    {
        let mut map = active_pbf_ops()
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF op lock poisoned"))?;
        if let Some(existing) = map.get(&op_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Cannot discard partial download for {} while {} is active on this file",
                    spec.label,
                    existing.label()
                ),
            ));
        }
        map.insert(op_key.clone(), ActivePbfOp::Discard(sentinel.clone()));
    }
    let _guard = PbfOpSentinelGuard {
        key: op_key,
        token: sentinel,
    };

    let res = tokio::task::spawn_blocking(move || discard_pbf_partial(spec, &pbf_dir))
        .await
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Task error: {e}"),
            )
        })?;
    res.map_err(|e| {
        let code = if wf_sources::osm::is_pbf_lock_conflict_error(&e) {
            StatusCode::CONFLICT
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        json_err(
            code,
            format!("Could not discard partial download for {}: {e}", spec.label),
        )
    })?;
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!("Discarded saved partial download for {}", spec.label),
        data: None,
    }))
}

// =========================================================================
// 1-Click In-App Self-Updater (GitHub Releases + Mandatory SHA-256 Verify)
// =========================================================================

const GITHUB_RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/legendary-cookie/worldforge/releases/latest";
const GITHUB_RELEASES_PAGE: &str = "https://github.com/legendary-cookie/worldforge/releases";
const GITHUB_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/legendary-cookie/worldforge/releases/download/";
const MAX_APP_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;

fn parse_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let main = clean.split(['-', '+']).next()?;
    let mut parts = main.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver_triple(current), parse_semver_triple(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

fn parse_sha256_sidecar(raw: &str) -> Option<String> {
    let tok = raw.split_whitespace().next()?.trim().to_ascii_lowercase();
    if tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(tok)
    } else {
        None
    }
}

fn is_trusted_release_download_url(url: &str) -> bool {
    url.starts_with(GITHUB_RELEASE_DOWNLOAD_PREFIX)
}

fn is_trusted_github_api_host(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("api.github.com"))
}

fn is_trusted_github_asset_host(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    // Exact allowlist only (no wildcard *.githubusercontent.com; P1-2)
    h == "github.com"
        || h == "objects.githubusercontent.com"
        || h == "release-assets.githubusercontent.com"
}

fn build_github_api_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 4 {
            return attempt.error("Too many redirects on GitHub Releases API");
        }
        if !is_trusted_github_api_host(attempt.url()) {
            let bad = attempt.url().to_string();
            return attempt.error(format!("Refusing untrusted GitHub API redirect: {bad}"));
        }
        attempt.follow()
    })
}

fn build_github_asset_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 6 {
            return attempt.error("Too many redirects on release asset download");
        }
        if !is_trusted_github_asset_host(attempt.url()) {
            let bad = attempt.url().to_string();
            return attempt.error(format!("Refusing untrusted release asset redirect: {bad}"));
        }
        attempt.follow()
    })
}

struct ParsedLatestRelease {
    info: AppUpdateInfo,
    installer_url: Option<String>,
    sha256_url: Option<String>,
}

fn select_paired_release_assets(
    assets: &[serde_json::Value],
) -> (Option<String>, Option<u64>, Option<String>, Option<String>) {
    let mut trusted: Vec<(&str, &str, Option<u64>)> = Vec::new();
    for a in assets {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let dl = a
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !name.is_empty() && is_trusted_release_download_url(dl) {
            trusted.push((name, dl, a.get("size").and_then(|v| v.as_u64())));
        }
    }
    // Find Windows x64 NSIS installer and require its EXACT matching `<name>.sha256` sidecar (P2-6)
    for &(name, dl, sz) in &trusted {
        if name.ends_with("x64-setup.exe") {
            let expected_sha_name = format!("{name}.sha256");
            let sha_dl = trusted
                .iter()
                .find(|&&(sn, _, _)| sn == expected_sha_name)
                .map(|&(_, sdl, _)| sdl.to_string());
            return (Some(name.to_string()), sz, Some(dl.to_string()), sha_dl);
        }
    }
    (None, None, None, None)
}

async fn fetch_latest_github_release() -> Result<ParsedLatestRelease, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "WorldForge/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/legendary-cookie/worldforge)"
        ))
        .redirect(build_github_api_redirect_policy())
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let resp = client
        .get(GITHUB_RELEASES_LATEST_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub Releases: {e}"))?;
    if !resp.status().is_success() || !is_trusted_github_api_host(resp.url()) {
        return Err(format!("GitHub Releases returned HTTP {}", resp.status()));
    }
    let raw_bytes = read_response_bytes_bounded(resp, 512 * 1024).await?;
    let json: serde_json::Value = serde_json::from_slice(&raw_bytes)
        .map_err(|_| "Invalid GitHub release JSON".to_string())?;

    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let latest_version = tag.trim_start_matches(['v', 'V']).to_string();
    let release_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with("https://github.com/legendary-cookie/worldforge/releases/"))
        .unwrap_or(GITHUB_RELEASES_PAGE)
        .to_string();
    let release_notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(1200)
        .collect::<String>();

    let (asset_name, asset_bytes, installer_url, sha256_url) = json
        .get("assets")
        .and_then(|a| a.as_array())
        .map(|arr| select_paired_release_assets(arr))
        .unwrap_or((None, None, None, None));

    let update_available = is_newer_version(&current, &latest_version);
    Ok(ParsedLatestRelease {
        info: AppUpdateInfo {
            current_version: current,
            latest_version: if latest_version.is_empty() {
                None
            } else {
                Some(latest_version)
            },
            update_available,
            release_url,
            release_notes,
            asset_name,
            asset_bytes,
            has_sha256: sha256_url.is_some(),
            in_place_supported: cfg!(target_os = "windows"),
            check_error: None,
        },
        installer_url,
        sha256_url,
    })
}

fn app_update_cache() -> &'static Mutex<Option<(std::time::Instant, bool, AppUpdateInfo)>> {
    static CACHE: OnceLock<Mutex<Option<(std::time::Instant, bool, AppUpdateInfo)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn app_update_cache_is_fresh(elapsed: std::time::Duration, is_ok: bool, force_check: bool) -> bool {
    let ttl = if !is_ok || force_check {
        std::time::Duration::from_secs(30)
    } else {
        std::time::Duration::from_secs(900)
    };
    elapsed < ttl
}

fn app_update_check_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn app_update_inflight() -> &'static AtomicBool {
    static FLAG: OnceLock<AtomicBool> = OnceLock::new();
    FLAG.get_or_init(|| AtomicBool::new(false))
}

async fn app_update_check(Query(q): Query<AppUpdateQuery>) -> Json<AppUpdateInfo> {
    let force_check = q
        .force
        .as_deref()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    // Coalesce concurrent checks and enforce a 30s minimum outbound cooldown for BOTH success
    // and failure responses even with force=true (P2-5)
    let _singleflight = app_update_check_lock().lock().await;
    if let Ok(guard) = app_update_cache().lock()
        && let Some((ts, is_ok, ref cached)) = *guard
        && app_update_cache_is_fresh(ts.elapsed(), is_ok, force_check)
    {
        return Json(cached.clone());
    }

    match fetch_latest_github_release().await {
        Ok(parsed) => {
            if let Ok(mut guard) = app_update_cache().lock() {
                *guard = Some((std::time::Instant::now(), true, parsed.info.clone()));
            }
            Json(parsed.info)
        }
        Err(err) => {
            let err_info = AppUpdateInfo {
                current_version: env!("CARGO_PKG_VERSION").to_string(),
                latest_version: None,
                update_available: false,
                release_url: GITHUB_RELEASES_PAGE.to_string(),
                release_notes: String::new(),
                asset_name: None,
                asset_bytes: None,
                has_sha256: false,
                in_place_supported: cfg!(target_os = "windows"),
                check_error: Some(err),
            };
            if let Ok(mut guard) = app_update_cache().lock() {
                *guard = Some((std::time::Instant::now(), false, err_info.clone()));
            }
            Json(err_info)
        }
    }
}

/// Opens a verified installer file in read-only share-locked mode (`FILE_SHARE_READ` on Windows,
/// denying concurrent write/delete!) and hashes the exact on-disk bytes from that immutable handle
/// so no process can substitute the executable between verification and launch (P1-1 TOCTOU guard).
fn open_locked_and_verify_installer(
    path: &std::path::Path,
    expected_sha256: &str,
) -> Result<(std::fs::File, String), (StatusCode, Json<PluginEvent>)> {
    ensure_not_symlink_or_reparse_strict(path, false)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1) ONLY: permits CreateProcessW to map image while blocking write/delete
        opts.share_mode(1);
    }
    let mut file = opts.open(path).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to lock verified installer: {e}"),
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed reading staged installer for SHA-256 verification: {e}"),
            )
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if actual != expected_sha256 {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            format!(
                "On-disk SHA-256 verification FAILED (expected {expected_sha256}, got {actual}); refusing to launch"
            ),
        ));
    }
    Ok((file, actual))
}

async fn app_update_install(
    State(state): State<AppState>,
) -> Result<Json<AppUpdateInstallResponse>, (StatusCode, Json<PluginEvent>)> {
    use tokio::io::AsyncWriteExt;

    if app_update_inflight()
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(json_err(
            StatusCode::CONFLICT,
            "An app update download is already in progress",
        ));
    }
    struct UpdateFlagGuard;
    impl Drop for UpdateFlagGuard {
        fn drop(&mut self) {
            app_update_inflight().store(false, Ordering::SeqCst);
        }
    }
    let _flag_guard = UpdateFlagGuard;

    let parsed = fetch_latest_github_release()
        .await
        .map_err(|e| json_err(StatusCode::BAD_GATEWAY, e))?;
    if !parsed.info.update_available {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "WorldForge Studio v{} is already up to date",
                parsed.info.current_version
            ),
        ));
    }
    let Some(installer_url) = parsed.installer_url else {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Latest GitHub release does not include a Windows x64 installer asset",
        ));
    };
    let Some(sha_url) = parsed.sha256_url else {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Latest GitHub release is missing its .sha256 checksum file; refusing unverified installer download",
        ));
    };
    let raw_asset_name = parsed
        .info
        .asset_name
        .as_deref()
        .unwrap_or("WorldForge_Studio_update_x64-setup.exe");
    let safe_name: String = raw_asset_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '-' | '_' | ' '))
        .collect();
    if !safe_name.ends_with(".exe") || safe_name.contains("..") {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Invalid installer filename on release",
        ));
    }

    let dl_client = reqwest::Client::builder()
        .user_agent(concat!(
            "WorldForge/",
            env!("CARGO_PKG_VERSION"),
            " (+https://github.com/legendary-cookie/worldforge)"
        ))
        .redirect(build_github_asset_redirect_policy())
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("HTTP error: {e}"),
            )
        })?;

    // 1. Download & parse mandatory SHA-256 sidecar first
    let sha_resp = dl_client.get(&sha_url).send().await.map_err(|e| {
        json_err(
            StatusCode::BAD_GATEWAY,
            format!("SHA-256 fetch failed: {e}"),
        )
    })?;
    if !sha_resp.status().is_success() || !is_trusted_github_asset_host(sha_resp.url()) {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Refusing untrusted or unavailable .sha256 release sidecar",
        ));
    }
    let sha_bytes = read_response_bytes_bounded(sha_resp, 4096)
        .await
        .map_err(|e| json_err(StatusCode::BAD_GATEWAY, e))?;
    let expected_sha256 = parse_sha256_sidecar(&String::from_utf8_lossy(&sha_bytes))
        .ok_or_else(|| json_err(StatusCode::BAD_GATEWAY, "Malformed .sha256 checksum file"))?;

    // 2. Stage NSIS installer into a reparse-checked directory using an unpredictable, exclusively
    //    created filename (create_new(true)) so no attacker can pre-plant a symlink or predictable file (P1-1)
    let updates_dir = state.workspace_root.join("updates");
    ensure_dir_chain_no_reparse(&state.workspace_root, &updates_dir)?;
    tokio::fs::create_dir_all(&updates_dir)
        .await
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Dir error: {e}")))?;
    ensure_dir_chain_no_reparse(&state.workspace_root, &updates_dir)?;

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let unique_stem = safe_name
        .strip_suffix(".exe")
        .unwrap_or("WorldForge_update");
    let final_path = updates_dir.join(format!("{unique_stem}-{}.exe", hex::encode(rand_bytes)));

    struct UpdatePartGuard {
        path: PathBuf,
        armed: bool,
    }
    impl Drop for UpdatePartGuard {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
    let mut part_guard = UpdatePartGuard {
        path: final_path.clone(),
        armed: true,
    };

    let version_str = parsed
        .info
        .latest_version
        .clone()
        .unwrap_or_else(|| "latest".to_string());
    emit_transfer_progress(
        &state.progress_tx,
        "app_update",
        "update",
        0,
        &format!("Downloading WorldForge Studio v{version_str} installer..."),
        PbfDownloadProgress {
            total_bytes: parsed.info.asset_bytes,
            active_streams: 1,
            target_streams: 1,
            ..Default::default()
        },
    );

    let mut resp = dl_client.get(&installer_url).send().await.map_err(|e| {
        json_err(
            StatusCode::BAD_GATEWAY,
            format!("Installer fetch failed: {e}"),
        )
    })?;
    if !resp.status().is_success() || !is_trusted_github_asset_host(resp.url()) {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Refusing untrusted or unavailable installer download URL",
        ));
    }
    let expected_len = resp.content_length().or(parsed.info.asset_bytes);
    if let Some(len) = expected_len
        && len > MAX_APP_INSTALLER_BYTES
    {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            "Installer exceeds 512 MiB safety limit",
        ));
    }

    let fp_create = final_path.clone();
    let std_file = tokio::task::spawn_blocking(move || {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Exclusive write lock (share_mode 0) while streaming installer bytes (P1-1)
            opts.share_mode(0);
        }
        opts.open(&fp_create)
    })
    .await
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Task error: {e}"),
        )
    })?
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Exclusive installer create error: {e}"),
        )
    })?;
    let file = tokio::fs::File::from_std(std_file);
    let mut writer = tokio::io::BufWriter::with_capacity(256 * 1024, file);
    let mut hasher = Sha256::new();
    let mut copied: u64 = 0;
    let started_at = std::time::Instant::now();
    let mut last_emit = std::time::Instant::now();

    while let Some(chunk) = tokio::time::timeout(std::time::Duration::from_secs(30), resp.chunk())
        .await
        .map_err(|_| json_err(StatusCode::GATEWAY_TIMEOUT, "Update download stalled (30s)"))?
        .map_err(|e| json_err(StatusCode::BAD_GATEWAY, format!("Stream error: {e}")))?
    {
        copied = copied.saturating_add(chunk.len() as u64);
        if copied > MAX_APP_INSTALLER_BYTES {
            return Err(json_err(
                StatusCode::BAD_GATEWAY,
                "Installer stream exceeded 512 MiB safety limit",
            ));
        }
        hasher.update(&chunk);
        writer.write_all(&chunk).await.map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Write error: {e}"),
            )
        })?;
        if last_emit.elapsed() >= std::time::Duration::from_millis(350) {
            let dt = started_at.elapsed().as_secs_f64().max(0.1);
            let speed = copied as f64 / dt;
            let eta = expected_len.and_then(|tot| {
                if speed >= 512.0 && tot > copied {
                    Some(((tot - copied) as f64 / speed).ceil() as u64)
                } else {
                    None
                }
            });
            let pct = expected_len
                .filter(|&t| t > 0)
                .map(|t| {
                    ((copied as f64 / t as f64) * 100.0)
                        .clamp(0.0, 100.0)
                        .round() as usize
                })
                .unwrap_or(0);
            let eta_str = eta
                .map(|s| format!(" · ETA {}", format_eta_short(s)))
                .unwrap_or_default();
            emit_transfer_progress(
                &state.progress_tx,
                "app_update",
                "update",
                pct,
                &format!(
                    "Downloading WorldForge Studio v{version_str}: {:.1} MB ({pct}%) · {}{eta_str}",
                    copied as f64 / (1024.0 * 1024.0),
                    format_speed_short(speed)
                ),
                PbfDownloadProgress {
                    downloaded_bytes: copied,
                    total_bytes: expected_len,
                    resumed_bytes: 0,
                    speed_bps: speed,
                    eta_seconds: eta,
                    active_streams: 1,
                    target_streams: 1,
                },
            );
            last_emit = std::time::Instant::now();
        }
    }
    writer.flush().await.map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Flush error: {e}"),
        )
    })?;
    drop(writer);

    let stream_sha256 = hex::encode(hasher.finalize());
    if stream_sha256 != expected_sha256 {
        return Err(json_err(
            StatusCode::BAD_GATEWAY,
            format!(
                "SHA-256 verification FAILED for v{version_str} installer (expected {expected_sha256}, got {stream_sha256}); download discarded"
            ),
        ));
    }

    // Re-open with FILE_SHARE_READ-only lock (blocking concurrent write/delete) and verify exact on-disk
    // SHA-256 directly through that immutable handle, keeping it held across Command::spawn() (P1-1)!
    let fp_verify = final_path.clone();
    let exp_sha_verify = expected_sha256.clone();
    let (_locked_handle, actual_sha256) = tokio::task::spawn_blocking(move || {
        open_locked_and_verify_installer(&fp_verify, &exp_sha_verify)
    })
    .await
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Verify task error: {e}"),
        )
    })??;
    part_guard.armed = false;

    emit_transfer_progress(
        &state.progress_tx,
        "app_update",
        "update",
        100,
        &format!(
            "WorldForge Studio v{version_str} verified (SHA-256 OK) — launching in-place installer..."
        ),
        PbfDownloadProgress {
            downloaded_bytes: copied,
            total_bytes: Some(copied),
            resumed_bytes: 0,
            speed_bps: 0.0,
            eta_seconds: Some(0),
            active_streams: 0,
            target_streams: 1,
        },
    );

    #[cfg(target_os = "windows")]
    let launched = std::process::Command::new(&final_path).spawn().is_ok();
    #[cfg(not(target_os = "windows"))]
    let launched = false;
    drop(_locked_handle);

    Ok(Json(AppUpdateInstallResponse {
        version: version_str,
        installer_path: final_path.to_string_lossy().to_string(),
        bytes: copied,
        sha256: actual_sha256,
        launched,
        release_url: parsed.info.release_url,
    }))
}

async fn cancel_geofabrik_download(
    req: Option<Json<CancelGeofabrikRequest>>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let target = match req.and_then(|Json(r)| r.country_code) {
        Some(raw) => {
            let trimmed = raw.trim();
            let Some(spec) = geofabrik_spec_for_key(trimmed) else {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!("Unknown .osm.pbf extract key '{trimmed}'"),
                ));
            };
            Some(pbf_canonical_stem(spec))
        }
        None => None,
    };
    let cancelled_count = cancel_active_pbf_downloads_for(target.as_deref());
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: if cancelled_count > 0 {
            format!("Cancelled {cancelled_count} active .osm.pbf download(s)")
        } else {
            "No active .osm.pbf download to cancel".to_string()
        },
        data: Some(serde_json::json!({ "cancelled_count": cancelled_count })),
    }))
}

// =========================================================================
// Persistent App Preferences (`settings.json`) & Incremental `.osc.gz` Delta API
// =========================================================================

const ALLOWED_PBF_STREAMS: &[usize] = &[0, 4, 8, 16, 32, 64, 100];
const MAX_SAVED_PBF_PATHS: usize = 12;

fn app_settings_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn strip_windows_verbatim_prefix(p: &std::path::Path) -> String {
    let raw = p.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return rest.to_string();
            }
        }
    }
    raw
}

fn path_dedup_key(raw: &str) -> String {
    #[cfg(windows)]
    {
        raw.trim().replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim().to_string()
    }
}

fn prepend_saved_pbf(list: &mut Vec<String>, path: &str) {
    let key = path_dedup_key(path);
    list.retain(|existing| path_dedup_key(existing) != key);
    list.insert(0, path.to_string());
    if list.len() > MAX_SAVED_PBF_PATHS {
        list.truncate(MAX_SAVED_PBF_PATHS);
    }
}

fn read_app_settings_unlocked(workspace_root: &std::path::Path) -> AppSettings {
    let path = workspace_root.join("settings.json");
    if let Ok(meta) = std::fs::symlink_metadata(&path)
        && (meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 * 1024)
    {
        return AppSettings::default();
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && (meta.file_attributes() & 0x0400) != 0
        {
            return AppSettings::default();
        }
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return AppSettings::default();
    };
    let mut parsed: AppSettings = serde_json::from_slice(&bytes).unwrap_or_default();
    if !matches!(
        parsed.preferred_source_kind.as_str(),
        "live" | "pbf" | "demo"
    ) {
        parsed.preferred_source_kind = default_preferred_source_kind();
    }
    if !ALLOWED_PBF_STREAMS.contains(&parsed.pbf_streams) {
        parsed.pbf_streams = 0;
    }
    if !matches!(parsed.game_target.as_str(), "ets2" | "ats") {
        parsed.game_target = default_game_target();
    }
    if !matches!(parsed.theme.as_str(), "dark" | "light") {
        parsed.theme = default_theme();
    }
    parsed.saved_pbf_paths.truncate(MAX_SAVED_PBF_PATHS);
    parsed
}

fn save_app_settings_unlocked(
    workspace_root: &std::path::Path,
    settings: &AppSettings,
) -> Result<(), (StatusCode, Json<PluginEvent>)> {
    use std::io::Write;
    ensure_dir_chain_no_reparse(workspace_root, workspace_root)?;
    std::fs::create_dir_all(workspace_root).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to ensure workspace directory: {e}"),
        )
    })?;
    let dst = workspace_root.join("settings.json");
    if dst.exists() {
        ensure_not_symlink_or_reparse_strict(&dst, false)?;
    }
    let mut rb = [0u8; 8];
    let _ = getrandom::fill(&mut rb);
    let suffix = hex::encode(rb);
    let tmp = workspace_root.join(format!("settings.json.tmp.{suffix}"));
    let payload = serde_json::to_vec_pretty(settings).map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to serialize app settings: {e}"),
        )
    })?;
    {
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to create temporary settings file: {e}"),
                )
            })?;
        f.write_all(&payload).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to write settings file: {e}"),
            )
        })?;
        f.sync_all().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to flush settings file: {e}"),
            )
        })?;
    }
    #[cfg(windows)]
    {
        let bak = workspace_root.join(format!("settings.json.bak.{suffix}"));
        let had = dst.exists();
        if had && let Err(e) = std::fs::rename(&dst, &bak) {
            let _ = std::fs::remove_file(&tmp);
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to stage previous settings.json: {e}"),
            ));
        }
        if let Err(e) = std::fs::rename(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            if had {
                let _ = std::fs::rename(&bak, &dst);
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to commit settings.json: {e}"),
            ));
        }
        if had {
            let _ = std::fs::remove_file(&bak);
        }
    }
    #[cfg(not(windows))]
    {
        if let Err(e) = std::fs::rename(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to commit settings.json: {e}"),
            ));
        }
        if let Ok(dir_f) = std::fs::File::open(workspace_root) {
            let _ = dir_f.sync_all();
        }
    }
    Ok(())
}

fn remember_pbf_in_settings(workspace_root: &std::path::Path, display_path: &str) {
    let Ok(_guard) = app_settings_mutex().lock() else {
        return;
    };
    let clean_path = validate_pbf_path(display_path)
        .map(|c| strip_windows_verbatim_prefix(&c))
        .unwrap_or_else(|_| display_path.to_string());
    let mut settings = read_app_settings_unlocked(workspace_root);
    settings.default_pbf_path = Some(clean_path.clone());
    settings.preferred_source_kind = "pbf".to_string();
    prepend_saved_pbf(&mut settings.saved_pbf_paths, &clean_path);
    settings.revision = settings.revision.saturating_add(1);
    let _ = save_app_settings_unlocked(workspace_root, &settings);
}

fn build_cached_pbf_entry(p: &std::path::Path, in_cache: bool) -> CachedPbfEntry {
    let display = strip_windows_verbatim_prefix(p);
    let filename = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("local.osm.pbf")
        .to_string();
    let meta_opt = std::fs::metadata(p).ok().filter(|m| m.is_file());
    let exists = meta_opt.is_some();
    let bytes = meta_opt.map_or(0, |m| m.len());
    let info = if exists && bytes > 64 {
        inspect_pbf_local_replication_info(p).ok()
    } else {
        None
    };
    CachedPbfEntry {
        path: display,
        filename,
        bytes,
        exists,
        in_cache,
        base_timestamp_unix: info.as_ref().and_then(|i| i.base_timestamp_unix),
        replication_supported: info
            .as_ref()
            .is_some_and(|i| i.replication_base_url.is_some()),
        cadence: info
            .as_ref()
            .map_or_else(|| "day".to_string(), |i| i.cadence.clone()),
        delta_active: info.as_ref().is_some_and(|i| i.delta_active),
        delta_sequence: info.as_ref().and_then(|i| i.delta_sequence),
        delta_timestamp_unix: info.as_ref().and_then(|i| i.delta_timestamp_unix),
        delta_applied_diffs: info.as_ref().map_or(0, |i| i.applied_diffs),
        delta_bytes: info.as_ref().map_or(0, |i| i.delta_bytes),
        pbf_generation_key: info.as_ref().map(|i| i.pbf_generation_key.clone()),
    }
}

fn build_app_settings_response(
    workspace_root: &std::path::Path,
    settings: AppSettings,
) -> AppSettingsResponse {
    let pbf_cache_dir = workspace_root.join("pbf_cache");
    let mut seen: HashSet<String> = HashSet::new();
    let mut cached_pbfs: Vec<CachedPbfEntry> = Vec::new();

    if let Ok(rd) = std::fs::read_dir(&pbf_cache_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if let Ok(sm) = std::fs::symlink_metadata(&p)
                    && (sm.file_attributes() & 0x0400) != 0
                {
                    continue;
                }
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !has_pbf_ext(name) {
                continue;
            }
            if let Ok(m) = entry.metadata()
                && m.len() <= 1024
            {
                continue;
            }
            let resolved = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            let disp = strip_windows_verbatim_prefix(&resolved);
            if seen.insert(path_dedup_key(&disp)) {
                cached_pbfs.push(build_cached_pbf_entry(&resolved, true));
            }
        }
    }

    let mut extra_paths: Vec<&str> = Vec::new();
    if let Some(ref dp) = settings.default_pbf_path {
        extra_paths.push(dp.as_str());
    }
    for sp in &settings.saved_pbf_paths {
        extra_paths.push(sp.as_str());
    }
    for raw in extra_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || is_unc_or_device_path(trimmed)
            || trimmed.starts_with(r"\\?\")
            || !has_pbf_ext(trimmed)
        {
            continue;
        }
        let resolved_opt = validate_pbf_path(trimmed).ok();
        let effective = resolved_opt
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(trimmed));
        let disp = strip_windows_verbatim_prefix(effective);
        let key = path_dedup_key(&disp);
        if seen.insert(key) {
            cached_pbfs.push(build_cached_pbf_entry(effective, false));
        }
    }

    // Sort: planet-latest.osm.pbf first, then largest existing files first
    cached_pbfs.sort_by(|a, b| {
        let a_planet = a.filename.eq_ignore_ascii_case("planet-latest.osm.pbf");
        let b_planet = b.filename.eq_ignore_ascii_case("planet-latest.osm.pbf");
        b_planet
            .cmp(&a_planet)
            .then_with(|| b.exists.cmp(&a.exists))
            .then_with(|| b.bytes.cmp(&a.bytes))
            .then_with(|| a.filename.cmp(&b.filename))
    });

    let mut saved_pbf_missing = false;
    let effective_pbf_path = if let Some(ref saved) = settings.default_pbf_path {
        if let Ok(canon) = validate_pbf_path(saved) {
            Some(strip_windows_verbatim_prefix(&canon))
        } else {
            saved_pbf_missing = true;
            cached_pbfs
                .iter()
                .find(|c| c.exists)
                .map(|c| c.path.clone())
        }
    } else {
        cached_pbfs
            .iter()
            .find(|c| c.exists && c.in_cache)
            .or_else(|| cached_pbfs.iter().find(|c| c.exists))
            .map(|c| c.path.clone())
    };

    AppSettingsResponse {
        settings,
        effective_pbf_path,
        saved_pbf_missing,
        case_insensitive_paths: cfg!(windows),
        cached_pbfs,
    }
}

async fn get_app_settings(
    State(state): State<AppState>,
) -> Result<Json<AppSettingsResponse>, (StatusCode, Json<PluginEvent>)> {
    let ws = state.workspace_root.clone();
    let resp = tokio::task::spawn_blocking(move || {
        let _guard = app_settings_mutex().lock().ok();
        let settings = read_app_settings_unlocked(&ws);
        build_app_settings_response(&ws, settings)
    })
    .await
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Task error: {e}"),
        )
    })?;
    Ok(Json(resp))
}

async fn put_app_settings(
    State(state): State<AppState>,
    Json(req): Json<UpdateAppSettingsRequest>,
) -> Result<Json<AppSettingsResponse>, (StatusCode, Json<PluginEvent>)> {
    if let Some(ref kind) = req.preferred_source_kind
        && !matches!(kind.as_str(), "live" | "pbf" | "demo")
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "preferred_source_kind must be 'live', 'pbf', or 'demo'",
        ));
    }
    if let Some(streams) = req.pbf_streams
        && !ALLOWED_PBF_STREAMS.contains(&streams)
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "pbf_streams must be one of 0, 4, 8, 16, 32, 64, 100",
        ));
    }
    if let Some(ref g) = req.game_target
        && !matches!(g.as_str(), "ets2" | "ats")
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "game_target must be 'ets2' or 'ats'",
        ));
    }
    if let Some(ref th) = req.theme
        && !matches!(th.as_str(), "dark" | "light")
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "theme must be 'dark' or 'light'",
        ));
    }
    if let Some(ref auto_map) = req.atlas19_auto_install_by_game {
        for k in auto_map.keys() {
            if !matches!(k.as_str(), "ets2" | "ats") {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!("Unsupported game key '{k}' in atlas19_auto_install_by_game"),
                ));
            }
        }
    }
    let validated_default_pbf = match req.default_pbf_path.as_deref() {
        Some(raw) if raw.trim().is_empty() => Some(None),
        Some(raw) => {
            let canon = validate_pbf_path(raw)?;
            Some(Some(strip_windows_verbatim_prefix(&canon)))
        }
        None => None,
    };
    let validated_saved_list = if let Some(ref list) = req.saved_pbf_paths {
        let mut clean = Vec::new();
        for raw in list.iter().take(MAX_SAVED_PBF_PATHS) {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            if is_unc_or_device_path(t) || t.starts_with(r"\\?\") || !has_pbf_ext(t) {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!("Invalid saved PBF path '{t}'"),
                ));
            }
            let key = path_dedup_key(t);
            if !clean.iter().any(|c: &String| path_dedup_key(c) == key) {
                clean.push(t.to_string());
            }
        }
        Some(clean)
    } else {
        None
    };

    let ws = state.workspace_root.clone();
    let resp = tokio::task::spawn_blocking(
        move || -> Result<AppSettingsResponse, (StatusCode, Json<PluginEvent>)> {
            let _guard = app_settings_mutex().lock().map_err(|_| {
                json_err(StatusCode::INTERNAL_SERVER_ERROR, "Settings lock poisoned")
            })?;
            let mut settings = read_app_settings_unlocked(&ws);
            if let Some(expected_rev) = req.expected_revision
                && settings.revision != expected_rev
            {
                return Err((
                    StatusCode::CONFLICT,
                    Json(PluginEvent {
                        status: "error".to_string(),
                        message: format!(
                            "Settings revision mismatch (expected {expected_rev}, current {})",
                            settings.revision
                        ),
                        data: Some(serde_json::json!({
                            "current_revision": settings.revision
                        })),
                    }),
                ));
            }
            if req.clear_default_pbf_path == Some(true) {
                settings.default_pbf_path = None;
            }
            if let Some(new_default) = validated_default_pbf {
                settings.default_pbf_path = new_default.clone();
                if let Some(ref dp) = new_default {
                    prepend_saved_pbf(&mut settings.saved_pbf_paths, dp);
                }
            }
            if let Some(list) = validated_saved_list {
                settings.saved_pbf_paths = list;
                if let Some(ref dp) = settings.default_pbf_path {
                    prepend_saved_pbf(&mut settings.saved_pbf_paths, dp);
                }
            }
            if let Some(ref rem) = req.remove_saved_pbf_path {
                let rk = path_dedup_key(rem);
                settings.saved_pbf_paths.retain(|s| path_dedup_key(s) != rk);
                if settings
                    .default_pbf_path
                    .as_deref()
                    .is_some_and(|dp| path_dedup_key(dp) == rk)
                {
                    settings.default_pbf_path = None;
                }
            }
            if let Some(kind) = req.preferred_source_kind {
                settings.preferred_source_kind = kind;
            }
            if let Some(streams) = req.pbf_streams {
                settings.pbf_streams = streams;
            }
            if let Some(g) = req.game_target {
                settings.game_target = g;
            }
            if let Some(th) = req.theme {
                settings.theme = th;
            }
            if let Some(auto_map) = req.atlas19_auto_install_by_game {
                for (k, v) in auto_map {
                    settings.atlas19_auto_install_by_game.insert(k, v);
                }
            }
            settings.revision = settings.revision.saturating_add(1);
            save_app_settings_unlocked(&ws, &settings)?;
            Ok(build_app_settings_response(&ws, settings))
        },
    )
    .await
    .map_err(|e| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Task error: {e}"),
        )
    })??;

    Ok(Json(resp))
}

async fn pbf_delta_check(
    Json(req): Json<PbfDeltaPathRequest>,
) -> Result<Json<PbfDeltaCheckResult>, (StatusCode, Json<PluginEvent>)> {
    let canon = validate_pbf_path(&req.path)?;
    let display = strip_windows_verbatim_prefix(&canon);
    let mut res = check_pbf_delta_update(&canon, None).await.map_err(|e| {
        json_err(
            StatusCode::BAD_GATEWAY,
            format!("Failed to check incremental OSM updates: {e}"),
        )
    })?;
    res.path = display;
    Ok(Json(res))
}

async fn pbf_delta_apply(
    State(state): State<AppState>,
    Json(req): Json<PbfDeltaApplyRequest>,
) -> Result<Json<PbfDeltaApplyResult>, (StatusCode, Json<PluginEvent>)> {
    let canon = validate_pbf_path(&req.path)?;
    let display = strip_windows_verbatim_prefix(&canon);
    let op_key = canonical_pbf_op_key(&canon);
    let op_id = req
        .op_id
        .as_deref()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .map(str::to_string)
        .unwrap_or_else(|| {
            let mut rb = [0u8; 8];
            let _ = getrandom::fill(&mut rb);
            format!("delta_{}", hex::encode(rb))
        });

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut map = active_pbf_ops()
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF op lock poisoned"))?;
        if let Some(existing) = map.get(&op_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Cannot start incremental delta update while {} is already active on this .osm.pbf",
                    existing.label()
                ),
            ));
        }
        map.insert(
            op_key.clone(),
            ActivePbfOp::DeltaApply {
                op_id: op_id.clone(),
                cancel: cancel.clone(),
            },
        );
    }
    let _lease = PbfOpSentinelGuard {
        key: op_key,
        token: cancel.clone(),
    };
    let mut disconnect_guard = PbfDisconnectCancel {
        cancel: cancel.clone(),
        completed: false,
    };

    let filename = canon
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("local.osm.pbf")
        .to_string();
    let progress_id = format!("pbf_delta:{op_id}");
    emit_progress(
        &state.progress_tx,
        &progress_id,
        "pbf_delta",
        0,
        100,
        &format!("Checking incremental OSM diffs for {filename}..."),
    );

    let tx_prog = state.progress_tx.clone();
    let pid_prog = progress_id.clone();
    let apply_res = apply_pbf_delta_updates(&canon, Some(cancel), move |p| {
        let total = p.total_diffs.max(1) as usize;
        let cur = p.current_diff.min(p.total_diffs) as usize;
        let pct = (cur * 95 / total).min(95);
        emit_progress(&tx_prog, &pid_prog, "pbf_delta", pct, 100, &p.stage);
    })
    .await;
    disconnect_guard.completed = true;

    let mut res = apply_res.map_err(|e| {
        let status = if is_pbf_delta_lock_conflict_error(&e)
            || e.to_string().to_ascii_lowercase().contains("cancelled")
        {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_GATEWAY
        };
        json_err(status, format!("Incremental delta update failed: {e}"))
    })?;
    res.path = display.clone();
    res.status.path = display;
    emit_progress(
        &state.progress_tx,
        &progress_id,
        "pbf_delta",
        100,
        100,
        &format!(
            "Delta overlay up to date for {filename} (+{} diff{} applied, {:.1} MB downloaded)",
            res.applied_now,
            if res.applied_now == 1 { "" } else { "s" },
            res.downloaded_bytes as f64 / (1024.0 * 1024.0),
        ),
    );
    Ok(Json(res))
}

async fn pbf_delta_cancel(
    Json(req): Json<PbfDeltaCancelRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let target_op_id = req
        .op_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_key = req.path.as_deref().and_then(|raw| {
        let t = raw.trim();
        if t.is_empty() {
            return None;
        }
        let resolved = validate_pbf_path(t)
            .map(|c| canonical_pbf_op_key(&c))
            .unwrap_or_else(|_| path_dedup_key(t));
        Some(resolved)
    });
    if target_op_id.is_none() && target_key.is_none() {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Delta cancellation requires an explicit op_id or target path",
        ));
    }
    let mut cancelled = 0usize;
    if let Ok(map) = active_pbf_ops().lock() {
        for (k, op) in map.iter() {
            if let ActivePbfOp::DeltaApply { op_id, cancel } = op {
                let matches = match (&target_op_id, &target_key) {
                    (Some(req_id), _) => req_id == op_id,
                    (None, Some(req_k)) => req_k == k,
                    (None, None) => false,
                };
                if matches {
                    cancel.store(true, Ordering::Relaxed);
                    cancelled += 1;
                }
            }
        }
    }
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: if cancelled > 0 {
            format!("Cancelled {cancelled} active delta update(s)")
        } else {
            "No matching active delta update to cancel".to_string()
        },
        data: Some(serde_json::json!({ "cancelled_count": cancelled })),
    }))
}

async fn pbf_delta_delete(
    Json(req): Json<PbfDeltaPathRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let canon = validate_pbf_path(&req.path)?;
    let display = strip_windows_verbatim_prefix(&canon);
    let op_key = canonical_pbf_op_key(&canon);
    let sentinel = Arc::new(AtomicBool::new(false));
    {
        let mut map = active_pbf_ops()
            .lock()
            .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "PBF op lock poisoned"))?;
        if let Some(existing) = map.get(&op_key) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Cannot reset delta overlay while {} is active on this .osm.pbf",
                    existing.label()
                ),
            ));
        }
        map.insert(op_key.clone(), ActivePbfOp::DeltaDelete(sentinel.clone()));
    }
    let _guard = PbfOpSentinelGuard {
        key: op_key,
        token: sentinel,
    };
    let canon_clone = canon.clone();
    tokio::task::spawn_blocking(move || remove_pbf_delta_sidecars(&canon_clone))
        .await
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Task error: {e}"),
            )
        })?
        .map_err(|e| {
            let status = if is_pbf_delta_lock_conflict_error(&e) {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            json_err(status, format!("Failed to remove delta overlay: {e}"))
        })?;
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: "Removed incremental delta overlay (base .osm.pbf untouched)".to_string(),
        data: Some(serde_json::json!({ "path": display })),
    }))
}

async fn pick_pbf_dialog(State(state): State<AppState>) -> Json<PickPbfResponse> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let init_dir = state.workspace_root.join("pbf_cache");
        let out = tokio::task::spawn_blocking(move || {
            let mut cmd = std::process::Command::new("powershell");
            cmd.creation_flags(CREATE_NO_WINDOW).args([
                "-NoProfile",
                "-STA",
                "-Command",
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'OSM PBF (*.osm.pbf)|*.osm.pbf|All files (*.*)|*.*'; if ($env:WF_PBF_INIT_DIR -and (Test-Path -LiteralPath $env:WF_PBF_INIT_DIR)) { $d.InitialDirectory = $env:WF_PBF_INIT_DIR }; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }",
            ]);
            if init_dir.is_dir() {
                cmd.env("WF_PBF_INIT_DIR", &init_dir);
            }
            cmd.output().ok().and_then(|o| {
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
        let _ = state;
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
        let sidecar_exists = proj_dir.join("boundary.geojson").is_file();
        let expected_has_boundary = meta
            .as_ref()
            .and_then(|m| m.get("has_boundary").and_then(|v| v.as_bool()))
            .unwrap_or(false);
        let has_boundary = expected_has_boundary || sidecar_exists;
        let boundary_missing = expected_has_boundary && !sidecar_exists;
        let clip_to_boundary = meta
            .as_ref()
            .and_then(|m| m.get("clip_to_boundary").and_then(|v| v.as_bool()));
        let offline_demo = meta
            .as_ref()
            .and_then(|m| m.get("offline_demo").and_then(|v| v.as_bool()));
        let include_non_commercial = meta
            .as_ref()
            .and_then(|m| m.get("include_non_commercial").and_then(|v| v.as_bool()));
        let attribution = manifest
            .as_ref()
            .map(|m| m.attribution.clone())
            .unwrap_or_default();
        let has_non_commercial = attribution.iter().any(|a| a.non_commercial);
        let manifest_gen = manifest
            .as_ref()
            .and_then(|m| m.build_generation_id.as_deref())
            .filter(|s| !s.trim().is_empty());
        let meta_gen = meta
            .as_ref()
            .and_then(|m| m.get("build_generation_id").and_then(|v| v.as_str()))
            .filter(|s| !s.trim().is_empty());
        // P1-01 & Pass-5 P1-02: Reject freshness whenever publication is in progress, manifest.json
        // and project.json disagree on generation, or non-commercial attribution contradicts consent!
        let publish_incomplete = ir_root
            .join(wf_compiler::pipeline::PUBLISH_IN_PROGRESS_MARKER)
            .exists();
        let metadata_consistent = !publish_incomplete
            && manifest_gen.is_some()
            && manifest_gen == meta_gen
            && !(has_non_commercial && include_non_commercial != Some(true));
        let pbf_path = meta
            .as_ref()
            .and_then(|m| m.get("pbf_path").and_then(|v| v.as_str()))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let pbf_generation_key = meta
            .as_ref()
            .and_then(|m| m.get("pbf_generation_key").and_then(|v| v.as_str()))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let selection_bbox = meta.as_ref().and_then(|m| {
            let arr = m.get("selection_bbox")?.as_array()?;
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
        let selection_center = meta.as_ref().and_then(|m| {
            let arr = m.get("selection_center")?.as_array()?;
            if arr.len() == 2 {
                Some([arr[0].as_f64()?, arr[1].as_f64()?])
            } else {
                None
            }
        });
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
            has_boundary,
            boundary_missing,
            clip_to_boundary,
            offline_demo,
            include_non_commercial,
            attribution,
            has_non_commercial,
            metadata_consistent,
            pbf_path,
            pbf_generation_key,
            selection_bbox,
            selection_center,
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
    let delete_guard = ActiveBuildGuard::try_acquire(
        &state.active_builds,
        &state.workspace_root,
        &id,
        Arc::new(AtomicBool::new(false)),
        format!("Cannot delete '{id}' while a build or delete is in progress"),
    )?;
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

    // Per-project build mutex + cross-process OS lock: refuse concurrent overlapping builds/deletes/exports
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let build_guard = ActiveBuildGuard::try_acquire(
        &state.active_builds,
        &state.workspace_root,
        &id,
        cancel_flag.clone(),
        format!("A build is already running for project '{id}'"),
    )?;

    // Global build concurrency cap (2 active builds max) so heavy planet/boundary builds never starve CPU/RAM (P0-01)
    let global_build_permit = global_build_semaphore()
        .acquire_owned()
        .await
        .map_err(|_| {
            json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Build concurrency limiter closed",
            )
        })?;

    // Shared lease holds BOTH per-project lock AND global build semaphore permit across EVERY
    // spawn_blocking worker (planner, PBF, DEM, compile) so disconnected clients cannot leak permits (P0-C)!
    let build_lease = Arc::new(BuildSlotLease {
        _project: build_guard,
        _global: global_build_permit,
    });

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
    }

    emit_progress(
        &state.progress_tx,
        &id,
        "init",
        0,
        4,
        &format!("Starting build for {id}"),
    );

    // Validate home pin coordinates early before planning/fetching (P1-08)
    let spawn_coords: Option<(f64, f64)> = match (req.spawn_lat, req.spawn_lon) {
        (Some(slat), Some(slon)) => {
            if !slat.is_finite()
                || !slon.is_finite()
                || !(-85.0..=85.0).contains(&slat)
                || !(-180.0..=180.0).contains(&slon)
            {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    "Invalid home spawn coordinates (must be finite lat in [-85, 85], lon in [-180, 180])",
                ));
            }
            Some((slat, slon))
        }
        (None, None) => None,
        _ => {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                "Both spawn_lat and spawn_lon must be provided together",
            ));
        }
    };

    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let tiles_root = ir_root.join("tiles");

    let max_tiles = req.max_tiles.unwrap_or(4).clamp(1, MAX_BUILD_TILES);
    let boundary_polys = match req.boundary_geojson.as_ref() {
        Some(val) => Some(
            parse_boundary_polygons(val).map_err(|msg| json_err(StatusCode::BAD_REQUEST, msg))?,
        ),
        None => None,
    };
    let clip_to_boundary = boundary_polys.is_some() && req.clip_to_boundary.unwrap_or(true);

    // Early polygon-membership validation for Home Pin (rejects ocean gaps, outside neighbors & holes BEFORE fetching!)
    if let (Some((slat, slon)), Some(polys)) = (spawn_coords, boundary_polys.as_deref())
        && !point_in_boundary_polygons(slon, slat, polys)
    {
        return Err(json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Pinned home spawn coordinates fall outside the selected boundary polygon (or inside a hole/ocean gap). Move the pin inside the boundary or clear it.",
        ));
    }

    let corridor_plan = match req.route_waypoints.as_deref() {
        Some(wps) => Some(
            select_corridor_tiles(wps, req.scale, max_tiles)
                .map_err(|msg| json_err(StatusCode::BAD_REQUEST, msg))?,
        ),
        None => None,
    };
    let is_corridor_build = corridor_plan.is_some();
    let anchor_lat_plan = spawn_coords.map(|c| c.0).unwrap_or(req.origin_lat);
    let anchor_lon_plan = spawn_coords.map(|c| c.1).unwrap_or(req.origin_lon);

    // Run polygon tile planning on a blocking worker holding build_lease with cancellation + work budget (P0-01/P0-C)
    let polygon_plan = if corridor_plan.is_none()
        && let Some(polys_for_plan) = boundary_polys.clone()
    {
        let cancel_plan = cancel_flag.clone();
        let scale_plan = req.scale;
        let lease_plan = build_lease.clone();
        let plan = tokio::task::spawn_blocking(move || {
            let _lease = lease_plan;
            select_polygon_tiles_cancellable(
                &polys_for_plan,
                anchor_lat_plan,
                anchor_lon_plan,
                scale_plan,
                max_tiles,
                Some(&cancel_plan),
            )
        })
        .await
        .map_err(|_| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Polygon planner panicked",
            )
        })?
        .map_err(|msg| {
            if cancel_flag.load(Ordering::Relaxed) {
                json_err(StatusCode::CONFLICT, msg)
            } else {
                json_err(StatusCode::UNPROCESSABLE_ENTITY, msg)
            }
        })?;
        Some(plan)
    } else {
        None
    };

    let (tile_ids, total_estimated_tiles, corridor_bbox, bbox_grid_plan) =
        if let Some((c_ids, c_total, c_bbox)) = corridor_plan {
            (c_ids, c_total, Some(c_bbox), None)
        } else if let Some(ref p_plan) = polygon_plan {
            (
                p_plan.tile_ids.clone(),
                p_plan.total_land_tiles,
                Some(p_plan.query_bbox),
                None,
            )
        } else if let Some(bb) = req.bbox {
            let grid = compute_bbox_projected_grid_bounds(bb, req.scale.divisor());
            let total = grid.cols.saturating_mul(grid.rows);

            let (take_cols, take_rows) = compute_grid_slice(grid.cols, grid.rows, max_tiles);
            // Pass-4 NEW-P2-02: When budget-constrained (`take_cols < grid.cols || take_rows < grid.rows`),
            // center the slice around the requested bbox's center tile (clamped inside the projected
            // grid) so small Southern Hemisphere TM bboxes with `max_tiles=1` pick row `0` containing
            // the requested area instead of negative parallel-sag row `-1`!
            let (start_tx, start_ty) = if take_cols < grid.cols || take_rows < grid.rows {
                let tile_span_m = (4000.0 * req.scale.divisor()).max(1.0);
                let (ax, ay) = grid
                    .proj
                    .project((bb[0] + bb[2]) * 0.5, (bb[1] + bb[3]) * 0.5);
                let anchor_tx = (ax / tile_span_m).floor() as i32;
                let anchor_ty = (ay / tile_span_m).floor() as i32;
                let max_start_tx = grid.max_tx - (take_cols as i32) + 1;
                let max_start_ty = grid.max_ty - (take_rows as i32) + 1;
                let sx = (anchor_tx - (take_cols as i32) / 2).clamp(grid.min_tx, max_start_tx);
                let sy = (anchor_ty - (take_rows as i32) / 2).clamp(grid.min_ty, max_start_ty);
                (sx, sy)
            } else {
                (grid.min_tx, grid.min_ty)
            };
            let mut ids = Vec::new();
            for ty in start_ty..(start_ty + take_rows as i32) {
                for tx in start_tx..(start_tx + take_cols as i32) {
                    if ids.len() < max_tiles {
                        ids.push(TileCoord { tx, ty }.to_id());
                    }
                }
            }
            (ids, total, None, Some(grid))
        } else {
            (vec!["t+0000+0000".to_string()], 1, None, None)
        };

    // Guard public Overpass API against >64 sequential live tile downloads; Local PBF & Offline Demo
    // scale cleanly all the way up to 4,096 sectors (including 100% full Planet Earth builds!).
    let has_local_pbf = req
        .pbf_path
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if !req.offline_demo && !has_local_pbf && tile_ids.len() > MAX_LIVE_OVERPASS_TILES {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Live Overpass streaming supports up to {MAX_LIVE_OVERPASS_TILES} sectors per build (requested {} sectors). Select a Local .osm.pbf extract (Geofabrik/Planet) or Offline Demo Mode for full country, continental, or Planet Earth builds.",
                tile_ids.len()
            ),
        ));
    }

    // Unified world projector & tile index bounds shared by BOTH live and offline_demo paths (P1-08, P1-09)
    let tile_span_m = 4000.0 * req.scale.divisor();
    let parsed_tile_coords: Vec<(i32, i32)> =
        tile_ids.iter().filter_map(|t| parse_tile_id(t)).collect();
    let max_tx = parsed_tile_coords
        .iter()
        .map(|&(tx, _)| tx)
        .max()
        .unwrap_or(0);
    let max_ty = parsed_tile_coords
        .iter()
        .map(|&(_, ty)| ty)
        .max()
        .unwrap_or(0);
    let min_tx = parsed_tile_coords
        .iter()
        .map(|&(tx, _)| tx)
        .min()
        .unwrap_or(0);
    let min_ty = parsed_tile_coords
        .iter()
        .map(|&(_, ty)| ty)
        .min()
        .unwrap_or(0);
    let side_cols = (max_tx - min_tx + 1).max(1);
    let side_rows = (max_ty - min_ty + 1).max(1);

    let total_span_lat = (f64::from(side_rows) * tile_span_m) / 111_320.0;
    let total_span_lon = (f64::from(side_cols) * tile_span_m)
        / (111_320.0 * anchor_lat_plan.to_radians().cos().max(0.1));

    let (
        south,
        west,
        north,
        east,
        proj,
        query_bboxes,
        built_proj_sw,
        built_projection_span_lon,
        built_bbox,
    ) = if let Some(ref p_plan) = polygon_plan {
        let proj = LocalProjector::new_for_span(
            p_plan.proj_sw_lat,
            p_plan.proj_sw_lon,
            p_plan.proj_span_lon,
        );
        (
            p_plan.query_bbox[0],
            p_plan.query_bbox[1],
            p_plan.query_bbox[2],
            p_plan.query_bbox[3],
            proj,
            p_plan.query_bboxes.clone(),
            Some((p_plan.proj_sw_lat, p_plan.proj_sw_lon)),
            Some(p_plan.proj_span_lon),
            Some(p_plan.query_bbox),
        )
    } else {
        // Pass-6 P1-01: When planning from `req.bbox`, reuse the EXACT `grid.proj` and normalized
        // `(origin_lat, origin_lon, span_lon)` produced by `compute_bbox_projected_grid_bounds`
        // (clamped consistently to ±MAX_MERCATOR_LAT_DEG), so polar constrained builds like
        // `[-85.05, -180, 85.05, 180]` never diverge between tile selection and coverage calculation!
        let (s_orig, w_orig, span_lon_deg, proj) = if let Some(ref grid) = bbox_grid_plan {
            (grid.origin_lat, grid.origin_lon, grid.span_lon, grid.proj)
        } else {
            let (s_o, w_o) = if let Some([cs, cw, _, _]) = corridor_bbox {
                (
                    cs.clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG),
                    cw.clamp(-180.0, 180.0),
                )
            } else {
                (
                    (anchor_lat_plan - total_span_lat * 0.5)
                        .clamp(-MAX_MERCATOR_LAT_DEG, MAX_MERCATOR_LAT_DEG),
                    (anchor_lon_plan - total_span_lon * 0.5).clamp(-180.0, 180.0),
                )
            };
            let sp = corridor_bbox
                .map(|[_, bw, _, be]| (be - bw).abs())
                .unwrap_or(total_span_lon);
            (s_o, w_o, sp, LocalProjector::new_for_span(s_o, w_o, sp))
        };
        // Sample all 4 corners of the tile grid with unwrapped unproject so eastern edges near
        // +180° (New Zealand) AND negative tile rows in Southern Hemisphere TM (P2-05) are covered!
        let x0 = f64::from(min_tx) * tile_span_m;
        let x1 = f64::from(max_tx + 1) * tile_span_m;
        let y0 = f64::from(min_ty) * tile_span_m;
        let y1 = f64::from(max_ty + 1) * tile_span_m;
        let mut proj_south = f64::INFINITY;
        let mut proj_north = f64::NEG_INFINITY;
        let mut proj_west = f64::INFINITY;
        let mut proj_east = f64::NEG_INFINITY;
        for (px, py) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            let (plat, plon) = proj.unproject_unwrapped(px, py);
            proj_south = proj_south.min(plat);
            proj_north = proj_north.max(plat);
            proj_west = proj_west.min(plon);
            proj_east = proj_east.max(plon);
        }
        let clamp_pair = |lo: f64, hi: f64, min_b: f64, max_b: f64| -> (f64, f64) {
            let lo_safe = if lo.is_finite() { lo } else { min_b };
            let hi_safe = if hi.is_finite() { hi } else { max_b };
            let lo_c = lo_safe.clamp(min_b, (max_b - 1e-4).max(min_b));
            let hi_min = (lo_c + 1e-4).min(max_b);
            let hi_c = hi_safe.clamp(hi_min, max_b);
            (lo_c, hi_c)
        };
        let (s_cov, w_cov, n_orig, e_orig) = if let Some([cs, cw, cn, ce]) = corridor_bbox {
            let (s_final, n_final) = clamp_pair(
                proj_south.min(cs),
                proj_north.max(cn),
                -MAX_MERCATOR_LAT_DEG,
                MAX_MERCATOR_LAT_DEG,
            );
            let (w_final, e_final) =
                clamp_pair(proj_west.min(cw), proj_east.max(ce), -180.0, 180.0);
            (s_final, w_final, n_final, e_final)
        } else if let Some([bs, bw, bn, be]) = req.bbox {
            let (s_final, n_final) = clamp_pair(
                proj_south.max(bs),
                proj_north.min(bn),
                -MAX_MERCATOR_LAT_DEG,
                MAX_MERCATOR_LAT_DEG,
            );
            let (w_final, e_final) =
                clamp_pair(proj_west.max(bw), proj_east.min(be), -180.0, 180.0);
            (s_final, w_final, n_final, e_final)
        } else {
            let (s_final, n_final) = clamp_pair(
                proj_south,
                proj_north,
                -MAX_MERCATOR_LAT_DEG,
                MAX_MERCATOR_LAT_DEG,
            );
            let (w_final, e_final) = clamp_pair(proj_west, proj_east, -180.0, 180.0);
            (s_final, w_final, n_final, e_final)
        };
        let bb = [s_cov, w_cov, n_orig, e_orig];
        (
            s_cov,
            w_cov,
            n_orig,
            e_orig,
            proj,
            vec![bb],
            Some((s_orig, w_orig)),
            Some(span_lon_deg),
            Some(bb),
        )
    };

    // Resolve exact home-spawn tile + unscaled tile-local (lx, lz) BEFORE any OSM/PBF/DEM work (P1-08)
    let tile_id_set: HashSet<&str> = tile_ids.iter().map(String::as_str).collect();
    let resolved_home_spawn: Option<(String, f64, f64)> = if let Some((slat, slon)) = spawn_coords {
        let (sx_w, sy_w) = proj.project(slat, slon);
        let max_world_x = f64::from(max_tx + 1) * tile_span_m;
        let max_world_y = f64::from(max_ty + 1) * tile_span_m;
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
        let target_tid = TileCoord { tx: s_tx, ty: s_ty }.to_id();
        if !tile_id_set.contains(target_tid.as_str()) {
            return Err(json_err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Pinned home spawn coordinates fall outside the generated tile area. Clear the pin or increase the sector budget.",
            ));
        }
        let min_x = f64::from(s_tx) * tile_span_m;
        let min_y = f64::from(s_ty) * tile_span_m;
        let margin = (8.0 * req.scale.divisor()).min(tile_span_m * 0.25);
        let lx = (adj_x - min_x).clamp(margin, tile_span_m - margin);
        let lz = (tile_span_m - (adj_y - min_y)).clamp(margin, tile_span_m - margin);
        Some((target_tid, lx, lz))
    } else {
        None
    };

    let selection_name = req.selection_name.clone().unwrap_or_else(|| id.clone());
    let dem_res: u32 = if tile_ids.len() > 256 {
        32
    } else if tile_ids.len() > 64 {
        48
    } else {
        match req.preset {
            DataPreset::Fast => 64,
            DataPreset::Balanced => 96,
            DataPreset::Ultra => 128,
        }
    };

    let mut used_live_osm = false;
    let mut built_pbf_generation_key: Option<String> = None;
    let mut built_pbf_canonical_path: Option<String> = None;
    let mut used_live_terrarium = false;
    let mut used_live_copernicus = false;
    let mut used_live_aerial = false;
    let mut used_osm_landcover = false;
    let mut total_dem_samples: usize = 0;
    let mut fallback_dem_samples: usize = 0;
    let mut dem_budget_exhausted = false;
    let mut fallback_reason: Option<String> = None;
    let mut failed_tiles: Vec<String> = Vec::new();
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
                if let Some((ref target_tid, lx, lz)) = resolved_home_spawn
                    && target_tid == tid
                {
                    let label = req
                        .spawn_label
                        .as_deref()
                        .unwrap_or("My Home")
                        .trim()
                        .chars()
                        .take(40)
                        .collect::<String>();
                    let ly = sample_grid_elev(
                        &base_rasters.elevation_m,
                        base_rasters.width,
                        base_rasters.height,
                        tile_span_m,
                        lx,
                        lz,
                    );
                    vecs.props.push(wf_ir::schema::PropFeature {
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
                }
                TileInput {
                    tile_id: tid.clone(),
                    rasters: base_rasters.clone(),
                    vectors: vecs,
                }
            })
            .collect()
    } else {
        let terrarium_zoom =
            select_terrarium_zoom(req.scale.divisor(), req.preset == DataPreset::Ultra);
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

        let span_deg = (north - south).abs().max((east - west).abs());
        let (mut raw_vectors, mut raw_landcover_polys): (TileVectors, Vec<LandcoverPolygon>) =
            if let Some(pbf_str) = req.pbf_path.as_deref().filter(|s| !s.trim().is_empty()) {
                let pbf_file = validate_pbf_path(pbf_str)?;
                built_pbf_canonical_path = Some(strip_windows_verbatim_prefix(&pbf_file));
                let proj_copy = proj;
                let boxes_for_pbf = query_bboxes.clone();
                let scale_div = req.scale.divisor();
                let cancel_pbf = cancel_flag.clone();
                let lease_pbf = build_lease.clone();
                let spill_root = state.workspace_root.join("pbf_tmp");
                ensure_dir_chain_no_reparse(&state.workspace_root, &spill_root)?;
                let tx_pbf = state.progress_tx.clone();
                let proj_id_pbf = id.clone();
                let sel_name_pbf = selection_name.clone();
                emit_progress(
                    &state.progress_tx,
                    &id,
                    "osm",
                    1,
                    4,
                    &format!("Streaming local .osm.pbf for {selection_name}..."),
                );
                match tokio::task::spawn_blocking(move || {
                    let _lease = lease_pbf;
                    let meter_state = std::sync::Mutex::new((
                        ThroughputMeter::new(),
                        std::time::Instant::now()
                            .checked_sub(std::time::Duration::from_secs(1))
                            .unwrap_or_else(std::time::Instant::now),
                    ));
                    let on_progress = |done: u64, total: u64, phase: &str| {
                        let Ok(mut guard) = meter_state.lock() else {
                            return;
                        };
                        let now = std::time::Instant::now();
                        if done < total && now.duration_since(guard.1).as_millis() < 250 {
                            return;
                        }
                        guard.1 = now;
                        let speed = guard.0.record_and_speed(done);
                        let eta = compute_eta_seconds(done, Some(total), speed);
                        let pct = if total > 0 {
                            ((done as f64 / total as f64) * 100.0).round().clamp(0.0, 100.0)
                                as usize
                        } else {
                            0
                        };
                        let done_gb = done as f64 / (1024.0 * 1024.0 * 1024.0);
                        let total_gb = total as f64 / (1024.0 * 1024.0 * 1024.0);
                        let speed_mb = speed / (1024.0 * 1024.0);
                        let msg = if total >= 500 * 1024 * 1024 {
                            format!(
                                "{phase} ({sel_name_pbf}): {done_gb:.2} / {total_gb:.2} GB ({pct}%) · {speed_mb:.0} MB/s"
                            )
                        } else {
                            let done_mb = done as f64 / (1024.0 * 1024.0);
                            let total_mb = total as f64 / (1024.0 * 1024.0);
                            format!(
                                "{phase} ({sel_name_pbf}): {done_mb:.1} / {total_mb:.1} MB ({pct}%)"
                            )
                        };
                        emit_transfer_progress(
                            &tx_pbf,
                            &proj_id_pbf,
                            "osm",
                            pct,
                            &msg,
                            PbfDownloadProgress {
                                downloaded_bytes: done,
                                total_bytes: Some(total),
                                resumed_bytes: 0,
                                speed_bps: speed,
                                eta_seconds: eta,
                                active_streams: 1,
                                target_streams: 1,
                            },
                        );
                    };
                    let opts = PbfStreamOptions {
                        scale_divisor: scale_div,
                        spill_dir: Some(&spill_root),
                        cancel: Some(&cancel_pbf),
                        progress: Some(&on_progress),
                        ..Default::default()
                    };
                    read_osm_pbf_streaming(&pbf_file, &proj_copy, &boxes_for_pbf, &opts)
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
                        built_pbf_generation_key = ext.pbf_generation_key;
                        (ext.vectors, ext.landcover_polygons)
                    }
                    Err(e) => {
                        if cancel_flag.load(Ordering::Relaxed) {
                            return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
                        }
                        return Err(json_err(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            format!("Failed to read local .osm.pbf '{pbf_str}': {e}"),
                        ));
                    }
                }
            } else if span_deg > 0.35
                || query_bboxes.len() > 1
                || (is_corridor_build && tile_ids.len() > 1)
            {
                let mut merged = TileVectors::default();
                let mut merged_lc: Vec<LandcoverPolygon> = Vec::new();
                let mut seen_roads: HashSet<u64> = HashSet::new();
                let mut seen_buildings: HashSet<u64> = HashSet::new();
                let mut seen_rails: HashSet<u64> = HashSet::new();
                let mut seen_water: HashSet<u64> = HashSet::new();
                let mut seen_props: HashSet<u64> = HashSet::new();
                let mut seen_admin: HashSet<u64> = HashSet::new();
                let mut seen_lc: HashSet<(u8, usize, i64, i64, i64, i64)> = HashSet::new();
                let world_circ_m = proj.web_circumference_m();
                let total_osm_tiles = tile_ids.len().max(1);
                for (idx, tid) in tile_ids.iter().enumerate() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
                    }
                    if idx > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }
                    let Some((tx, ty)) = parse_tile_id(tid) else {
                        failed_tiles.push(tid.clone());
                        continue;
                    };
                    let tile_min_x = f64::from(tx) * tile_span_m;
                    let tile_mid_x = tile_min_x + tile_span_m * 0.5;
                    // Query BOTH eastern & western fragments when a sector straddles ±180° (P1-02)
                    let intervals = cell_geo_intervals(&proj, tx, ty, tile_span_m);
                    if intervals.is_empty() {
                        failed_tiles.push(tid.clone());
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
                    let mut tile_failed = false;
                    for (frag_i, &[ts, tw, tn, te]) in intervals.iter().enumerate() {
                        if frag_i > 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        }
                        if tn <= ts || te <= tw {
                            tile_failed = true;
                            continue;
                        }
                        // Compute longitudinal wrap offset so antimeridian-fetched western/eastern features
                        // align into the requesting tile's projected X frame (P1-B)!
                        let wrap_shift_x = if let Some(circ) = world_circ_m {
                            let (fx, _) = proj.project((ts + tn) * 0.5, (tw + te) * 0.5);
                            let delta = tile_mid_x - fx;
                            if delta > circ * 0.5 {
                                circ
                            } else if delta < -circ * 0.5 {
                                -circ
                            } else {
                                0.0
                            }
                        } else {
                            0.0
                        };
                        match fetch_osm_bbox_full(ts, tw, tn, te, &cache, &proj).await {
                            Ok(ext) => {
                                used_live_osm = true;
                                for mut r in ext.vectors.roads {
                                    if seen_roads.insert(r.id) {
                                        if wrap_shift_x != 0.0 {
                                            for pt in &mut r.points_xyz {
                                                pt[0] += wrap_shift_x;
                                            }
                                        }
                                        merged.roads.push(r);
                                    }
                                }
                                for mut b in ext.vectors.buildings {
                                    if seen_buildings.insert(b.id) {
                                        if wrap_shift_x != 0.0 {
                                            for pt in &mut b.footprint_xy {
                                                pt[0] += wrap_shift_x;
                                            }
                                        }
                                        merged.buildings.push(b);
                                    }
                                }
                                for mut rail in ext.vectors.rails {
                                    if seen_rails.insert(rail.id) {
                                        if wrap_shift_x != 0.0 {
                                            for pt in &mut rail.points_xyz {
                                                pt[0] += wrap_shift_x;
                                            }
                                        }
                                        merged.rails.push(rail);
                                    }
                                }
                                for mut w in ext.vectors.water {
                                    if seen_water.insert(w.id) {
                                        if wrap_shift_x != 0.0 {
                                            for pt in &mut w.points_xy {
                                                pt[0] += wrap_shift_x;
                                            }
                                        }
                                        merged.water.push(w);
                                    }
                                }
                                for mut p in ext.vectors.props {
                                    if seen_props.insert(p.id) {
                                        if wrap_shift_x != 0.0 {
                                            p.x += wrap_shift_x;
                                            for pt in &mut p.points_xy {
                                                pt[0] += wrap_shift_x;
                                            }
                                        }
                                        merged.props.push(p);
                                    }
                                }
                                for mut ea in ext.vectors.economy_admin {
                                    if seen_admin.insert(ea.id) {
                                        ea.x += wrap_shift_x;
                                        merged.economy_admin.push(ea);
                                    }
                                }
                                // Deduplicate landcover polygons across overlapping tile queries (P2-E)
                                for mut lp in ext.landcover_polygons {
                                    if wrap_shift_x != 0.0 {
                                        for pt in &mut lp.points_xy {
                                            pt[0] += wrap_shift_x;
                                        }
                                    }
                                    if let (Some(first), Some(last)) =
                                        (lp.points_xy.first(), lp.points_xy.last())
                                    {
                                        let key = (
                                            lp.code,
                                            lp.points_xy.len(),
                                            first[0].round() as i64,
                                            first[1].round() as i64,
                                            last[0].round() as i64,
                                            last[1].round() as i64,
                                        );
                                        if seen_lc.insert(key) {
                                            merged_lc.push(lp);
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                tile_failed = true;
                                let msg = format!("Overpass tile {tid} failed: {e}");
                                emit_progress(
                                    &state.progress_tx,
                                    &id,
                                    "osm",
                                    idx + 1,
                                    total_osm_tiles,
                                    &msg,
                                );
                                if fallback_reason.is_none() {
                                    fallback_reason = Some(msg);
                                }
                            }
                        }
                    }
                    if tile_failed {
                        failed_tiles.push(tid.clone());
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

        // Unwrap ±180° crossings & align Overpass + PBF vectors into planned IR tile X ranges (P1-B)
        if let Some(circ) = proj.web_circumference_m() {
            align_wrapped_vectors_to_tiles(
                &mut raw_vectors,
                &mut raw_landcover_polys,
                &tile_ids,
                tile_span_m,
                circ,
            );
        }

        // True polygon-aware boundary clipping (respects holes, trims border tails, preserves crossing roads! P1-04)
        if clip_to_boundary && let Some(ref polys) = boundary_polys {
            raw_vectors.buildings.retain(|b| {
                if b.footprint_xy.is_empty() {
                    return false;
                }
                let n = b.footprint_xy.len() as f64;
                let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n;
                let cy = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n;
                let (lat, lon) = proj.unproject(cx, cy);
                point_in_boundary_polygons(lon, lat, polys)
            });

            let mut clipped_roads = Vec::with_capacity(raw_vectors.roads.len());
            for road in raw_vectors.roads.drain(..) {
                let chains = clip_polyline_xyz_to_boundary(&road.points_xyz, &proj, polys);
                for (fi, pts) in chains.into_iter().enumerate() {
                    let mut r = road.clone();
                    if fi > 0 {
                        r.id = mix_fragment_id(r.id, 0, 0, fi as u64);
                    }
                    r.points_xyz = pts;
                    clipped_roads.push(r);
                }
            }
            raw_vectors.roads = clipped_roads;

            let mut clipped_rails = Vec::with_capacity(raw_vectors.rails.len());
            for rail in raw_vectors.rails.drain(..) {
                let chains = clip_polyline_xyz_to_boundary(&rail.points_xyz, &proj, polys);
                for (fi, pts) in chains.into_iter().enumerate() {
                    let mut r = rail.clone();
                    if fi > 0 {
                        r.id = mix_fragment_id(r.id, 0, 0, fi as u64);
                    }
                    r.points_xyz = pts;
                    clipped_rails.push(r);
                }
            }
            raw_vectors.rails = clipped_rails;

            let mut clipped_water = Vec::with_capacity(raw_vectors.water.len());
            for w in raw_vectors.water.drain(..) {
                if w.is_polygon {
                    if polygon_intersects_boundary(&w.points_xy, &proj, polys) {
                        clipped_water.push(w);
                    }
                } else {
                    let chains = clip_polyline_xy_to_boundary(&w.points_xy, &proj, polys);
                    for (fi, pts) in chains.into_iter().enumerate() {
                        let mut wf = w.clone();
                        if fi > 0 {
                            wf.id = mix_fragment_id(wf.id, 0, 0, fi as u64);
                        }
                        wf.points_xy = pts;
                        clipped_water.push(wf);
                    }
                }
            }
            raw_vectors.water = clipped_water;

            let mut clipped_props = Vec::with_capacity(raw_vectors.props.len());
            for p in raw_vectors.props.drain(..) {
                if p.kind == "user_home_spawn" {
                    clipped_props.push(p);
                } else if p.points_xy.len() >= 3 && is_area_prop_kind(&p.kind) {
                    if polygon_intersects_boundary(&p.points_xy, &proj, polys) {
                        clipped_props.push(p);
                    }
                } else if p.points_xy.len() >= 2 {
                    let chains = clip_polyline_xy_to_boundary(&p.points_xy, &proj, polys);
                    for (fi, pts) in chains.into_iter().enumerate() {
                        let mut pf = p.clone();
                        if fi > 0 {
                            pf.id = mix_fragment_id(pf.id, 0, 0, fi as u64);
                        }
                        let n = pts.len() as f64;
                        pf.x = pts.iter().map(|pt| pt[0]).sum::<f64>() / n;
                        pf.z = pts.iter().map(|pt| pt[1]).sum::<f64>() / n;
                        pf.points_xy = pts;
                        clipped_props.push(pf);
                    }
                } else {
                    let (lat, lon) = proj.unproject(p.x, p.z);
                    if point_in_boundary_polygons(lon, lat, polys) {
                        clipped_props.push(p);
                    }
                }
            }
            raw_vectors.props = clipped_props;

            raw_vectors.economy_admin.retain(|ea| {
                let (lat, lon) = proj.unproject(ea.x, ea.y);
                point_in_boundary_polygons(lon, lat, polys)
            });

            raw_landcover_polys
                .retain(|lp| polygon_intersects_boundary(&lp.points_xy, &proj, polys));
        }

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

        type TileDemAerialSample = (String, i32, i32, Vec<f32>, Vec<u8>);
        let mut tile_dems: Vec<TileDemAerialSample> = Vec::with_capacity(tile_ids.len());
        // Restrict high-res Copernicus GLO-30 GeoTIFF fetches to detailed regional/city builds (P0-02)
        let enable_copernicus =
            req.preset == DataPreset::Ultra && req.scale.divisor() < 19.0 && tile_ids.len() <= 16;
        let terrarium_downloads = Arc::new(AtomicUsize::new(0));
        let aerial_downloads = Arc::new(AtomicUsize::new(0));
        let aerial_zoom = select_aerial_zoom(req.scale.divisor(), req.preset == DataPreset::Ultra);
        // Gate EOX Sentinel-2 Cloudless 2024 (CC BY-NC-SA 4.0) strictly behind opt-in non-commercial consent (P0-01)!
        let aerial_provider = if req.include_non_commercial {
            Some(Arc::new(EoxSentinel2Provider::with_limits(
                cache.clone(),
                aerial_zoom,
                aerial_downloads,
                MAX_AERIAL_DOWNLOADS_PER_BUILD,
                Some(cancel_flag.clone()),
            )))
        } else {
            None
        };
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
                &if aerial_provider.is_some() {
                    format!(
                        "Sampling elevation + Sentinel-2 aerial tile {tid} ({dem_res}×{dem_res}, DEM z{terrarium_zoom} · Aerial z{aerial_zoom})..."
                    )
                } else {
                    format!(
                        "Sampling elevation tile {tid} ({dem_res}×{dem_res}, DEM z{terrarium_zoom})..."
                    )
                },
            );
            let (tx, ty) = parse_tile_id(tid).unwrap_or((0, 0));
            let min_x = f64::from(tx) * tile_span_m;
            let min_y = f64::from(ty) * tile_span_m;
            let proj_copy = proj;
            let cache_clone = cache.clone();
            let dl_counter = terrarium_downloads.clone();
            let cancel_dem = cancel_flag.clone();
            let lease_dem = build_lease.clone();
            let dem_fut = tokio::task::spawn_blocking(move || {
                let _lease = lease_dem;
                let cascade = ElevationCascade::new(vec![
                    Box::new(CopernicusGlo30Provider::new(
                        cache_clone.clone(),
                        enable_copernicus,
                    )),
                    Box::new(TerrariumHttpProvider::with_limits(
                        cache_clone,
                        terrarium_zoom,
                        dl_counter,
                        MAX_TERRARIUM_DOWNLOADS_PER_BUILD,
                        Some(cancel_dem.clone()),
                    )),
                    Box::new(FlatZeroProvider),
                ]);
                sample_elevation_grid_with_projector_cancellable(
                    &cascade,
                    &proj_copy,
                    min_x,
                    min_y,
                    dem_res,
                    dem_res,
                    tile_span_m,
                    Some(&cancel_dem),
                )
            });
            let aerial_fut = async {
                if let Some(ref prov) = aerial_provider {
                    prov.sample_grid_async(
                        proj_copy,
                        min_x,
                        min_y,
                        dem_res,
                        dem_res,
                        tile_span_m,
                        Some(cancel_flag.clone()),
                    )
                    .await
                } else {
                    let n = (dem_res as usize).saturating_mul(dem_res as usize);
                    let mut fallback = Vec::with_capacity(n * 4);
                    for _ in 0..n {
                        fallback.extend_from_slice(&[128, 128, 128, 0]);
                    }
                    Some(wf_sources::aerial::AerialSampleReport {
                        environment_rgba: fallback,
                        sampled_pixels: 0,
                        total_pixels: n,
                    })
                }
            };
            // Run DEM and async aerial sampling concurrently (P0-02 & P1-06)!
            let (dem_join, aerial_opt) = tokio::join!(dem_fut, aerial_fut);
            let dem_opt = dem_join
                .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "DEM worker panicked"))?;
            let (Some(report), Some(aerial_report)) = (dem_opt, aerial_opt) else {
                return Err(json_err(StatusCode::CONFLICT, "Build cancelled by user"));
            };
            if report.used_terrarium {
                used_live_terrarium = true;
            }
            if report.used_copernicus {
                used_live_copernicus = true;
            }
            if aerial_report.sampled_pixels > 0 {
                used_live_aerial = true;
            }
            total_dem_samples = total_dem_samples.saturating_add(report.total_samples);
            fallback_dem_samples = fallback_dem_samples.saturating_add(report.fallback_samples);
            tile_dems.push((
                tid.clone(),
                tx,
                ty,
                report.elevations,
                aerial_report.environment_rgba,
            ));
        }
        dem_budget_exhausted =
            terrarium_downloads.load(Ordering::Relaxed) >= MAX_TERRARIUM_DOWNLOADS_PER_BUILD;

        let min_elev = tile_dems
            .iter()
            .flat_map(|(_, _, _, e, _)| e.iter().copied())
            .fold(f32::INFINITY, f32::min);
        let base_elev = if min_elev.is_finite() { min_elev } else { 0.0 };

        let mut built_inputs = Vec::with_capacity(tile_dems.len());
        let mut home_spawn_injected = false;
        let grid_w = dem_res as usize;
        let grid_h = dem_res as usize;
        for (tid, tx, ty, mut elev, mut env_rgba) in tile_dems {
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
            flip_rgba_rows_in_place(&mut env_rgba, grid_w, grid_h);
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
                let is_area_prop = is_area_prop_kind(&prop.kind) && prop.points_xy.len() >= 3;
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

            // Inject exact user-pinned "Spawn Outside My Home" anchor into its pre-validated tile (P1-08)
            if !home_spawn_injected
                && let Some((ref target_tid, lx, lz)) = resolved_home_spawn
                && target_tid == &tid
            {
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
                environment_rgba: env_rgba,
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
    let mut attr_collector = AttributionCollector::for_actual_sources_detailed(
        used_live_osm,
        used_live_terrarium,
        used_live_copernicus,
        used_osm_landcover,
        req.include_non_commercial,
    );
    if used_live_aerial {
        attr_collector.add_optional(
            EOX_SENTINEL2_2024_ATTRIBUTION,
            EOX_SENTINEL2_2024_LICENSE,
            true,
        );
    }
    let attribution = attr_collector.entries();
    let has_non_commercial = attribution.iter().any(|a| a.non_commercial);
    let dem_warning = if !req.offline_demo && !used_live_dem {
        Some(
            "Terrarium elevation service was unreachable; terrain fell back to flat zero elevation."
                .to_string(),
        )
    } else if !req.offline_demo && fallback_dem_samples > 0 && total_dem_samples > 0 {
        let pct = (fallback_dem_samples as f64 * 100.0) / (total_dem_samples as f64);
        let cause = if dem_budget_exhausted {
            format!(
                "per-build DEM download allowance ({MAX_TERRARIUM_DOWNLOADS_PER_BUILD} tiles) was reached"
            )
        } else {
            "some elevation tiles were unavailable".to_string()
        };
        Some(format!(
            "Partial DEM fallback: {fallback_dem_samples}/{total_dem_samples} samples ({pct:.1}%) fell back to flat zero elevation because {cause}."
        ))
    } else {
        None
    };
    let partial_coverage_warning = match (!failed_tiles.is_empty(), dem_warning) {
        (true, Some(dw)) => Some(format!(
            "Partial OSM coverage: {} of {} tile(s) failed to download ({}). {dw}",
            failed_tiles.len(),
            tile_ids.len(),
            failed_tiles.join(", ")
        )),
        (true, None) => Some(format!(
            "Partial OSM coverage: {} of {} tile(s) failed to download ({}).",
            failed_tiles.len(),
            tile_ids.len(),
            failed_tiles.join(", ")
        )),
        (false, Some(dw)) => Some(dw),
        (false, None) => None,
    };

    let build_generation_id = generate_session_token()[..16].to_string();
    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: req.origin_lat,
        origin_lon: req.origin_lon,
        origin_sw_lat: built_proj_sw
            .map(|p| p.0)
            .or_else(|| built_bbox.map(|b| b[0])),
        origin_sw_lon: built_proj_sw
            .map(|p| p.1)
            .or_else(|| built_bbox.map(|b| b[1])),
        projection_span_lon_deg: built_projection_span_lon,
        scale: req.scale,
        preset: req.preset,
        tile_size_m: 4000.0,
        tiles: tile_ids.clone(),
        attribution: attribution.clone(),
        build_generation_id: Some(build_generation_id.clone()),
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
    let boundary_geojson_meta = req.boundary_geojson.clone();
    let clip_to_boundary_meta = clip_to_boundary;
    let offline_demo_meta = req.offline_demo;
    let include_non_commercial_meta = req.include_non_commercial;
    let build_generation_id_meta = build_generation_id.clone();
    let selection_bbox_meta = req.bbox;
    let selection_center_meta = [req.origin_lat, req.origin_lon];
    let pbf_path_for_resp = built_pbf_canonical_path.clone();
    let pbf_path_meta = built_pbf_canonical_path.or_else(|| {
        req.pbf_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let pbf_path_for_settings = pbf_path_meta.clone();
    let pbf_generation_key_meta = built_pbf_generation_key.clone();
    let ws_for_settings = state.workspace_root.clone();
    let lease_compile = build_lease;
    let compile_summary = tokio::task::spawn_blocking(move || {
        // Retain shared BuildSlotLease inside the final blocking worker so client disconnect cannot release locks early (P0-C)
        let _lease = lease_compile;
        let summary = compile_tiles_parallel_cancellable(
            &ir_root_compile,
            &manifest_compile,
            inputs,
            Some(&cancel_for_compile),
        )?;
        if cancel_for_compile.load(Ordering::Relaxed) {
            anyhow::bail!("Build cancelled by user");
        }
        let boundary_sidecar = proj_dir_meta.join("boundary.geojson");
        let has_boundary = if let Some(ref bj) = boundary_geojson_meta {
            let raw_b = serde_json::to_string(bj)?;
            std::fs::write(&boundary_sidecar, raw_b)
                .map_err(|e| anyhow::anyhow!("Failed to persist boundary.geojson: {e}"))?;
            true
        } else {
            if boundary_sidecar.exists() {
                let _ = std::fs::remove_file(&boundary_sidecar);
            }
            false
        };
        // Persist project metadata sidecar atomically with matching build_generation_id (P1-01)
        let meta_tmp_path = proj_dir_meta.join(format!(
            "project.json.{}.{}.tmp",
            std::process::id(),
            build_generation_id_meta
        ));
        let meta_final_path = proj_dir_meta.join("project.json");
        std::fs::write(
            &meta_tmp_path,
            serde_json::json!({
                "id": id_meta,
                "build_generation_id": build_generation_id_meta,
                "selection_name": selection_name_meta,
                "bbox": built_bbox,
                "selection_bbox": selection_bbox_meta,
                "selection_center": selection_center_meta,
                "road_count": summary.total_roads,
                "building_count": summary.total_buildings,
                "spawn_lat": spawn_lat_meta,
                "spawn_lon": spawn_lon_meta,
                "spawn_label": spawn_label_meta,
                "route_waypoints": route_waypoints_meta,
                "max_tiles": max_tiles_meta,
                "has_boundary": has_boundary,
                "clip_to_boundary": clip_to_boundary_meta,
                "offline_demo": offline_demo_meta,
                "include_non_commercial": include_non_commercial_meta,
                "pbf_path": pbf_path_meta,
                "pbf_generation_key": pbf_generation_key_meta,
            })
            .to_string(),
        )
        .and_then(|()| std::fs::rename(&meta_tmp_path, &meta_final_path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&meta_tmp_path);
            anyhow::anyhow!("Failed to persist project.json metadata: {e}")
        })?;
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
    if !req.offline_demo
        && built_pbf_generation_key.is_some()
        && let Some(ref pbf_used) = pbf_path_for_settings
    {
        let ws_rem = ws_for_settings.clone();
        let pbf_rem = pbf_used.clone();
        let _ = tokio::task::spawn_blocking(move || {
            remember_pbf_in_settings(&ws_rem, &pbf_rem);
        })
        .await;
    }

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
        pbf_path: pbf_path_for_resp,
        pbf_generation_key: built_pbf_generation_key,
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

fn validate_project_export_consistency(
    proj_dir: &std::path::Path,
    ir_root: &std::path::Path,
) -> Result<WorldManifest, (StatusCode, Json<PluginEvent>)> {
    if ir_root
        .join(wf_compiler::pipeline::PUBLISH_IN_PROGRESS_MARKER)
        .exists()
    {
        return Err(json_err(
            StatusCode::CONFLICT,
            "An interrupted or failed tile publication left this project in a mixed state. Rebuild before exporting.",
        ));
    }
    if !ir_root.join("manifest.json").is_file() {
        return Err(json_err(
            StatusCode::CONFLICT,
            "No compiled world found for this project. Click Build World before exporting.",
        ));
    }
    let manifest = read_manifest(ir_root).map_err(|e| {
        json_err(
            StatusCode::CONFLICT,
            format!("Failed to read compiled world manifest: {e}"),
        )
    })?;
    let has_nc = manifest.attribution.iter().any(|a| a.non_commercial);
    let meta_path = proj_dir.join("project.json");
    if meta_path.is_file() {
        let meta: serde_json::Value = std::fs::read_to_string(&meta_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .ok_or_else(|| {
                json_err(
                    StatusCode::CONFLICT,
                    "Project metadata (project.json) is unreadable; rebuild before exporting.",
                )
            })?;
        let manifest_gen = manifest
            .build_generation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        let meta_gen = meta
            .get("build_generation_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());
        if (manifest_gen.is_some() || meta_gen.is_some()) && manifest_gen != meta_gen {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Project metadata and compiled world manifest belong to different build generations (interrupted rebuild). Rebuild before exporting.",
            ));
        }
        let inc_nc = meta.get("include_non_commercial").and_then(|v| v.as_bool());
        if has_nc && inc_nc != Some(true) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Compiled world contains non-commercial imagery that disagrees with saved consent metadata. Rebuild before exporting.",
            ));
        }
    } else {
        if manifest.build_generation_id.is_some() {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Project metadata (project.json) is missing for this compiled build generation. Rebuild before exporting.",
            ));
        }
        // Pass-5 P2-02: Even legacy manifests without build_generation_id require saved consent for non-commercial datasets!
        if has_nc {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Compiled world contains non-commercial datasets without saved consent metadata (project.json). Rebuild with explicit consent before exporting.",
            ));
        }
    }
    Ok(manifest)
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
    // P1-01: Acquire exclusive per-project build/export lease so concurrent rebuilds cannot race
    // manifest attribution against newly published tiles, and verify manifest/metadata consistency!
    let export_lease = Arc::new(ActiveBuildGuard::try_acquire(
        &state.active_builds,
        &state.workspace_root,
        &id,
        Arc::new(AtomicBool::new(false)),
        format!("Cannot export '{id}' while a build, delete, or export is already in progress"),
    )?);
    let proj_dir = state.workspace_root.join("projects").join(&id);
    let ir_root = proj_dir.join("ir/v1");
    let manifest = validate_project_export_consistency(&proj_dir, &ir_root)?;
    let export_dir = proj_dir.join("export");

    if plugin.executable == "builtin" {
        let id_owned = id.clone();
        let tile_id = req.tile_id.clone();
        match plugin.id.as_str() {
            "beamng" => {
                let out_zip = export_dir.join(format!("{id}_beamng.zip"));
                let out_clone = out_zip.clone();
                let lease_w = export_lease.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    let _lease = lease_w;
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
                let lease_w = export_lease.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    let _lease = lease_w;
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
                let lease_w = export_lease.clone();
                let summary = tokio::task::spawn_blocking(move || {
                    let _lease = lease_w;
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
                    let lease_w = export_lease.clone();
                    tokio::task::spawn_blocking(move || {
                        let _lease = lease_w;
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
                if !manifest.tiles.iter().any(|t| t == &tile_id) {
                    return Err(json_err(
                        StatusCode::NOT_FOUND,
                        format!("Tile '{tile_id}' is not part of the current compiled manifest"),
                    ));
                }
                let out_glb = export_dir.join(format!("{}.glb", req.tile_id));
                let out_clone = out_glb.clone();
                let tile_clone = tile_id.clone();
                let lease_w = export_lease.clone();
                tokio::task::spawn_blocking(move || {
                    let _lease = lease_w;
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
    let lease_w = export_lease.clone();
    let ev = tokio::task::spawn_blocking(move || {
        let _lease = lease_w;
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
    let lease_v = export_lease;
    let verify_ev = tokio::task::spawn_blocking(move || {
        let _lease = lease_v;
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
    if !is_safe_segment(id) || (game != "ets2" && game != "ats") {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Invalid destination archive identifier '{id}' for game '{game}'"),
        ));
    }
    let file_name = format!("{id}_{game}.scs");
    let mut name_comps = std::path::Path::new(&file_name).components();
    match (name_comps.next(), name_comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => {}
        _ => {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Destination archive name '{file_name}' must be a single normal filename"),
            ));
        }
    }
    if let Some(game_home) = mod_dir.parent() {
        ensure_dir_chain_no_reparse(game_home, mod_dir)?;
    }
    std::fs::create_dir_all(mod_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    ensure_not_symlink_or_reparse_strict(mod_dir, true)?;

    let mut rand_bytes = [0u8; 6];
    let _ = getrandom::fill(&mut rand_bytes);
    let nonce = hex::encode(rand_bytes);
    let dst_scs = mod_dir.join(&file_name);
    if dst_scs.parent() != Some(mod_dir) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Destination archive path escaped mod directory",
        ));
    }
    if dst_scs.symlink_metadata().is_ok() {
        ensure_not_symlink_or_reparse_strict(&dst_scs, false)?;
    }
    let staged_scs = mod_dir.join(format!("{file_name}.{nonce}.tmp"));
    let backup_scs = mod_dir.join(format!("{file_name}.{nonce}.bak"));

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
            if let Err(rb_err) = std::fs::rename(&backup_scs, &dst_scs) {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!(
                        "Failed to finalize installed mod ({e}); INCONSISTENT DESTINATION — backup restoration also failed ({rb_err}); recovery copy preserved at '{}'",
                        backup_scs.display()
                    ),
                ));
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to finalize installed mod (restored backup): {e}"),
            ));
        }
        return Err(json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to finalize installed mod: {e}"),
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
        let game_home = docs.join(game_folder);
        let _dest_os_lock = DestinationInstallOsLock::try_acquire(&docs, &game_home)?;
        let mod_dir = game_home.join("mod");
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
    parse_tile_id(tile_id)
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
/// Returns a base-game SCS desktop truck token strictly within the 12-character Prism3D SII
/// `token_t` limit (`volvo_fh16` = 10 chars in ETS2, `volvo_vnl` = 9 chars in ATS — P0-05).
fn default_career_desktop_brand(game: &str) -> &'static str {
    let brand = if game == "ats" {
        "volvo_vnl"
    } else {
        "volvo_fh16"
    };
    debug_assert!(
        !brand.is_empty()
            && brand.len() <= 12
            && brand
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
    brand
}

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
            let _dest_os_lock = DestinationInstallOsLock::try_acquire(&docs, &game_home)?;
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
            let brand = default_career_desktop_brand(game);
            let profile_sii = format!(
                "SiiNunit\n{{\nuser_profile : _nameless.wf.prof {{\n face: 0\n brand: {brand}\n map_path: \"{map_module}\"\n logo: logo_0\n company_name: \"WorldForge Logistics\"\n male: true\n cached_experience: 0\n cached_distance: 0\n user_data: 0\n active_mods: 1\n active_mods[0]: \"{mod_entry}\"\n customization: 0\n cached_stats: 0\n cached_discovery: 0\n version: 4\n online_user_name: \"\"\n online_password: \"\"\n profile_name: \"{profile_name}\"\n creation_time: {now_unix}\n save_time: {now_unix}\n}}\n}}\n"
            );
            let marker_json = serde_json::json!({
                "managed_by": "WorldForge",
                "version": "0.18.0",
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
        let game_home = docs.join(game_folder);
        let _dest_os_lock = DestinationInstallOsLock::try_acquire(&docs, &game_home)?;
        let mod_dir = game_home.join("mod");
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
    let proj_guard = ActiveBuildGuard::try_acquire(
        &state.active_builds,
        &state.workspace_root,
        &id,
        Arc::new(AtomicBool::new(false)),
        format!("Project '{id}' is currently busy with a build, delete, or validation"),
    )?;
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

    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, StatusCode> {
        if ir_root
            .join(wf_compiler::pipeline::PUBLISH_IN_PROGRESS_MARKER)
            .exists()
        {
            return Err(StatusCode::CONFLICT);
        }
        std::fs::create_dir_all(&preview_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let manifest = read_manifest(&ir_root).map_err(|_| StatusCode::NOT_FOUND)?;
        let mut h = Sha256::new();
        h.update(b"world-glb-v0.18.0");
        if let Some(ref gen_id) = manifest.build_generation_id {
            h.update(gen_id.as_bytes());
        }
        if let Ok(attr_json) = serde_json::to_vec(&manifest.attribution) {
            h.update(&attr_json);
        }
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
            return std::fs::read(&out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
        }

        let (glb, attribution) = export_stitched_world_glb_bytes(
            &ir_root,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let mut rand_bytes = [0u8; 6];
        let _ = getrandom::fill(&mut rand_bytes);
        let tmp_glb = preview_dir.join(format!("world.{}.tmp.glb", hex::encode(rand_bytes)));
        std::fs::write(&tmp_glb, &glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        std::fs::rename(&tmp_glb, &out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let _ = std::fs::write(preview_dir.join("ATTRIBUTION.txt"), attribution);
        let _ = std::fs::write(&hash_out, combined_hash);
        Ok(glb)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;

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

    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, StatusCode> {
        if ir_root
            .join(wf_compiler::pipeline::PUBLISH_IN_PROGRESS_MARKER)
            .exists()
        {
            return Err(StatusCode::CONFLICT);
        }
        // Pass-5 P2-01: Always validate manifest membership BEFORE serving cached preview bytes
        // and include build_generation_id + attribution in cache invalidation!
        let manifest = read_manifest(&ir_root).map_err(|_| StatusCode::NOT_FOUND)?;
        if !manifest.tiles.iter().any(|t| t == &tile_id) {
            return Err(StatusCode::NOT_FOUND);
        }
        std::fs::create_dir_all(&preview_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let hash_out = preview_dir.join(format!("{tile_id}.glb.hash"));
        let tile_hash_path = ir_root.join("tiles").join(&tile_id).join(".tile_hash");
        let cur_tile_hash = std::fs::read_to_string(&tile_hash_path).ok();
        let combined_hash = cur_tile_hash.as_deref().map(|th| {
            let mut h = Sha256::new();
            h.update(b"tile-glb-v0.18.0");
            h.update(tile_id.as_bytes());
            h.update(th.as_bytes());
            if let Some(ref gen_id) = manifest.build_generation_id {
                h.update(gen_id.as_bytes());
            }
            if let Ok(attr_json) = serde_json::to_vec(&manifest.attribution) {
                h.update(&attr_json);
            }
            hex::encode(h.finalize())
        });
        if let Some(ref ch) = combined_hash
            && out_glb.is_file()
            && std::fs::read_to_string(&hash_out).ok().as_deref() == Some(ch.as_str())
        {
            return std::fs::read(&out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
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
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let data = std::fs::read(&tmp_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        std::fs::rename(&tmp_glb, &out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Some(ch) = combined_hash {
            let _ = std::fs::write(&hash_out, ch);
        }
        Ok(data)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;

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

// ── Multi-Part 1:19 Global Atlas (`wf_earth19`) ────────────────────────────────────────────────

#[derive(Default)]
struct Atlas19RwState {
    readers: usize,
    writer: bool,
}

static ATLAS19_RW: OnceLock<Mutex<HashMap<PathBuf, Atlas19RwState>>> = OnceLock::new();

fn atlas19_workspace_lock_key(workspace_root: &std::path::Path) -> PathBuf {
    std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf())
}

fn open_atlas19_os_lock_file(
    workspace_root: &std::path::Path,
) -> Result<std::fs::File, (StatusCode, Json<PluginEvent>)> {
    let root = atlas19_root(workspace_root);
    ensure_dir_chain_no_reparse(workspace_root, &root)?;
    std::fs::create_dir_all(&root)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    ensure_dir_chain_no_reparse(workspace_root, &root)?;
    let lock_path = root.join(".atlas19.lock");
    if lock_path.symlink_metadata().is_ok() {
        ensure_not_symlink_or_reparse_strict(&lock_path, false)?;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to open cross-process Atlas lockfile: {e}"),
            )
        })
}

/// Shared non-blocking read lease (both in-process AND cross-process via OS shared file lock).
/// Global lock acquisition order across the server is strictly:
/// `Atlas19Lease` -> `DESTINATION_MOD_LOCK` (+ cross-process install lock) -> `EDITOR_VALIDATION_LOCK`.
struct Atlas19ReadGuard {
    key: PathBuf,
    _os_lock: std::fs::File,
}

impl Atlas19ReadGuard {
    fn try_acquire(
        workspace_root: &std::path::Path,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        let key = atlas19_workspace_lock_key(workspace_root);
        let os_file = open_atlas19_os_lock_file(workspace_root)?;
        let m = ATLAS19_RW.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let mut map = m.lock().map_err(|_| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Atlas 1:19 lock poisoned",
                )
            })?;
            let st = map.entry(key.clone()).or_default();
            if st.writer {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    "A 1:19 Global Atlas export, toggle, removal, or core rebuild is currently running; wait for it to finish.",
                ));
            }
            st.readers += 1;
        }
        if let Err(err) = os_file.try_lock_shared() {
            if let Ok(mut map) = m.lock()
                && let Some(st) = map.get_mut(&key)
            {
                st.readers = st.readers.saturating_sub(1);
            }
            return match err {
                std::fs::TryLockError::WouldBlock => Err(json_err(
                    StatusCode::CONFLICT,
                    "Another WorldForge Studio process is currently modifying the 1:19 Global Atlas workspace; wait for it to finish.",
                )),
                std::fs::TryLockError::Error(io_err) => Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to acquire shared Atlas workspace lock: {io_err}"),
                )),
            };
        }
        Ok(Self {
            key,
            _os_lock: os_file,
        })
    }
}

impl Drop for Atlas19ReadGuard {
    fn drop(&mut self) {
        let _ = self._os_lock.unlock();
        if let Some(m) = ATLAS19_RW.get()
            && let Ok(mut map) = m.lock()
            && let Some(st) = map.get_mut(&self.key)
        {
            st.readers = st.readers.saturating_sub(1);
        }
    }
}

/// Exclusive non-blocking write lease (both in-process AND cross-process via OS exclusive file lock).
struct Atlas19WriteGuard {
    key: PathBuf,
    _os_lock: std::fs::File,
}

impl Atlas19WriteGuard {
    fn try_acquire(
        workspace_root: &std::path::Path,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        let key = atlas19_workspace_lock_key(workspace_root);
        let os_file = open_atlas19_os_lock_file(workspace_root)?;
        let m = ATLAS19_RW.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let mut map = m.lock().map_err(|_| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Atlas 1:19 lock poisoned",
                )
            })?;
            let st = map.entry(key.clone()).or_default();
            if st.writer || st.readers > 0 {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    "Another 1:19 Global Atlas operation (export, verify, install, or editor validation) is currently running; wait for it to finish.",
                ));
            }
            st.writer = true;
        }
        if let Err(err) = os_file.try_lock() {
            if let Ok(mut map) = m.lock()
                && let Some(st) = map.get_mut(&key)
            {
                st.writer = false;
            }
            return match err {
                std::fs::TryLockError::WouldBlock => Err(json_err(
                    StatusCode::CONFLICT,
                    "Another WorldForge Studio process is currently using the 1:19 Global Atlas workspace; wait for it to finish.",
                )),
                std::fs::TryLockError::Error(io_err) => Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to acquire exclusive Atlas workspace lock: {io_err}"),
                )),
            };
        }
        Ok(Self {
            key,
            _os_lock: os_file,
        })
    }
}

impl Drop for Atlas19WriteGuard {
    fn drop(&mut self) {
        let _ = self._os_lock.unlock();
        if let Some(m) = ATLAS19_RW.get()
            && let Ok(mut map) = m.lock()
            && let Some(st) = map.get_mut(&self.key)
        {
            st.writer = false;
        }
    }
}

/// Cross-process lock guarding a destination ETS2/ATS `Documents/<Game>` directory against
/// concurrent installs from two separate WorldForge Studio processes (NEW-P1-03).
struct DestinationInstallOsLock(std::fs::File);

impl DestinationInstallOsLock {
    fn try_acquire(
        docs: &std::path::Path,
        game_home: &std::path::Path,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        ensure_dir_chain_no_reparse(docs, game_home)?;
        std::fs::create_dir_all(game_home)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        ensure_dir_chain_no_reparse(docs, game_home)?;
        let lock_path = game_home.join(".worldforge_install.lock");
        if lock_path.symlink_metadata().is_ok() {
            ensure_not_symlink_or_reparse_strict(&lock_path, false)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to open destination install lockfile: {e}"),
                )
            })?;
        file.try_lock().map_err(|err| match err {
            std::fs::TryLockError::WouldBlock => json_err(
                StatusCode::CONFLICT,
                "Another WorldForge Studio process is currently installing mods into this game folder; wait for it to finish.",
            ),
            std::fs::TryLockError::Error(io_err) => json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to acquire destination install lock: {io_err}"),
            ),
        })?;
        Ok(Self(file))
    }
}

impl Drop for DestinationInstallOsLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn load_atlas19_registry_err(
    workspace_root: &std::path::Path,
) -> Result<Atlas19Registry, (StatusCode, Json<PluginEvent>)> {
    ensure_dir_chain_no_reparse(workspace_root, &atlas19_root(workspace_root))?;
    load_atlas19_registry(workspace_root).map_err(|e| {
        json_err(
            StatusCode::BAD_REQUEST,
            format!("Unable to load 1:19 Global Atlas registry safely: {e}"),
        )
    })
}

fn validated_part_archive_base_and_name(
    part: &Atlas19PartRecord,
    game: &str,
) -> Result<(String, String), (StatusCode, Json<PluginEvent>)> {
    if part.game_target != game {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Atlas part p{} belongs to '{}' instead of '{game}'",
                part.part_tag, part.game_target
            ),
        ));
    }
    let expected_base =
        canonical_part_archive_base(&part.part_tag, &part.slug).ok_or_else(|| {
            json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Atlas part registry record has invalid tag '{}' or slug '{}'",
                    part.part_tag, part.slug
                ),
            )
        })?;
    let expected_name = canonical_part_archive_name(&part.part_tag, &part.slug, game)
        .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid Atlas part archive name"))?;
    if part.archive_name != expected_name {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Atlas part p{} registry archive_name '{}' disagrees with canonical '{expected_name}'",
                part.part_tag, part.archive_name
            ),
        ));
    }
    Ok((expected_base, expected_name))
}

fn validated_core_archive_name(
    core: &Atlas19CoreRecord,
    game: &str,
) -> Result<(String, String), (StatusCode, Json<PluginEvent>)> {
    if core.game_target != game {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Atlas Core belongs to '{}' instead of '{game}'",
                core.game_target
            ),
        ));
    }
    let expected_base = canonical_core_archive_base();
    let expected_name = canonical_core_archive_name(game)
        .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid Atlas Core archive name"))?;
    if core.archive_name != expected_name {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!(
                "Atlas Core registry archive_name '{}' disagrees with canonical '{expected_name}'",
                core.archive_name
            ),
        ));
    }
    Ok((expected_base, expected_name))
}

fn resolve_expected_atlas19_part_archive(
    workspace_root: &std::path::Path,
    part: &Atlas19PartRecord,
    game: &str,
) -> Result<(PathBuf, String, String), (StatusCode, Json<PluginEvent>)> {
    let (base, expected_name) = validated_part_archive_base_and_name(part, game)?;
    let parts_dir = atlas19_root(workspace_root).join("parts");
    ensure_dir_chain_no_reparse(workspace_root, &parts_dir)?;
    let canon_parts = std::fs::canonicalize(&parts_dir).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            "1:19 Global Atlas parts directory does not exist yet",
        )
    })?;
    let expected_path = parts_dir.join(&expected_name);
    ensure_not_symlink_or_reparse_strict(&expected_path, false)?;
    let canon_expected = std::fs::canonicalize(&expected_path).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("Atlas part archive missing: {expected_name}"),
        )
    })?;
    if canon_expected.parent() != Some(canon_parts.as_path()) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Atlas part archive escaped atlas19/parts directory",
        ));
    }
    if !part.archive_path.is_empty() {
        let recorded_canon = std::fs::canonicalize(&part.archive_path).map_err(|_| {
            json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Atlas part p{} recorded archive_path does not match expected archive '{expected_name}'",
                    part.part_tag
                ),
            )
        })?;
        if recorded_canon != canon_expected {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Atlas part p{} recorded archive_path disagrees with canonical '{expected_name}'",
                    part.part_tag
                ),
            ));
        }
    }
    Ok((canon_expected, base, expected_name))
}

fn resolve_expected_atlas19_core_archive(
    workspace_root: &std::path::Path,
    core: &Atlas19CoreRecord,
    game: &str,
) -> Result<(PathBuf, String, String), (StatusCode, Json<PluginEvent>)> {
    let (base, expected_name) = validated_core_archive_name(core, game)?;
    let core_dir = atlas19_root(workspace_root).join("core");
    ensure_dir_chain_no_reparse(workspace_root, &core_dir)?;
    let canon_core = std::fs::canonicalize(&core_dir).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            "1:19 Global Atlas core directory does not exist yet",
        )
    })?;
    let expected_path = core_dir.join(&expected_name);
    ensure_not_symlink_or_reparse_strict(&expected_path, false)?;
    let canon_expected = std::fs::canonicalize(&expected_path).map_err(|_| {
        json_err(
            StatusCode::NOT_FOUND,
            format!("Atlas Core archive missing: {expected_name}"),
        )
    })?;
    if canon_expected.parent() != Some(canon_core.as_path()) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Atlas Core archive escaped atlas19/core directory",
        ));
    }
    if !core.archive_path.is_empty() {
        let recorded_canon = std::fs::canonicalize(&core.archive_path).map_err(|_| {
            json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Atlas Core recorded archive_path does not match expected archive '{expected_name}'"
                ),
            )
        })?;
        if recorded_canon != canon_expected {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Atlas Core recorded archive_path disagrees with canonical '{expected_name}'"
                ),
            ));
        }
    }
    Ok((canon_expected, base, expected_name))
}

fn ensure_atlas19_subdir_safe(
    workspace_root: &std::path::Path,
    subdir: &str,
) -> Result<PathBuf, (StatusCode, Json<PluginEvent>)> {
    let dir = atlas19_root(workspace_root).join(subdir);
    ensure_dir_chain_no_reparse(workspace_root, &dir)?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    ensure_dir_chain_no_reparse(workspace_root, &dir)?;
    Ok(dir)
}

/// Validates the full directory chain (`workspace_root -> atlas19 -> core`) before returning the
/// canonical retired Core archive path for deletion (NEW-P1-01). Returns `Ok(None)` if `atlas19/core`
/// does not exist yet, and fails closed if any parent directory is a symlink or Windows reparse point.
fn resolve_safe_retired_core_path(
    workspace_root: &std::path::Path,
    game: &str,
) -> Result<Option<PathBuf>, (StatusCode, Json<PluginEvent>)> {
    let core_name = canonical_core_archive_name(game)
        .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid Core archive name"))?;
    let core_dir = atlas19_root(workspace_root).join("core");
    ensure_dir_chain_no_reparse(workspace_root, &core_dir)?;
    match std::fs::symlink_metadata(&core_dir) {
        Ok(_) => ensure_not_symlink_or_reparse_strict(&core_dir, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Cannot inspect atlas19/core directory: {e}"),
            ));
        }
    }
    let canon_core_dir = std::fs::canonicalize(&core_dir)
        .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))?;
    Ok(Some(canon_core_dir.join(core_name)))
}

fn random_hex_nonce() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    hex::encode(b)
}

/// Holds backup paths for a promoted `.scs` + `.scs.meta.json` archive pair so a failed Core or
/// registry commit can cleanly roll back to the previous generation without losing live files.
struct PromotedArchivePair {
    live_scs: PathBuf,
    live_meta: PathBuf,
    bak_scs: Option<PathBuf>,
    bak_meta: Option<PathBuf>,
}

impl PromotedArchivePair {
    fn promote(
        staged_scs: &std::path::Path,
        staged_meta: &std::path::Path,
        live_scs: PathBuf,
        live_meta: PathBuf,
    ) -> Result<Self, (StatusCode, Json<PluginEvent>)> {
        let nonce = random_hex_nonce();
        let mut bak_scs = None;
        let mut bak_meta = None;
        if live_scs.symlink_metadata().is_ok() {
            ensure_not_symlink_or_reparse_strict(&live_scs, false)?;
            let b = PathBuf::from(format!("{}.{nonce}.bak", live_scs.display()));
            std::fs::copy(&live_scs, &b).map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to back up existing archive before promotion: {e}"),
                )
            })?;
            bak_scs = Some(b);
        }
        if live_meta.symlink_metadata().is_ok() {
            ensure_not_symlink_or_reparse_strict(&live_meta, false)?;
            let b = PathBuf::from(format!("{}.{nonce}.bak", live_meta.display()));
            std::fs::copy(&live_meta, &b).map_err(|e| {
                if let Some(ref bs) = bak_scs {
                    let _ = std::fs::remove_file(bs);
                }
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to back up existing receipt before promotion: {e}"),
                )
            })?;
            bak_meta = Some(b);
        }

        if let Err(e) = std::fs::rename(staged_scs, &live_scs) {
            if let Some(ref bs) = bak_scs {
                let _ = std::fs::remove_file(bs);
            }
            if let Some(ref bm) = bak_meta {
                let _ = std::fs::remove_file(bm);
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to promote staged archive: {e}"),
            ));
        }

        if let Err(e) = std::fs::rename(staged_meta, &live_meta) {
            let mut rb_errs = Vec::new();
            if let Some(ref bs) = bak_scs {
                if let Err(re) = std::fs::rename(bs, &live_scs) {
                    rb_errs.push(format!(
                        "restore '{}' from '{}' failed: {re}",
                        live_scs.display(),
                        bs.display()
                    ));
                }
            } else if let Err(re) = std::fs::remove_file(&live_scs) {
                rb_errs.push(format!(
                    "remove newly promoted '{}' failed: {re}",
                    live_scs.display()
                ));
            }
            if rb_errs.is_empty() {
                if let Some(ref bm) = bak_meta {
                    let _ = std::fs::remove_file(bm);
                }
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to promote staged receipt (restored archive): {e}"),
                ));
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Failed to promote staged receipt ({e}); INCONSISTENT GENERATION — rollback failed (recovery .bak files preserved): {}",
                    rb_errs.join("; ")
                ),
            ));
        }

        Ok(Self {
            live_scs,
            live_meta,
            bak_scs,
            bak_meta,
        })
    }

    /// Restores the prior `.scs` and `.scs.meta.json` generation, returning every restoration
    /// failure explicitly while preserving `.bak` recovery artifacts when any rename fails (NEW-P1-02).
    fn rollback(self) -> Result<(), Vec<String>> {
        let mut errs = Vec::new();
        if let Some(bs) = self.bak_scs {
            if let Err(e) = std::fs::rename(&bs, &self.live_scs) {
                errs.push(format!(
                    "Could not restore '{}' from preserved backup '{}': {e}",
                    self.live_scs.display(),
                    bs.display()
                ));
            }
        } else if self.live_scs.symlink_metadata().is_ok()
            && let Err(e) = std::fs::remove_file(&self.live_scs)
        {
            errs.push(format!(
                "Could not remove newly promoted archive '{}': {e}",
                self.live_scs.display()
            ));
        }
        if let Some(bm) = self.bak_meta {
            if let Err(e) = std::fs::rename(&bm, &self.live_meta) {
                errs.push(format!(
                    "Could not restore '{}' from preserved backup '{}': {e}",
                    self.live_meta.display(),
                    bm.display()
                ));
            }
        } else if self.live_meta.symlink_metadata().is_ok()
            && let Err(e) = std::fs::remove_file(&self.live_meta)
        {
            errs.push(format!(
                "Could not remove newly promoted receipt '{}': {e}",
                self.live_meta.display()
            ));
        }
        if errs.is_empty() { Ok(()) } else { Err(errs) }
    }

    fn commit_cleanup(self, warnings: &mut Vec<String>) {
        if let Some(bs) = self.bak_scs
            && let Err(e) = std::fs::remove_file(&bs)
        {
            warnings.push(format!("Could not remove backup '{}': {e}", bs.display()));
        }
        if let Some(bm) = self.bak_meta
            && let Err(e) = std::fs::remove_file(&bm)
        {
            warnings.push(format!(
                "Could not remove receipt backup '{}': {e}",
                bm.display()
            ));
        }
    }
}

fn format_with_rollback_errors(primary_msg: String, rollback_errs: &[String]) -> String {
    if rollback_errs.is_empty() {
        primary_msg
    } else {
        format!(
            "{primary_msg}; INCONSISTENT GENERATION — rollback failed (recovery .bak files preserved): {}",
            rollback_errs.join("; ")
        )
    }
}

struct StagedAtlasCore {
    stage_dir: PathBuf,
    staged_scs: PathBuf,
    staged_meta: PathBuf,
    live_scs: PathBuf,
    live_meta: PathBuf,
    record: Atlas19CoreRecord,
}

fn write_parts_json_tempfile(
    part_paths: &[String],
) -> Result<tempfile::TempPath, (StatusCode, Json<PluginEvent>)> {
    use std::io::Write;
    let mut tf = tempfile::Builder::new()
        .prefix("wf_atlas_parts_")
        .suffix(".json")
        .tempfile()
        .map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to create parts manifest temp file: {e}"),
            )
        })?;
    let json = serde_json::to_vec(part_paths)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    tf.write_all(&json)
        .and_then(|_| tf.flush())
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    // Close the write handle immediately (required on Windows so child exporter-scs can open it)
    // while retaining RAII auto-deletion via TempPath!
    Ok(tf.into_temp_path())
}

/// Encodes a string value safely for quoted SCS SII literals (strips control chars / line breaks,
/// escapes backslashes and double quotes so arbitrary display names can never break `profile.sii`).
fn encode_sii_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\r' | '\n' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

#[derive(Deserialize)]
struct Atlas19GameQuery {
    #[serde(default = "default_ets2_game")]
    game: String,
}

fn default_ets2_game() -> String {
    "ets2".to_string()
}

#[derive(Deserialize)]
struct Atlas19ExportPartRequest {
    project_id: String,
    #[serde(default = "default_ets2_game")]
    game_target: String,
    #[serde(default)]
    catalog_slug: Option<String>,
    #[serde(default)]
    display_title: Option<String>,
    #[serde(default = "default_base_dlc")]
    dlc_mode: String,
    #[serde(default = "default_balanced_perf")]
    perf_tier: String,
    #[serde(default)]
    building_budget: Option<u32>,
    #[serde(default = "default_true")]
    rebuild_core: bool,
    #[serde(default)]
    allow_synthetic_catalog: bool,
}

fn default_base_dlc() -> String {
    "base".to_string()
}

fn default_balanced_perf() -> String {
    "balanced".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct Atlas19TogglePartRequest {
    part_tag: String,
    #[serde(default = "default_ets2_game")]
    game_target: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct Atlas19RemovePartRequest {
    part_tag: String,
    #[serde(default = "default_ets2_game")]
    game_target: String,
}

#[derive(Deserialize)]
struct Atlas19GameActionRequest {
    #[serde(default = "default_ets2_game")]
    game_target: String,
    #[serde(default = "default_true")]
    create_profile: bool,
}

#[derive(Serialize)]
struct Atlas19CatalogItemStatus {
    part_tag: &'static str,
    slug: &'static str,
    name: &'static str,
    continent: &'static str,
    bbox: [f64; 4],
    center: [f64; 2],
    pbf_key: &'static str,
    country_codes: &'static [&'static str],
    est_sectors_19: u32,
    full_rect_sectors_19: u32,
    est_archive_mb: u32,
    preferred_sector_x: i32,
    preferred_sector_z: i32,
    pbf_cached: bool,
    pbf_local_path: Option<String>,
    pbf_source_key: Option<&'static str>,
    built: bool,
    enabled: bool,
    built_project_id: Option<String>,
    emitted_sector_count: usize,
    archive_bytes: u64,
}

#[derive(Serialize)]
struct Atlas19Summary {
    total_curated_regions: usize,
    built_part_count: usize,
    active_part_count: usize,
    total_emitted_sectors: usize,
    total_archive_bytes: u64,
    total_roads: u64,
    total_buildings: u64,
    ferry_connection_count: usize,
    core_ready: bool,
    core_needs_rebuild: bool,
    recommended_max_simultaneous_sectors: usize,
    ram_advisory: Option<String>,
}

#[derive(Serialize)]
struct Atlas19StatusResponse {
    atlas_world: String,
    scale: String,
    game_target: String,
    catalog: Vec<Atlas19CatalogItemStatus>,
    parts: Vec<Atlas19PartRecord>,
    core: Option<Atlas19CoreRecord>,
    summary: Atlas19Summary,
}

/// Builds canonical tag-sorted Core manifest JSON & deterministic input fingerprint so
/// registry record permutations always yield byte-identical Core inputs, spawn selection,
/// and >10-part cyclic ferry-ring topology (P3-P2-02).
fn build_canonical_core_manifest_and_fingerprint<'a>(
    parts: &'a [Atlas19PartRecord],
    game: &str,
) -> (Vec<&'a Atlas19PartRecord>, serde_json::Value, String) {
    let mut active_parts: Vec<&Atlas19PartRecord> = parts
        .iter()
        .filter(|p| p.game_target == game && p.enabled)
        .collect();
    active_parts.sort_by(|a, b| a.part_tag.cmp(&b.part_tag));
    let manifest_parts: Vec<serde_json::Value> = active_parts
        .iter()
        .map(|p| {
            serde_json::json!({
                "part_tag": p.part_tag,
                "label": p.label,
                "gateway_ferry_token": p.gateway_ferry_token,
                "gateway_ferry_name": p.gateway_ferry_name,
                "origin_lat": p.origin_lat,
                "origin_lon": p.origin_lon,
                "bounds_min_x": p.bounds_min_x,
                "bounds_max_x": p.bounds_max_x,
                "bounds_min_z": p.bounds_min_z,
                "bounds_max_z": p.bounds_max_z,
                "spawn_position": p.spawn_position,
                "spawn_rotation": p.spawn_rotation,
            })
        })
        .collect();
    let core_manifest_json = serde_json::json!({
        "atlas_world": DEFAULT_ATLAS_WORLD,
        "parts": manifest_parts,
    });
    let input_fingerprint = compute_core_input_fingerprint(&active_parts, game);
    (active_parts, core_manifest_json, input_fingerprint)
}

/// Stages a new Core archive into an isolated directory under `atlas19/core/.stage_<nonce>` without
/// mutating the currently live Core archive or `registry.json` (P1-02).
fn stage_atlas19_core_sync(
    workspace_root: &std::path::Path,
    plugin: &PluginManifest,
    reg: &Atlas19Registry,
    game: &str,
) -> Result<Option<StagedAtlasCore>, (StatusCode, Json<PluginEvent>)> {
    let (active_parts, core_manifest_json, input_fingerprint) =
        build_canonical_core_manifest_and_fingerprint(&reg.parts, game);
    let core_dir = ensure_atlas19_subdir_safe(workspace_root, "core")?;

    if active_parts.is_empty() {
        return Ok(None);
    }

    // NEW-P0-01: Validate every active part's tag, owned gateway token grammar, and uniqueness
    // BEFORE creating any staging files or invoking exporter-scs!
    let mut seen_tags = HashSet::new();
    let mut seen_gateways = HashSet::new();
    for p in &active_parts {
        if !is_valid_part_tag(&p.part_tag) {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Invalid Atlas part tag '{}' in registry", p.part_tag),
            ));
        }
        if !seen_tags.insert(p.part_tag.to_ascii_lowercase()) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!("Duplicate Atlas part tag 'p{}' in active set", p.part_tag),
            ));
        }
        if !is_valid_gateway_ferry_token(&p.gateway_ferry_token, &p.part_tag) {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!(
                    "Invalid or unowned gateway_ferry_token '{}' for Atlas part 'p{}'",
                    p.gateway_ferry_token, p.part_tag
                ),
            ));
        }
        if !seen_gateways.insert(p.gateway_ferry_token.to_ascii_lowercase()) {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "Duplicate gateway_ferry_token '{}' across active Atlas parts",
                    p.gateway_ferry_token
                ),
            ));
        }
    }

    let core_name = canonical_core_archive_name(game)
        .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid Core archive name"))?;
    let live_scs = core_dir.join(&core_name);
    let live_meta = core_dir.join(format!("{core_name}.meta.json"));

    let stage_dir = core_dir.join(format!(".stage_core_{game}_{}", random_hex_nonce()));
    std::fs::create_dir(&stage_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    let stage_result: Result<StagedAtlasCore, (StatusCode, Json<PluginEvent>)> = (|| {
        let manifest_path = stage_dir.join(format!("core_manifest_{game}.json"));
        let manifest_bytes = serde_json::to_vec_pretty(&core_manifest_json)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        write_file_exclusive(&manifest_path, &manifest_bytes)?;

        let manifest_str = manifest_path.to_string_lossy().to_string();
        let out_str = stage_dir.to_string_lossy().to_string();
        let ev = run_plugin_command_structured(
            plugin,
            "export-core",
            &[
                "--manifest",
                &manifest_str,
                "--out",
                &out_str,
                "--game",
                game,
            ],
        )
        .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("Core export failed: {e}")))?;
        if ev.status != "ok" {
            return Err(json_err(StatusCode::BAD_REQUEST, ev.message));
        }

        let staged_scs = stage_dir.join(&core_name);
        let staged_meta = stage_dir.join(format!("{core_name}.meta.json"));
        let actual_sha = compute_file_sha256(&staged_scs)?;
        let core_bytes = std::fs::metadata(&staged_scs).map_or(0, |m| m.len());
        // NEW-P1-04: Validate Core receipt strictly (matching Part receipt rigor; no default fallback!)
        let meta_text = std::fs::read_to_string(&staged_meta).map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Missing exported Atlas Core receipt: {e}"),
            )
        })?;
        let meta_val: serde_json::Value = serde_json::from_str(&meta_text).map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Invalid exported Atlas Core receipt JSON: {e}"),
            )
        })?;
        let meta_sha = meta_val
            .get("sha256")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !meta_sha.eq_ignore_ascii_case(&actual_sha) {
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Exported Atlas Core SHA-256 mismatch against receipt",
            ));
        }
        let pkg_ver = meta_val
            .get("package_version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Exported Atlas Core receipt missing package_version",
                )
            })?
            .to_string();
        let receipt_part_count = meta_val
            .get("part_count")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Exported Atlas Core receipt missing part_count",
                )
            })? as usize;
        if receipt_part_count != active_parts.len() {
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Exported Atlas Core receipt part_count ({receipt_part_count}) disagrees with active parts ({})",
                    active_parts.len()
                ),
            ));
        }
        let ferry_count = meta_val
            .get("ferry_connection_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());

        let record = Atlas19CoreRecord {
            game_target: game.to_string(),
            archive_name: core_name.clone(),
            archive_path: live_scs.to_string_lossy().to_string(),
            archive_sha256: actual_sha,
            archive_bytes: core_bytes,
            package_version: pkg_ver,
            part_count: active_parts.len(),
            ferry_connection_count: ferry_count,
            included_part_tags: active_parts.iter().map(|p| p.part_tag.clone()).collect(),
            input_fingerprint,
            updated_at_unix: now_unix,
        };

        Ok(StagedAtlasCore {
            stage_dir: stage_dir.clone(),
            staged_scs,
            staged_meta,
            live_scs,
            live_meta,
            record,
        })
    })();

    if stage_result.is_err() {
        let _ = std::fs::remove_dir_all(&stage_dir);
    }
    stage_result.map(Some)
}

fn delete_retired_archive_pair(scs_path: &std::path::Path, warnings: &mut Vec<String>) {
    if scs_path.symlink_metadata().is_ok() {
        match ensure_not_symlink_or_reparse_strict(scs_path, false) {
            Ok(()) => {
                if let Err(e) = std::fs::remove_file(scs_path) {
                    warnings.push(format!(
                        "Could not remove retired archive '{}': {e}",
                        scs_path.display()
                    ));
                }
            }
            Err(_) => {
                warnings.push(format!(
                    "Skipped deleting unexpected non-regular archive path '{}'",
                    scs_path.display()
                ));
            }
        }
    }
    let meta = PathBuf::from(format!("{}.meta.json", scs_path.display()));
    if meta.symlink_metadata().is_ok() {
        match ensure_not_symlink_or_reparse_strict(&meta, false) {
            Ok(()) => {
                if let Err(e) = std::fs::remove_file(&meta) {
                    warnings.push(format!(
                        "Could not remove retired receipt '{}': {e}",
                        meta.display()
                    ));
                }
            }
            Err(_) => {
                warnings.push(format!(
                    "Skipped deleting unexpected non-regular receipt path '{}'",
                    meta.display()
                ));
            }
        }
    }
}

async fn atlas19_status(
    State(state): State<AppState>,
    Query(q): Query<Atlas19GameQuery>,
) -> Result<Json<Atlas19StatusResponse>, (StatusCode, Json<PluginEvent>)> {
    let game = parse_game_target(&q.game)?;
    let ws = state.workspace_root.clone();
    let resp = tokio::task::spawn_blocking(move || {
        let reg = load_atlas19_registry_err(&ws)?;
        let pbf_dir = ws.join("pbf_cache");
        let game_parts: Vec<Atlas19PartRecord> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game)
            .cloned()
            .collect();
        // Pass-5 P2: Resolve EACH registered part to AT MOST ONE canonical curated catalog slug
        // so legacy records (e.g. Greenland registered as v0.15 `0r` / `na_canada_east_gl`, or
        // Anchorage registered as v0.15 `0n` / `na_us_west`) never mark TWO regions as built!
        let mut by_resolved_slug: HashMap<&'static str, &Atlas19PartRecord> = HashMap::new();
        for p in &game_parts {
            if let Some((reg_c, _)) = resolve_registered_part_region(p) {
                by_resolved_slug.entry(reg_c.slug).or_insert(p);
            }
        }

        // v0.16.0: Recognize cached Planet Earth (`planet-latest.osm.pbf`) as a valid local PBF source
        // for ALL 36 curated 1:19 packs when the pack's narrower continent extract is not separately cached!
        let planet_cached_path: Option<String> = geofabrik_spec_for_key("EARTH").and_then(|spec| {
            let (pbf_path, _) = pbf_cache_paths(spec, &pbf_dir);
            let meta = std::fs::metadata(&pbf_path).ok()?;
            if meta.is_file() && meta.len() > 1024 {
                Some(pbf_path.to_string_lossy().to_string())
            } else {
                None
            }
        });

        let catalog: Vec<Atlas19CatalogItemStatus> = ATLAS19_CURATED_REGIONS
            .iter()
            .map(|c| {
                let exact_cached = geofabrik_spec_for_key(c.pbf_key).and_then(|spec| {
                    let (pbf_path, _) = pbf_cache_paths(spec, &pbf_dir);
                    let meta = std::fs::metadata(&pbf_path).ok()?;
                    if meta.is_file() && meta.len() > 1024 {
                        Some(pbf_path.to_string_lossy().to_string())
                    } else {
                        None
                    }
                });
                let (pbf_cached, pbf_local_path, pbf_source_key) = if let Some(p) = exact_cached {
                    (true, Some(p), Some(c.pbf_key))
                } else if let Some(ref planet_p) = planet_cached_path {
                    (true, Some(planet_p.clone()), Some("EARTH"))
                } else {
                    (false, None, None)
                };
                let built_rec = by_resolved_slug.get(c.slug).copied();
                Atlas19CatalogItemStatus {
                    part_tag: c.part_tag,
                    slug: c.slug,
                    name: c.name,
                    continent: c.continent,
                    bbox: c.bbox,
                    center: c.center,
                    pbf_key: c.pbf_key,
                    country_codes: c.country_codes,
                    est_sectors_19: c.est_sectors_19,
                    full_rect_sectors_19: compute_full_rect_sectors_19(c.bbox),
                    est_archive_mb: c.est_archive_mb,
                    preferred_sector_x: c.preferred_sector_x,
                    preferred_sector_z: c.preferred_sector_z,
                    pbf_cached,
                    pbf_local_path,
                    pbf_source_key,
                    built: built_rec.is_some(),
                    enabled: built_rec.is_some_and(|r| r.enabled),
                    built_project_id: built_rec.map(|r| r.project_id.clone()),
                    emitted_sector_count: built_rec.map_or(0, |r| r.emitted_sectors.len()),
                    archive_bytes: built_rec.map_or(0, |r| r.archive_bytes),
                }
            })
            .collect();

        let core = reg.cores.get(game).cloned();
        let active_parts: Vec<&Atlas19PartRecord> =
            game_parts.iter().filter(|p| p.enabled).collect();
        let core_ready = core
            .as_ref()
            .is_some_and(|c| is_core_fresh_for_parts(c, &active_parts, game));
        let total_emitted_sectors: usize = active_parts
            .iter()
            .map(|p| p.emitted_sectors.len())
            .sum();
        let total_archive_bytes: u64 = active_parts.iter().map(|p| p.archive_bytes).sum::<u64>()
            + if core_ready {
                core.as_ref().map_or(0, |c| c.archive_bytes)
            } else {
                0
            };
        let total_roads: u64 = active_parts.iter().map(|p| u64::from(p.road_count)).sum();
        let total_buildings: u64 = active_parts
            .iter()
            .map(|p| u64::from(p.building_count))
            .sum();
        let recommended_max = 2000usize;
        let ram_advisory = if total_emitted_sectors > recommended_max {
            Some(format!(
                "{total_emitted_sectors} active 1:19 sectors exceed the ~{recommended_max}-sector smooth-RAM sweet spot (~20+ GB RAM). Keep all parts installed and toggle continents on/off per session as needed."
            ))
        } else {
            None
        };

        Ok::<Atlas19StatusResponse, (StatusCode, Json<PluginEvent>)>(Atlas19StatusResponse {
            atlas_world: DEFAULT_ATLAS_WORLD.to_string(),
            scale: ATLAS_WORLD_SCALE.to_string(),
            game_target: game.to_string(),
            catalog,
            parts: game_parts.clone(),
            summary: Atlas19Summary {
                total_curated_regions: ATLAS19_CURATED_REGIONS.len(),
                built_part_count: game_parts.len(),
                active_part_count: active_parts.len(),
                total_emitted_sectors,
                total_archive_bytes,
                total_roads,
                total_buildings,
                ferry_connection_count: if core_ready {
                    core.as_ref().map_or(0, |c| c.ferry_connection_count)
                } else {
                    0
                },
                core_ready,
                core_needs_rebuild: !active_parts.is_empty() && !core_ready,
                recommended_max_simultaneous_sectors: recommended_max,
                ram_advisory,
            },
            core: if core_ready { core } else { None },
        })
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas status panicked"))??;
    Ok(Json(resp))
}

async fn atlas19_export_part(
    State(state): State<AppState>,
    Json(req): Json<Atlas19ExportPartRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(&req.project_id)
        || !is_safe_segment(&req.dlc_mode)
        || !is_safe_segment(&req.perf_tier)
    {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Invalid Atlas 1:19 export parameters",
        ));
    }
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;

    // P1-04 & P3-P1-04: Acquire both in-process AND cross-process OS project lease BEFORE reading manifest.json!
    let build_guard = ActiveBuildGuard::try_acquire(
        &state.active_builds,
        &state.workspace_root,
        &req.project_id,
        Arc::new(AtomicBool::new(false)),
        format!(
            "Project '{}' is currently building or being modified; wait for it to finish before exporting to 1:19 Global Atlas.",
            req.project_id
        ),
    )?;

    let ws = state.workspace_root.clone();
    let progress_tx = state.progress_tx.clone();

    let (part_rec, core_rec, coverage_warning, cleanup_warnings) = tokio::task::spawn_blocking(move || {
        let _project_lease = build_guard;
        let _atlas_write = Atlas19WriteGuard::try_acquire(&ws)?;

        let proj_dir = ws.join("projects").join(&req.project_id);
        let ir_root = proj_dir.join("ir/v1");
        let manifest = validate_project_export_consistency(&proj_dir, &ir_root)?;
        if manifest.scale != ScaleMode::OneToNineteen {
            return Err(json_err(
                StatusCode::CONFLICT,
                format!(
                    "1:19 Global Atlas requires full 1:19 scale (OneToNineteen), but '{}' was compiled at {:?}. Rebuild it at 1:19 scale without shrinking!",
                    req.project_id, manifest.scale
                ),
            ));
        }

        let proj_meta_val: serde_json::Value = std::fs::read_to_string(proj_dir.join("project.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let proj_meta_name = proj_meta_val
            .get("selection_name")
            .and_then(|x| x.as_str())
            .map(str::to_string);
        let proj_pbf_path = proj_meta_val
            .get("pbf_path")
            .and_then(|x| x.as_str())
            .unwrap_or("");

        let mut reg = load_atlas19_registry_err(&ws)?;
        let existing_same = reg
            .parts
            .iter()
            .find(|p| p.game_target == game && p.project_id == req.project_id)
            .cloned();

        // NEW-P2-03, Pass-5 P2 & Pass-7 P2-02: Preserve an already-registered project's curated
        // catalog identity AND durable historical provenance across BOTH implicit re-exports AND
        // Studio's normal explicit canonical `catalog_slug` re-exports (e.g. Studio reopening a
        // migrated Nunavut record and submitting `catalog_slug: "na_canada_east"`). Fresh explicit
        // selections or explicit switches to an unrelated region always validate against modern bounds!
        let explicit_catalog_slug = req
            .catalog_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let existing_resolved = existing_same.as_ref().and_then(resolve_registered_part_region);
        let existing_provenance_slug: Option<&str> = existing_same
            .as_ref()
            .and_then(|ex| ex.legacy_catalog_slug.as_deref().or(ex.catalog_slug.as_deref()));
        let explicit_matches_existing_identity = existing_same.as_ref().is_some_and(|ex| {
            explicit_catalog_slug.is_none()
                || explicit_catalog_slug.is_some_and(|e| {
                    ex.legacy_catalog_slug
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(e))
                        || ex
                            .catalog_slug
                            .as_deref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(e))
                        || existing_resolved.is_some_and(|(rc, _)| {
                            rc.slug.eq_ignore_ascii_case(e) || rc.part_tag.eq_ignore_ascii_case(e)
                        })
                })
        });
        let allow_historical_bounds = explicit_matches_existing_identity
            && existing_same.as_ref().is_some_and(|ex| {
                ex.legacy_catalog_slug.is_some()
                    || existing_resolved.is_some_and(|(_, leg)| leg.is_some())
            });
        let effective_catalog_slug: Option<String> =
            if allow_historical_bounds && let Some(prov) = existing_provenance_slug {
                Some(prov.to_string())
            } else {
                explicit_catalog_slug
                    .map(str::to_string)
                    .or_else(|| existing_provenance_slug.map(str::to_string))
            };

        let mut legacy_migration_advisory: Option<&'static str> = None;
        let mut persisted_legacy_slug: Option<String> = None;
        let curated = match effective_catalog_slug.as_deref() {
            Some(slug_raw) => {
                let (c, legacy_info) = resolve_curated_region_for_origin(
                    slug_raw,
                    Some(manifest.origin_lat),
                    Some(manifest.origin_lon),
                    allow_historical_bounds,
                )
                .ok_or_else(|| {
                    json_err(
                        StatusCode::BAD_REQUEST,
                        format!("Unknown 1:19 Global Atlas catalog region '{slug_raw}'"),
                    )
                })?;
                // P2-06 & Pass-5 P2: Verify built project origin actually falls within the advertised
                // curated region (or the v0.15 union bbox when migrating a split legacy slug), and
                // persist `legacy_catalog_slug` whenever the origin falls outside the narrowed modern
                // bbox so repeated implicit re-exports continue validating durably!
                let [s, w, n, e] = legacy_info.map(|(bb, _)| bb).unwrap_or(c.bbox);
                let lat = manifest.origin_lat;
                let lon = manifest.origin_lon;
                if let Some((_, adv)) = legacy_info {
                    legacy_migration_advisory = Some(adv);
                    let [cs, cw, cn, ce] = c.bbox;
                    let outside_modern_bbox =
                        lat < cs - 1.0 || lat > cn + 1.0 || lon < cw - 1.0 || lon > ce + 1.0;
                    if outside_modern_bbox {
                        persisted_legacy_slug = Some(slug_raw.to_ascii_lowercase());
                    }
                }
                if lat < s - 1.0 || lat > n + 1.0 || lon < w - 1.0 || lon > e + 1.0 {
                    return Err(json_err(
                        StatusCode::CONFLICT,
                        format!(
                            "Built project '{}' ({lat:.2}, {lon:.2}) lies outside curated region '{}' bbox; rebuild that region or add without catalog_slug.",
                            req.project_id, c.name
                        ),
                    ));
                }
                Some(c)
            }
            None => None,
        };

        // P2-06 & NEW-P2-02: Determine PBF source identity via canonical extract filenames (not loose substring matching!)
        let mut coverage_warning: Option<String> = legacy_migration_advisory.map(str::to_string);
        if let Some(c) = curated
            && !proj_pbf_path.is_empty()
            && let Some(req_spec) = geofabrik_spec_for_key(c.pbf_key)
            && req_spec.scope == "continent"
        {
            let pbf_fname = std::path::Path::new(proj_pbf_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let matched_spec = pbf_extract_catalog().iter().find(|spec| {
                let canonical_name = format!("{}.osm.pbf", pbf_canonical_stem(spec).to_ascii_lowercase());
                let url_fname = spec
                    .url
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                pbf_fname == canonical_name || (!url_fname.is_empty() && pbf_fname == url_fname)
            });
            let covers_full_region = matched_spec
                .is_some_and(|sp| sp.key == "EARTH" || sp.key == req_spec.key);
            if !covers_full_region {
                let detected_label = matched_spec
                    .map(|sp| format!("{} ({})", sp.label, sp.key))
                    .unwrap_or_else(|| format!("custom extract '{pbf_fname}'"));
                coverage_warning = Some(format!(
                    "Partial source coverage: '{}' spans multiple countries (recommended PBF: {} / {}) but was built from {}.",
                    c.name, c.pbf_key, req_spec.label, detected_label
                ));
            }
        }

        let used_tags: HashSet<String> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game)
            .map(|p| p.part_tag.to_ascii_lowercase())
            .collect();

        let part_tag = if let Some(c) = curated {
            c.part_tag.to_string()
        } else if let Some(ref ex) = existing_same {
            ex.part_tag.clone()
        } else {
            allocate_next_custom_part_tag(&used_tags).ok_or_else(|| {
                json_err(
                    StatusCode::CONFLICT,
                    "All 1,260 custom 1:19 Global Atlas part tags are in use",
                )
            })?
        };
        if !is_valid_part_tag(&part_tag) {
            return Err(json_err(StatusCode::BAD_REQUEST, "Invalid part tag"));
        }

        let previous_same_tag = reg
            .parts
            .iter()
            .find(|p| p.game_target == game && p.part_tag.eq_ignore_ascii_case(&part_tag))
            .cloned();

        // Pass-6 P1-02: Never silently overwrite/delete an unrelated legacy project currently
        // occupying physical `part_tag` that logically belongs to a DIFFERENT curated region
        // (e.g. legacy Nuuk occupying `0r` -> `na_greenland` when exporting `na_canada_east`, or
        // legacy Anchorage occupying `0n` -> `na_alaska` when exporting `na_us_west`)!
        if let Some(ref prev) = previous_same_tag
            && prev.project_id != req.project_id
        {
            let prev_resolved_slug = resolve_registered_part_region(prev).map(|(r, _)| r.slug);
            let incoming_slug = curated.map(|c| c.slug);
            if prev_resolved_slug.is_some() && prev_resolved_slug != incoming_slug {
                let prev_region = prev_resolved_slug.unwrap_or("legacy region");
                let new_region = incoming_slug.unwrap_or(&req.project_id);
                return Err(json_err(
                    StatusCode::CONFLICT,
                    format!(
                        "Part tag p{part_tag} is currently occupied by unmigrated legacy project '{}' (resolved to '{prev_region}'). Re-export or delete '{}' first to migrate it to its dedicated part tag before exporting '{new_region}' into p{part_tag}.",
                        prev.project_id, prev.project_id
                    ),
                ));
            }
        }

        let slug = curated
            .map(|c| c.slug.to_string())
            .unwrap_or_else(|| normalize_atlas_slug(&req.project_id));
        let label = req
            .display_title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| curated.map(|c| c.name.to_string()))
            .or(proj_meta_name)
            .unwrap_or_else(|| req.project_id.clone());
        let continent = curated
            .map(|c| c.continent.to_string())
            .unwrap_or_else(|| {
                infer_continent_from_lat_lon(manifest.origin_lat, manifest.origin_lon).to_string()
            });

        let local_bounds = compute_local_tile_bounds(&manifest.tiles);
        let (pref_x, pref_z) = curated
            .map(|c| (c.preferred_sector_x, c.preferred_sector_z))
            .unwrap_or_else(|| preferred_anchor_for_lat_lon(manifest.origin_lat, manifest.origin_lon));

        // Exclude the project's own superseded record (e.g. legacy `0r` migrating to `00`) so it
        // never blocks slot allocation for its own migrated replacement (Pass-4 P2-06)!
        let game_parts_only: Vec<Atlas19PartRecord> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game && p.project_id != req.project_id)
            .cloned()
            .collect();
        let (off_x, off_z, padded_box) = allocate_atlas19_slot(
            &game_parts_only,
            Some(&part_tag),
            local_bounds,
            pref_x,
            pref_z,
        );

        let parts_dir = ensure_atlas19_subdir_safe(&ws, "parts")?;
        let archive_base = canonical_part_archive_base(&part_tag, &slug)
            .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid canonical part archive base"))?;
        let archive_name = canonical_part_archive_name(&part_tag, &slug, game)
            .ok_or_else(|| json_err(StatusCode::BAD_REQUEST, "Invalid canonical part archive name"))?;
        let live_scs = parts_dir.join(&archive_name);
        let live_meta = parts_dir.join(format!("{archive_name}.meta.json"));

        // P1-02: Stage export into isolated temp subdir so previous generation stays intact on failure!
        let part_stage_dir = parts_dir.join(format!(".stage_p{part_tag}_{}", random_hex_nonce()));
        std::fs::create_dir(&part_stage_dir)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

        type Atlas19ExportOutcome = Result<
            (Atlas19PartRecord, Option<Atlas19CoreRecord>, Vec<String>),
            (StatusCode, Json<PluginEvent>),
        >;
        let export_outcome: Atlas19ExportOutcome = (|| {
            emit_progress(
                &progress_tx,
                &req.project_id,
                "atlas19_export",
                1,
                3,
                &format!(
                    "Exporting 1:19 Global Atlas part p{part_tag} ({label}) at sector offset ({off_x:+},{off_z:+})..."
                ),
            );

            let ir_str = ir_root.to_string_lossy().to_string();
            let out_str = part_stage_dir.to_string_lossy().to_string();
            let ox_str = off_x.to_string();
            let oz_str = off_z.to_string();
            let budget_str = req.building_budget.map(|b| b.clamp(50, 10_000).to_string());
            let mut args: Vec<&str> = vec![
                "--ir",
                &ir_str,
                "--out",
                &out_str,
                "--name",
                &archive_base,
                "--atlas-world",
                DEFAULT_ATLAS_WORLD,
                "--part-tag",
                &part_tag,
                "--sector-offset-x",
                &ox_str,
                "--sector-offset-z",
                &oz_str,
                "--display-title",
                &label,
                "--dlc-mode",
                &req.dlc_mode,
                "--perf",
                &req.perf_tier,
                "--game",
                game,
            ];
            if let Some(ref b) = budget_str {
                args.push("--building-budget");
                args.push(b);
            }
            if req.allow_synthetic_catalog {
                args.push("--allow-synthetic-catalog");
            }

            let ev = run_plugin_command_structured(&plugin, "export", &args)
                .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("Atlas part export failed: {e}")))?;
            if ev.status != "ok" {
                return Err(json_err(StatusCode::BAD_REQUEST, ev.message));
            }

            let staged_scs = part_stage_dir.join(&archive_name);
            let staged_meta = part_stage_dir.join(format!("{archive_name}.meta.json"));
            let actual_sha = compute_file_sha256(&staged_scs)?;
            let archive_bytes = std::fs::metadata(&staged_scs).map_or(0, |m| m.len());
            let meta_text = std::fs::read_to_string(&staged_meta).map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Missing exported part receipt: {e}"),
                )
            })?;
            let meta_val: serde_json::Value = serde_json::from_str(&meta_text).map_err(|e| {
                json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Invalid exported part receipt JSON: {e}"),
                )
            })?;
            let meta_sha = meta_val.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
            if !meta_sha.eq_ignore_ascii_case(&actual_sha) {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Exported Atlas part SHA-256 mismatch against receipt",
                ));
            }

            let emitted_sectors: Vec<[i32; 2]> = meta_val
                .get("emitted_sectors")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if emitted_sectors.is_empty() {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Exported Atlas part emitted 0 map sectors",
                ));
            }

            let spawn_position: [f32; 3] = meta_val
                .get("spawn_position")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or([(off_x * 4000 + 2000) as f32, 12.0, (off_z * 4000 + 2000) as f32]);
            let spawn_rotation: [f32; 4] = meta_val
                .get("spawn_rotation")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());

            let gateway_token = meta_val
                .get("gateway_ferry_token")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !is_valid_gateway_ferry_token(&gateway_token, &part_tag) {
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!(
                        "Exported Atlas part receipt reported invalid gateway_ferry_token '{gateway_token}' for part p{part_tag}"
                    ),
                ));
            }
            let new_rec = Atlas19PartRecord {
                part_tag: part_tag.clone(),
                project_id: req.project_id.clone(),
                slug: slug.clone(),
                label: label.clone(),
                continent,
                catalog_slug: curated.map(|c| c.slug.to_string()),
                legacy_catalog_slug: persisted_legacy_slug.clone(),
                game_target: game.to_string(),
                archive_name: archive_name.clone(),
                archive_path: live_scs.to_string_lossy().to_string(),
                archive_sha256: actual_sha,
                archive_bytes,
                package_version: meta_val
                    .get("package_version")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                sector_offset_x: off_x,
                sector_offset_z: off_z,
                local_tile_bounds: local_bounds,
                padded_sector_box: padded_box,
                emitted_sectors,
                gateway_ferry_token: gateway_token,
                gateway_ferry_name: meta_val
                    .get("gateway_ferry_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                origin_lat: manifest.origin_lat,
                origin_lon: manifest.origin_lon,
                bounds_min_x: meta_val
                    .get("bounds_min_x")
                    .and_then(|v| v.as_f64())
                    .unwrap_or((padded_box[0] * 4000) as f64) as f32,
                bounds_max_x: meta_val
                    .get("bounds_max_x")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(((padded_box[1] + 1) * 4000) as f64) as f32,
                bounds_min_z: meta_val
                    .get("bounds_min_z")
                    .and_then(|v| v.as_f64())
                    .unwrap_or((padded_box[2] * 4000) as f64) as f32,
                bounds_max_z: meta_val
                    .get("bounds_max_z")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(((padded_box[3] + 1) * 4000) as f64) as f32,
                spawn_position,
                spawn_rotation,
                road_count: meta_val
                    .get("road_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32,
                building_count: meta_val
                    .get("building_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32,
                enabled: true,
                updated_at_unix: now_unix,
            };

            // Build candidate next registry before promoting anything: transactionally replace BOTH
            // any previous record at `part_tag` AND any superseded record for the same `project_id`
            // whose tag migrated (e.g. v0.15 Greenland `0r` -> `00`) (Pass-4 P2-06)!
            reg.parts.retain(|p| {
                !(p.game_target == game
                    && (p.part_tag.eq_ignore_ascii_case(&part_tag)
                        || p.project_id == req.project_id))
            });
            reg.parts.push(new_rec.clone());
            reg.parts.sort_by(|a, b| a.part_tag.cmp(&b.part_tag));

            let staged_core = if req.rebuild_core {
                emit_progress(
                    &progress_tx,
                    &req.project_id,
                    "atlas19_core",
                    2,
                    3,
                    "Rebuilding shared 1:19 Global Atlas Core (.mbd, 1024px DXT5 materials & cross-part ocean ferries)...",
                );
                stage_atlas19_core_sync(&ws, &plugin, &reg, game)?
            } else {
                // P1-05: Never leave a stale Core marked ready when parts changed without rebuilding Core!
                reg.cores.remove(game);
                None
            };

            let core_rec = staged_core.as_ref().map(|sc| sc.record.clone());
            if let Some(ref c) = core_rec {
                reg.cores.insert(game.to_string(), c.clone());
            }

            // Promote staged Part + staged Core atomically with explicit rollback reporting if anything fails!
            // Also validate retired Core directory chain BEFORE committing when rebuild_core == false (NEW-P1-01).
            let retired_core_to_delete = if !req.rebuild_core {
                resolve_safe_retired_core_path(&ws, game)?
            } else {
                None
            };
            let promoted_part =
                PromotedArchivePair::promote(&staged_scs, &staged_meta, live_scs.clone(), live_meta)?;
            let mut core_stage_dir_cleanup: Option<PathBuf> = None;
            let promoted_core = match staged_core {
                Some(sc) => {
                    core_stage_dir_cleanup = Some(sc.stage_dir.clone());
                    match PromotedArchivePair::promote(
                        &sc.staged_scs,
                        &sc.staged_meta,
                        sc.live_scs,
                        sc.live_meta,
                    ) {
                        Ok(p) => Some(p),
                        Err((st, Json(ev))) => {
                            let mut rb_errs = Vec::new();
                            if let Err(e) = promoted_part.rollback() {
                                rb_errs.extend(e);
                            }
                            let _ = std::fs::remove_dir_all(&sc.stage_dir);
                            return Err(json_err(st, format_with_rollback_errors(ev.message, &rb_errs)));
                        }
                    }
                }
                None => None,
            };

            if let Err(e) = save_atlas19_registry(&ws, &reg) {
                let mut rb_errs = Vec::new();
                if let Some(pc) = promoted_core
                    && let Err(re) = pc.rollback()
                {
                    rb_errs.extend(re);
                }
                if let Err(re) = promoted_part.rollback() {
                    rb_errs.extend(re);
                }
                if let Some(ref d) = core_stage_dir_cleanup {
                    let _ = std::fs::remove_dir_all(d);
                }
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format_with_rollback_errors(format!("Failed to save Atlas registry: {e}"), &rb_errs),
                ));
            }

            // Commit succeeded! Now clean up backups, staging dirs, and retired old-filename archives.
            let mut cleanup_warnings = Vec::new();
            promoted_part.commit_cleanup(&mut cleanup_warnings);
            if let Some(pc) = promoted_core {
                pc.commit_cleanup(&mut cleanup_warnings);
            }
            if let Some(ref d) = core_stage_dir_cleanup
                && let Err(e) = std::fs::remove_dir_all(d)
            {
                cleanup_warnings.push(format!("Could not remove Core staging dir: {e}"));
            }
            if let Some(prev) = previous_same_tag
                && prev.archive_name != new_rec.archive_name
                && let Ok((old_canon, _, _)) =
                    resolve_expected_atlas19_part_archive(&ws, &prev, game)
            {
                delete_retired_archive_pair(&old_canon, &mut cleanup_warnings);
            }
            if let Some(prev_proj) = existing_same
                && !prev_proj.part_tag.eq_ignore_ascii_case(&part_tag)
                && prev_proj.archive_name != new_rec.archive_name
                && let Ok((old_canon, _, _)) =
                    resolve_expected_atlas19_part_archive(&ws, &prev_proj, game)
            {
                delete_retired_archive_pair(&old_canon, &mut cleanup_warnings);
            }
            if let Some(ref stale_core) = retired_core_to_delete {
                delete_retired_archive_pair(stale_core, &mut cleanup_warnings);
            }

            emit_progress(
                &progress_tx,
                &req.project_id,
                "atlas19_done",
                3,
                3,
                &format!(
                    "Added 1:19 Global Atlas part p{part_tag} ({label}, {} sectors, port {})",
                    new_rec.emitted_sectors.len(),
                    new_rec.gateway_ferry_token
                ),
            );
            Ok((new_rec, core_rec, cleanup_warnings))
        })();

        let _ = std::fs::remove_dir_all(&part_stage_dir);
        let (new_rec, core_rec, cleanup_warnings) = export_outcome?;
        Ok::<
            (
                Atlas19PartRecord,
                Option<Atlas19CoreRecord>,
                Option<String>,
                Vec<String>,
            ),
            (StatusCode, Json<PluginEvent>),
        >((new_rec, core_rec, coverage_warning, cleanup_warnings))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas export panicked"))??;

    let mut msg = format!(
        "Exported 1:19 Global Atlas part p{} ({}, {} sectors, port '{}'){}",
        part_rec.part_tag,
        part_rec.label,
        part_rec.emitted_sectors.len(),
        part_rec.gateway_ferry_token,
        if core_rec.is_some() {
            " & updated shared Core"
        } else {
            " (Core invalidated — rebuild Core before installing)"
        }
    );
    if let Some(ref cw) = coverage_warning {
        msg.push_str(&format!(" — Warning: {cw}"));
    }
    if !cleanup_warnings.is_empty() {
        msg.push_str(&format!(
            " (cleanup warning: {})",
            cleanup_warnings.join("; ")
        ));
    }

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: msg,
        data: Some(serde_json::json!({
            "part": part_rec,
            "core": core_rec,
            "coverage_warning": coverage_warning,
            "cleanup_warnings": cleanup_warnings,
        })),
    }))
}

async fn atlas19_toggle_part(
    State(state): State<AppState>,
    Json(req): Json<Atlas19TogglePartRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_valid_part_tag(&req.part_tag) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid part tag"));
    }
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let ws = state.workspace_root.clone();
    let tag_for_msg = req.part_tag.clone();
    let enabled_for_msg = req.enabled;

    let (label, core_rec, cleanup_warnings) =
        tokio::task::spawn_blocking(move || {
            let _atlas_write = Atlas19WriteGuard::try_acquire(&ws)?;
            let mut reg = load_atlas19_registry_err(&ws)?;
            let part = reg
                .parts
                .iter_mut()
                .find(|p| p.game_target == game && p.part_tag.eq_ignore_ascii_case(&req.part_tag))
                .ok_or_else(|| {
                    json_err(
                        StatusCode::NOT_FOUND,
                        format!("Atlas part p{} not found for {}", req.part_tag, game),
                    )
                })?;
            part.enabled = req.enabled;
            let label = part.label.clone();

            let staged_core = stage_atlas19_core_sync(&ws, &plugin, &reg, game)?;
            let retired_core_to_delete = if staged_core.is_none() {
                resolve_safe_retired_core_path(&ws, game)?
            } else {
                None
            };
            let core_rec = staged_core.as_ref().map(|sc| sc.record.clone());
            match &core_rec {
                Some(c) => {
                    reg.cores.insert(game.to_string(), c.clone());
                }
                None => {
                    reg.cores.remove(game);
                }
            }

            let mut core_stage_dir: Option<PathBuf> = None;
            let promoted_core = match staged_core {
                Some(sc) => {
                    core_stage_dir = Some(sc.stage_dir.clone());
                    match PromotedArchivePair::promote(
                        &sc.staged_scs,
                        &sc.staged_meta,
                        sc.live_scs,
                        sc.live_meta,
                    ) {
                        Ok(p) => Some(p),
                        Err(e) => {
                            let _ = std::fs::remove_dir_all(&sc.stage_dir);
                            return Err(e);
                        }
                    }
                }
                None => None,
            };

            if let Err(e) = save_atlas19_registry(&ws, &reg) {
                let mut rb_errs = Vec::new();
                if let Some(pc) = promoted_core
                    && let Err(re) = pc.rollback()
                {
                    rb_errs.extend(re);
                }
                if let Some(ref d) = core_stage_dir {
                    let _ = std::fs::remove_dir_all(d);
                }
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format_with_rollback_errors(
                        format!("Failed to save Atlas registry: {e}"),
                        &rb_errs,
                    ),
                ));
            }

            let mut cleanup_warnings = Vec::new();
            if let Some(pc) = promoted_core {
                pc.commit_cleanup(&mut cleanup_warnings);
            } else if let Some(ref retired_core) = retired_core_to_delete {
                delete_retired_archive_pair(retired_core, &mut cleanup_warnings);
            }
            if let Some(ref d) = core_stage_dir {
                let _ = std::fs::remove_dir_all(d);
            }

            Ok::<(String, Option<Atlas19CoreRecord>, Vec<String>), (StatusCode, Json<PluginEvent>)>(
                (label, core_rec, cleanup_warnings),
            )
        })
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas toggle panicked"))??;

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!(
            "{} 1:19 Global Atlas part p{} ({}) & updated Core{}",
            if enabled_for_msg {
                "Enabled"
            } else {
                "Disabled"
            },
            tag_for_msg,
            label,
            if cleanup_warnings.is_empty() {
                String::new()
            } else {
                format!(" (cleanup warning: {})", cleanup_warnings.join("; "))
            }
        ),
        data: Some(serde_json::json!({
            "core": core_rec,
            "cleanup_warnings": cleanup_warnings,
        })),
    }))
}

async fn atlas19_remove_part(
    State(state): State<AppState>,
    Json(req): Json<Atlas19RemovePartRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    if !is_valid_part_tag(&req.part_tag) {
        return Err(json_err(StatusCode::BAD_REQUEST, "Invalid part tag"));
    }
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let ws = state.workspace_root.clone();
    let tag_for_msg = req.part_tag.clone();

    let (removed_label, core_rec, cleanup_warnings) = tokio::task::spawn_blocking(move || {
        let _atlas_write = Atlas19WriteGuard::try_acquire(&ws)?;
        let mut reg = load_atlas19_registry_err(&ws)?;
        let idx = reg
            .parts
            .iter()
            .position(|p| p.game_target == game && p.part_tag.eq_ignore_ascii_case(&req.part_tag))
            .ok_or_else(|| {
                json_err(
                    StatusCode::NOT_FOUND,
                    format!("Atlas part p{} not found for {}", req.part_tag, game),
                )
            })?;

        // P1-01 & P1-02: Validate the exact expected part archive path BEFORE touching disk,
        // and NEVER delete the existing archive until replacement Core & registry are committed!
        let removed_preview = reg.parts[idx].clone();
        let (_, expected_part_name) = validated_part_archive_base_and_name(&removed_preview, game)?;
        let parts_dir = ensure_atlas19_subdir_safe(&ws, "parts")?;
        let expected_part_path = parts_dir.join(&expected_part_name);
        let retired_part_to_delete = if expected_part_path.symlink_metadata().is_ok() {
            let (canon, _, _) = resolve_expected_atlas19_part_archive(&ws, &removed_preview, game)?;
            Some(canon)
        } else {
            None
        };

        let removed = reg.parts.remove(idx);

        // Stage replacement Core BEFORE committing anything; if this fails, prior part + Core + registry remain 100% intact!
        let staged_core = stage_atlas19_core_sync(&ws, &plugin, &reg, game)?;
        let retired_core_to_delete = if staged_core.is_none() {
            resolve_safe_retired_core_path(&ws, game)?
        } else {
            None
        };
        let core_rec = staged_core.as_ref().map(|sc| sc.record.clone());
        match &core_rec {
            Some(c) => {
                reg.cores.insert(game.to_string(), c.clone());
            }
            None => {
                reg.cores.remove(game);
            }
        }

        let mut core_stage_dir: Option<PathBuf> = None;
        let promoted_core = match staged_core {
            Some(sc) => {
                core_stage_dir = Some(sc.stage_dir.clone());
                match PromotedArchivePair::promote(
                    &sc.staged_scs,
                    &sc.staged_meta,
                    sc.live_scs,
                    sc.live_meta,
                ) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        let _ = std::fs::remove_dir_all(&sc.stage_dir);
                        return Err(e);
                    }
                }
            }
            None => None,
        };

        if let Err(e) = save_atlas19_registry(&ws, &reg) {
            let mut rb_errs = Vec::new();
            if let Some(pc) = promoted_core
                && let Err(re) = pc.rollback()
            {
                rb_errs.extend(re);
            }
            if let Some(ref d) = core_stage_dir {
                let _ = std::fs::remove_dir_all(d);
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format_with_rollback_errors(
                    format!("Failed to save Atlas registry: {e}"),
                    &rb_errs,
                ),
            ));
        }

        // Commit succeeded! Now delete retired part archive (and retired Core if 0 parts remain), reporting any cleanup errors!
        let mut cleanup_warnings = Vec::new();
        if let Some(pc) = promoted_core {
            pc.commit_cleanup(&mut cleanup_warnings);
        } else if let Some(ref retired_core) = retired_core_to_delete {
            delete_retired_archive_pair(retired_core, &mut cleanup_warnings);
        }
        if let Some(ref d) = core_stage_dir {
            let _ = std::fs::remove_dir_all(d);
        }
        if let Some(ref retired_part) = retired_part_to_delete {
            delete_retired_archive_pair(retired_part, &mut cleanup_warnings);
        }

        Ok::<(String, Option<Atlas19CoreRecord>, Vec<String>), (StatusCode, Json<PluginEvent>)>((
            removed.label,
            core_rec,
            cleanup_warnings,
        ))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas remove panicked"))??;

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: format!(
            "Removed 1:19 Global Atlas part p{} ({}) & updated Core{}",
            tag_for_msg,
            removed_label,
            if cleanup_warnings.is_empty() {
                String::new()
            } else {
                format!(" (cleanup warning: {})", cleanup_warnings.join("; "))
            }
        ),
        data: Some(serde_json::json!({
            "core": core_rec,
            "cleanup_warnings": cleanup_warnings,
        })),
    }))
}

async fn atlas19_rebuild_core(
    State(state): State<AppState>,
    Json(req): Json<Atlas19GameActionRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let ws = state.workspace_root.clone();

    let (core_rec, cleanup_warnings) = tokio::task::spawn_blocking(move || {
        let _atlas_write = Atlas19WriteGuard::try_acquire(&ws)?;
        let mut reg = load_atlas19_registry_err(&ws)?;
        let staged_core = stage_atlas19_core_sync(&ws, &plugin, &reg, game)?;
        let retired_core_to_delete = if staged_core.is_none() {
            resolve_safe_retired_core_path(&ws, game)?
        } else {
            None
        };
        let core_rec = staged_core.as_ref().map(|sc| sc.record.clone());
        match &core_rec {
            Some(c) => {
                reg.cores.insert(game.to_string(), c.clone());
            }
            None => {
                reg.cores.remove(game);
            }
        }

        let mut core_stage_dir: Option<PathBuf> = None;
        let promoted_core = match staged_core {
            Some(sc) => {
                core_stage_dir = Some(sc.stage_dir.clone());
                match PromotedArchivePair::promote(
                    &sc.staged_scs,
                    &sc.staged_meta,
                    sc.live_scs,
                    sc.live_meta,
                ) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        let _ = std::fs::remove_dir_all(&sc.stage_dir);
                        return Err(e);
                    }
                }
            }
            None => None,
        };

        if let Err(e) = save_atlas19_registry(&ws, &reg) {
            let mut rb_errs = Vec::new();
            if let Some(pc) = promoted_core
                && let Err(re) = pc.rollback()
            {
                rb_errs.extend(re);
            }
            if let Some(ref d) = core_stage_dir {
                let _ = std::fs::remove_dir_all(d);
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format_with_rollback_errors(
                    format!("Failed to save Atlas registry: {e}"),
                    &rb_errs,
                ),
            ));
        }

        let mut cleanup_warnings = Vec::new();
        if let Some(pc) = promoted_core {
            pc.commit_cleanup(&mut cleanup_warnings);
        } else if let Some(ref retired_core) = retired_core_to_delete {
            delete_retired_archive_pair(retired_core, &mut cleanup_warnings);
        }
        if let Some(ref d) = core_stage_dir {
            let _ = std::fs::remove_dir_all(d);
        }

        Ok::<(Option<Atlas19CoreRecord>, Vec<String>), (StatusCode, Json<PluginEvent>)>((
            core_rec,
            cleanup_warnings,
        ))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas core panicked"))??;

    let msg = match &core_rec {
        Some(c) => format!(
            "Rebuilt {} Core ({} active parts, {} cross-part ocean ferry links)",
            c.archive_name, c.part_count, c.ferry_connection_count
        ),
        None => "Cleared Core archive (0 active parts selected)".to_string(),
    };
    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: msg,
        data: Some(serde_json::json!({
            "core": core_rec,
            "cleanup_warnings": cleanup_warnings,
        })),
    }))
}

async fn atlas19_verify_combo(
    State(state): State<AppState>,
    Json(req): Json<Atlas19GameActionRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let ws = state.workspace_root.clone();

    let ev = tokio::task::spawn_blocking(move || {
        let _atlas_read = Atlas19ReadGuard::try_acquire(&ws)?;
        let reg = load_atlas19_registry_err(&ws)?;
        let active_parts: Vec<&Atlas19PartRecord> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game && p.enabled)
            .collect();
        if active_parts.is_empty() {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Enable at least one 1:19 Global Atlas part before verifying the combo",
            ));
        }
        let core = reg.cores.get(game).ok_or_else(|| {
            json_err(
                StatusCode::CONFLICT,
                "No 1:19 Global Atlas Core archive built yet. Rebuild Core before verifying.",
            )
        })?;
        if !is_core_fresh_for_parts(core, &active_parts, game) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Global Atlas Core is stale for the current active parts; rebuild Core before verifying.",
            ));
        }

        // NEW-P1-04: Bind static combo verification to exact registry SHA-256 checksums!
        let (core_canon, _, _) = resolve_expected_atlas19_core_archive(&ws, core, game)?;
        let core_sha = compute_file_sha256(&core_canon)?;
        if !core_sha.eq_ignore_ascii_case(&core.archive_sha256) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Atlas Core SHA-256 mismatch against registry; rebuild Core before verifying",
            ));
        }
        let mut part_paths = Vec::with_capacity(active_parts.len());
        for p in &active_parts {
            let (p_canon, _, _) = resolve_expected_atlas19_part_archive(&ws, p, game)?;
            let p_sha = compute_file_sha256(&p_canon)?;
            if !p_sha.eq_ignore_ascii_case(&p.archive_sha256) {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    format!(
                        "1:19 Atlas Part p{} ({}) SHA-256 mismatch against registry; re-export before verifying",
                        p.part_tag, p.label
                    ),
                ));
            }
            part_paths.push(p_canon.to_string_lossy().to_string());
        }
        let parts_tf = write_parts_json_tempfile(&part_paths)?;
        let core_str = core_canon.to_string_lossy().to_string();
        let parts_file_str = parts_tf.to_string_lossy().to_string();

        run_plugin_command_structured(
            &plugin,
            "verify-combo",
            &[
                "--core",
                &core_str,
                "--parts-file",
                &parts_file_str,
                "--map",
                DEFAULT_ATLAS_WORLD,
                "--game",
                game,
            ],
        )
        .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Combo verify panicked"))??;

    Ok(Json(ev))
}

/// Safely refreshes ONLY the `active_mods` lines + `save_time` inside an existing plaintext
/// WorldForge-owned `profile.sii`, preserving every career field (experience, stats, company,
/// saves) and encoding every mod entry cleanly via `encode_sii_string`. Returns `None` if the
/// file is binary-encoded by ETS2 (never corrupts binary saves!).
fn refresh_plaintext_profile_active_mods(
    raw: &str,
    mod_entries: &[String],
    now_unix: u64,
) -> Option<String> {
    if !raw.trim_start().starts_with("SiiNunit") || !raw.contains("user_profile") {
        return None;
    }
    let mut out = Vec::new();
    let mut inserted_mods = false;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("active_mods:") {
            out.push(format!(" active_mods: {}", mod_entries.len()));
            for (idx, entry) in mod_entries.iter().enumerate() {
                let encoded = encode_sii_string(entry);
                out.push(format!(" active_mods[{idx}]: \"{encoded}\""));
            }
            inserted_mods = true;
            continue;
        }
        if trimmed.starts_with("active_mods[") {
            continue;
        }
        if trimmed.starts_with("save_time:") {
            out.push(format!(" save_time: {now_unix}"));
            continue;
        }
        out.push(line.to_string());
    }
    if !inserted_mods {
        return None;
    }
    Some(out.join("\n") + "\n")
}

/// Whole-combo staged archive unit for atomic multi-mod installation with unified rollback (NEW-P1-05).
struct StagedComboDestArchive {
    dst_scs: PathBuf,
    staged_scs: PathBuf,
    backup_scs: Option<PathBuf>,
    promoted: bool,
}

fn stage_combo_archive_in_mod_dir(
    src_scs: &std::path::Path,
    expected_sha: &str,
    mod_dir: &std::path::Path,
    id: &str,
    game: &str,
    nonce: &str,
) -> Result<StagedComboDestArchive, (StatusCode, Json<PluginEvent>)> {
    if !is_safe_segment(id) || (game != "ets2" && game != "ats") {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            format!("Invalid destination archive identifier '{id}' for game '{game}'"),
        ));
    }
    let file_name = format!("{id}_{game}.scs");
    let mut name_comps = std::path::Path::new(&file_name).components();
    match (name_comps.next(), name_comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => {}
        _ => {
            return Err(json_err(
                StatusCode::BAD_REQUEST,
                format!("Destination archive name '{file_name}' must be a single normal filename"),
            ));
        }
    }
    let dst_scs = mod_dir.join(&file_name);
    if dst_scs.parent() != Some(mod_dir) {
        return Err(json_err(
            StatusCode::BAD_REQUEST,
            "Destination archive path escaped mod directory",
        ));
    }
    if dst_scs.symlink_metadata().is_ok() {
        ensure_not_symlink_or_reparse_strict(&dst_scs, false)?;
    }
    let staged_scs = mod_dir.join(format!("{file_name}.{nonce}.tmp"));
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
    if !staged_sha.eq_ignore_ascii_case(expected_sha) {
        let _ = std::fs::remove_file(&staged_scs);
        return Err(json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Staged archive '{file_name}' checksum mismatch after copy; destination left untouched."
            ),
        ));
    }
    Ok(StagedComboDestArchive {
        dst_scs,
        staged_scs,
        backup_scs: None,
        promoted: false,
    })
}

fn rollback_combo_dest_archives(items: &mut [StagedComboDestArchive]) -> Vec<String> {
    let mut rb_errs = Vec::new();
    for item in items.iter_mut().rev() {
        if item.staged_scs.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&item.staged_scs);
        }
        if item.promoted {
            if let Some(ref bak) = item.backup_scs {
                if let Err(e) = std::fs::rename(bak, &item.dst_scs) {
                    rb_errs.push(format!(
                        "Could not restore '{}' from preserved backup '{}': {e}",
                        item.dst_scs.display(),
                        bak.display()
                    ));
                } else {
                    item.backup_scs = None;
                }
            } else if item.dst_scs.symlink_metadata().is_ok()
                && let Err(e) = std::fs::remove_file(&item.dst_scs)
            {
                rb_errs.push(format!(
                    "Could not remove newly installed archive '{}': {e}",
                    item.dst_scs.display()
                ));
            }
            item.promoted = false;
        } else if let Some(ref bak) = item.backup_scs
            && bak.symlink_metadata().is_ok()
        {
            let _ = std::fs::remove_file(bak);
            item.backup_scs = None;
        }
    }
    rb_errs
}

/// Transactional career profile creation/refresh helper (P3-P1-01).
/// Every `?` returns cleanly to the caller so `atlas19_install_ets2` can roll back all promoted
/// archives atomically if ANY step fails, and previous `profile.bak.sii` state is strictly
/// preserved/restored (or removed if none existed previously) with explicit rollback error propagation.
#[allow(clippy::too_many_arguments)]
fn commit_atlas19_profile_sync_inner(
    profiles_dir: &std::path::Path,
    profile_dir: &std::path::Path,
    profile_name: &str,
    hex_dir: &str,
    map_module: &str,
    game: &str,
    profile_exists: bool,
    existing_profile_raw: Option<&str>,
    mod_entries: &[String],
    part_tags: &[String],
    now_unix: u64,
    fail_stage: Option<&str>,
) -> Result<String, (StatusCode, Json<PluginEvent>)> {
    if profile_exists {
        let psii_path = profile_dir.join("profile.sii");
        let bak_path = profile_dir.join("profile.bak.sii");
        if let Some(raw) = existing_profile_raw
            && let Some(updated) = refresh_plaintext_profile_active_mods(raw, mod_entries, now_unix)
        {
            let nonce = random_hex_nonce();
            let tmp_bak = profile_dir.join(format!("profile.bak.{nonce}.tmp"));
            let tmp_cur = profile_dir.join(format!("profile.{nonce}.tmp"));
            let had_existing_bak = bak_path.symlink_metadata().is_ok();
            let prev_bak_snapshot = if had_existing_bak {
                let snap = profile_dir.join(format!("profile.prevbak.{nonce}.tmp"));
                std::fs::copy(&bak_path, &snap).map_err(|e| {
                    json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to snapshot existing profile.bak.sii: {e}"),
                    )
                })?;
                Some(snap)
            } else {
                None
            };

            let bak_write_res = if fail_stage == Some("backup_create") {
                Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Injected failure during existing-profile backup creation",
                ))
            } else {
                write_file_exclusive(&tmp_bak, raw.as_bytes())
            };
            if let Err(err) = bak_write_res {
                if let Some(ref s) = prev_bak_snapshot {
                    let _ = std::fs::remove_file(s);
                }
                return Err(err);
            }
            if let Err(e) = std::fs::rename(&tmp_bak, &bak_path) {
                let _ = std::fs::remove_file(&tmp_bak);
                if let Some(ref s) = prev_bak_snapshot {
                    let _ = std::fs::remove_file(s);
                }
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to rotate previous profile backup: {e}"),
                ));
            }

            let cur_res = write_file_exclusive(&tmp_cur, updated.as_bytes()).and_then(|_| {
                if fail_stage == Some("profile_replace") {
                    let _ = std::fs::remove_file(&tmp_cur);
                    Err(json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Injected failure during final profile.sii replacement",
                    ))
                } else {
                    std::fs::rename(&tmp_cur, &psii_path).map_err(|err| {
                        let _ = std::fs::remove_file(&tmp_cur);
                        json_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("Failed to replace profile.sii: {err}"),
                        )
                    })
                }
            });
            if let Err((st, Json(ev))) = cur_res {
                let mut bak_rb_errs = Vec::new();
                if let Some(ref snap) = prev_bak_snapshot {
                    if let Err(re) = std::fs::rename(snap, &bak_path) {
                        bak_rb_errs.push(format!(
                            "Could not restore previous profile.bak.sii from '{}': {re}",
                            snap.display()
                        ));
                    }
                } else if bak_path.symlink_metadata().is_ok()
                    && let Err(re) = std::fs::remove_file(&bak_path)
                {
                    bak_rb_errs.push(format!(
                        "Could not remove newly created profile.bak.sii: {re}"
                    ));
                }
                return Err(json_err(
                    st,
                    format_with_rollback_errors(ev.message, &bak_rb_errs),
                ));
            }
            if let Some(ref snap) = prev_bak_snapshot {
                let _ = std::fs::remove_file(snap);
            }
            return Ok("updated_active_mods".to_string());
        }
        return Ok("preserved_binary_career".to_string());
    }

    std::fs::create_dir_all(profiles_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
    ensure_not_symlink_or_reparse_strict(profiles_dir, true)?;
    let stage_dir = profiles_dir.join(format!(".wf_stage_{hex_dir}_{}", random_hex_nonce()));
    std::fs::create_dir(&stage_dir)
        .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;

    let stage_res: Result<(), (StatusCode, Json<PluginEvent>)> = (|| {
        std::fs::create_dir(stage_dir.join("save"))
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        let brand = default_career_desktop_brand(game);
        let mut mod_lines = format!(" active_mods: {}\n", mod_entries.len());
        for (i, entry) in mod_entries.iter().enumerate() {
            let encoded = encode_sii_string(entry);
            mod_lines.push_str(&format!(" active_mods[{i}]: \"{encoded}\"\n"));
        }
        let enc_profile_name = encode_sii_string(profile_name);
        let profile_sii = format!(
            "SiiNunit\n{{\nuser_profile : _nameless.wf.earth19 {{\n face: 0\n brand: {brand}\n map_path: \"{map_module}\"\n logo: logo_0\n company_name: \"WorldForge Global Logistics\"\n male: true\n cached_experience: 0\n cached_distance: 0\n user_data: 0\n{mod_lines} customization: 0\n cached_stats: 0\n cached_discovery: 0\n version: 4\n online_user_name: \"\"\n online_password: \"\"\n profile_name: \"{enc_profile_name}\"\n creation_time: {now_unix}\n save_time: {now_unix}\n}}\n}}\n"
        );
        let marker_json = serde_json::json!({
            "managed_by": "WorldForge",
            "version": "0.18.0",
            "atlas_world": DEFAULT_ATLAS_WORLD,
            "game": game,
            "profile_name": profile_name,
            "map_path": map_module,
            "part_tags": part_tags,
        })
        .to_string();
        write_file_exclusive(&stage_dir.join("profile.sii"), profile_sii.as_bytes())?;
        write_file_exclusive(&stage_dir.join("profile.bak.sii"), profile_sii.as_bytes())?;
        write_file_exclusive(
            &stage_dir.join(".worldforge_profile.json"),
            marker_json.as_bytes(),
        )?;
        std::fs::rename(&stage_dir, profile_dir).map_err(|e| {
            json_err(
                StatusCode::CONFLICT,
                format!("Failed to finalize career profile '{profile_name}': {e}"),
            )
        })?;
        Ok(())
    })();
    if let Err(err) = stage_res {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(err);
    }
    Ok("created".to_string())
}

/// Production multi-archive promotion + profile commit + unified rollback coordinator (Steps 3–6).
#[allow(clippy::too_many_arguments)]
fn promote_and_commit_atlas19_install_sync(
    staged_items: &mut [StagedComboDestArchive],
    batch_nonce: &str,
    create_profile: bool,
    profiles_dir: &std::path::Path,
    profile_dir: &std::path::Path,
    profile_name: &str,
    hex_dir: &str,
    map_module: &str,
    game: &str,
    profile_exists: bool,
    existing_profile_raw: Option<&str>,
    mod_entries: &[String],
    part_tags: &[String],
    now_unix: u64,
    fail_stage: Option<&str>,
) -> Result<(String, Vec<String>), (StatusCode, Json<PluginEvent>)> {
    // NEW-P1-05 Step 3: Back up ALL pre-existing live destination archives BEFORE renaming ANY file!
    for idx in 0..staged_items.len() {
        if staged_items[idx].dst_scs.symlink_metadata().is_ok() {
            let dst_display = staged_items[idx].dst_scs.display().to_string();
            let bak = PathBuf::from(format!("{dst_display}.{batch_nonce}.bak"));
            if let Err(e) = std::fs::copy(&staged_items[idx].dst_scs, &bak) {
                let _ = rollback_combo_dest_archives(staged_items);
                return Err(json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to back up existing destination mod '{dst_display}': {e}"),
                ));
            }
            staged_items[idx].backup_scs = Some(bak);
        }
    }

    // NEW-P1-05 Step 4: Promote ALL staged archives atomically; on ANY failure, roll back the ENTIRE combo!
    for idx in 0..staged_items.len() {
        if let Err(e) = std::fs::rename(&staged_items[idx].staged_scs, &staged_items[idx].dst_scs) {
            let failed_name = staged_items[idx].dst_scs.display().to_string();
            let rb_errs = rollback_combo_dest_archives(staged_items);
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format_with_rollback_errors(
                    format!("Failed to promote installed mod '{failed_name}': {e}"),
                    &rb_errs,
                ),
            ));
        }
        staged_items[idx].promoted = true;
    }

    // NEW-P1-05 & P3-P1-01 Step 5: Commit career profile via isolated transactional helper so EVERY
    // `?` / I/O failure routes cleanly through unified multi-archive rollback (zero early-return leaks!).
    let mut profile_status = "skipped".to_string();
    if create_profile {
        match commit_atlas19_profile_sync_inner(
            profiles_dir,
            profile_dir,
            profile_name,
            hex_dir,
            map_module,
            game,
            profile_exists,
            existing_profile_raw,
            mod_entries,
            part_tags,
            now_unix,
            fail_stage,
        ) {
            Ok(st) => profile_status = st,
            Err((st_code, Json(ev))) => {
                let rb_errs = rollback_combo_dest_archives(staged_items);
                return Err(json_err(
                    st_code,
                    format_with_rollback_errors(ev.message, &rb_errs),
                ));
            }
        }
    }

    // NEW-P1-05 Step 6: Commit succeeded! Now delete all retained `.bak` files cleanly.
    let mut cleanup_warnings = Vec::new();
    for item in staged_items.iter() {
        if let Some(ref bak) = item.backup_scs
            && bak.symlink_metadata().is_ok()
            && let Err(e) = std::fs::remove_file(bak)
        {
            cleanup_warnings.push(format!(
                "Could not remove destination backup '{}': {e}",
                bak.display()
            ));
        }
    }

    Ok((profile_status, cleanup_warnings))
}

async fn atlas19_install_ets2(
    State(state): State<AppState>,
    Json(req): Json<Atlas19GameActionRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let game = parse_game_target(&req.game_target)?;
    let ws = state.workspace_root.clone();
    let docs_override = state.documents_dir_override.clone();

    let (installed_count, profile_name, profile_status, cleanup_warnings) = tokio::task::spawn_blocking(move || {
        // Strict lock order: Atlas19Lease -> DESTINATION_MOD_LOCK -> DestinationInstallOsLock
        let _atlas_read = Atlas19ReadGuard::try_acquire(&ws)?;
        let reg = load_atlas19_registry_err(&ws)?;
        let active_parts: Vec<Atlas19PartRecord> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game && p.enabled)
            .cloned()
            .collect();
        if active_parts.is_empty() {
            return Err(json_err(
                StatusCode::CONFLICT,
                "No enabled 1:19 Global Atlas parts to install",
            ));
        }
        let active_refs: Vec<&Atlas19PartRecord> = active_parts.iter().collect();
        let core = reg.cores.get(game).cloned().ok_or_else(|| {
            json_err(
                StatusCode::CONFLICT,
                "No 1:19 Global Atlas Core archive built yet. Rebuild Core before installing.",
            )
        })?;
        if !is_core_fresh_for_parts(&core, &active_refs, game) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Global Atlas Core is stale for the current active parts; rebuild Core before installing.",
            ));
        }

        // Verify exact canonical paths + SHA-256 of Core + EVERY active Part BEFORE touching Documents!
        let (core_src, core_base, _) = resolve_expected_atlas19_core_archive(&ws, &core, game)?;
        let core_sha = compute_file_sha256(&core_src)?;
        if !core_sha.eq_ignore_ascii_case(&core.archive_sha256) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Atlas Core SHA-256 mismatch; rebuild Core before installing",
            ));
        }
        let mut verified_parts = Vec::with_capacity(active_parts.len());
        for p in &active_parts {
            let (p_src, p_base, _) = resolve_expected_atlas19_part_archive(&ws, p, game)?;
            let p_sha = compute_file_sha256(&p_src)?;
            if !p_sha.eq_ignore_ascii_case(&p.archive_sha256) {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    format!(
                        "1:19 Atlas Part p{} ({}) SHA-256 mismatch; re-export before installing",
                        p.part_tag, p.label
                    ),
                ));
            }
            verified_parts.push((p.clone(), p_src, p_base, p_sha));
        }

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
        let _dest_os_lock = DestinationInstallOsLock::try_acquire(&docs, &game_home)?;
        let mod_dir = game_home.join("mod");
        let profiles_dir = game_home.join("profiles");

        ensure_dir_chain_no_reparse(&docs, &mod_dir)?;
        if req.create_profile {
            ensure_dir_chain_no_reparse(&docs, &profiles_dir)?;
        }

        let profile_name = if game == "ats" {
            "WF_earth19_ats".to_string()
        } else {
            "WF_earth19_atlas".to_string()
        };
        let hex_dir = hex::encode_upper(profile_name.as_bytes());
        let profile_dir = profiles_dir.join(&hex_dir);
        let map_module = format!("/map/{DEFAULT_ATLAS_WORLD}.mbd");

        // NEW-P1-05 Step 1: Preflight profile ownership & symlink checks BEFORE modifying ANY archive in mod/!
        let mut profile_exists = false;
        let mut existing_profile_raw: Option<String> = None;
        if req.create_profile {
            profile_exists = match std::fs::symlink_metadata(&profile_dir) {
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
                            "Profile '{profile_name}' already exists without a WorldForge ownership marker; refusing to touch mod/ or profiles/."
                        ),
                    )
                })?;
                let marker_val: serde_json::Value = std::fs::read_to_string(&marker_path)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let owned = marker_val.get("managed_by").and_then(|v| v.as_str())
                    == Some("WorldForge")
                    && marker_val.get("atlas_world").and_then(|v| v.as_str())
                        == Some(DEFAULT_ATLAS_WORLD)
                    && marker_val.get("game").and_then(|v| v.as_str()) == Some(game);
                if !owned {
                    return Err(json_err(
                        StatusCode::CONFLICT,
                        format!(
                            "Profile '{profile_name}' is owned by another project; refusing to touch mod/ or profiles/."
                        ),
                    ));
                }
                let psii_path = profile_dir.join("profile.sii");
                let bak_path = profile_dir.join("profile.bak.sii");
                ensure_not_symlink_or_reparse_strict(&psii_path, false)?;
                if bak_path.symlink_metadata().is_ok() {
                    ensure_not_symlink_or_reparse_strict(&bak_path, false)?;
                }
                // P3-P1-01: Propagate I/O errors reading profile.sii (never misclassify read errors as binary saves!)
                let psii_bytes = std::fs::read(&psii_path).map_err(|e| {
                    json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to read existing profile '{}': {e}", psii_path.display()),
                    )
                })?;
                existing_profile_raw = String::from_utf8(psii_bytes).ok();
            }
        }

        // Prepare mod_dir safely
        std::fs::create_dir_all(&mod_dir)
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        ensure_not_symlink_or_reparse_strict(&mod_dir, true)?;

        // NEW-P1-05 Step 2: Stage ALL archives (Core + every active Part) into mod/*.tmp and verify EVERY SHA-256!
        let batch_nonce = random_hex_nonce();
        let mut staged_items: Vec<StagedComboDestArchive> = Vec::with_capacity(1 + verified_parts.len());
        let mut mod_entries = Vec::with_capacity(1 + verified_parts.len());

        let stage_all_res: Result<(), (StatusCode, Json<PluginEvent>)> = (|| {
            staged_items.push(stage_combo_archive_in_mod_dir(
                &core_src,
                &core_sha,
                &mod_dir,
                &core_base,
                game,
                &batch_nonce,
            )?);
            mod_entries.push(format!(
                "{core_base}_{game}|WorldForge 1:19 Global Atlas Core ({})",
                game.to_uppercase()
            ));
            for (p, p_src, p_base, p_sha) in &verified_parts {
                staged_items.push(stage_combo_archive_in_mod_dir(
                    p_src,
                    p_sha,
                    &mod_dir,
                    p_base,
                    game,
                    &batch_nonce,
                )?);
                mod_entries.push(format!(
                    "{p_base}_{game}|WorldForge 1:19 Atlas p{}: {}",
                    p.part_tag, p.label
                ));
            }
            Ok(())
        })();
        if let Err(err) = stage_all_res {
            let _ = rollback_combo_dest_archives(&mut staged_items);
            return Err(err);
        }

        // NEW-P1-05 & P3-P1-01 Steps 3–6: Execute unified production promote + profile commit + rollback coordinator!
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let part_tags: Vec<String> = active_parts.iter().map(|p| p.part_tag.clone()).collect();
        let (profile_status, cleanup_warnings) = promote_and_commit_atlas19_install_sync(
            &mut staged_items,
            &batch_nonce,
            req.create_profile,
            &profiles_dir,
            &profile_dir,
            &profile_name,
            &hex_dir,
            &map_module,
            game,
            profile_exists,
            existing_profile_raw.as_deref(),
            &mod_entries,
            &part_tags,
            now_unix,
            None,
        )?;

        Ok::<(usize, String, String, Vec<String>), (StatusCode, Json<PluginEvent>)>((
            1 + verified_parts.len(),
            profile_name,
            profile_status,
            cleanup_warnings,
        ))
    })
    .await
    .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "Atlas install panicked"))??;

    let mut msg = match profile_status.as_str() {
        "created" => format!(
            "Installed {installed_count} verified 1:19 Global Atlas archives (Core + {} part(s)) & created career profile '{profile_name}' (/map/{DEFAULT_ATLAS_WORLD}.mbd).",
            installed_count.saturating_sub(1)
        ),
        "updated_active_mods" => format!(
            "Installed {installed_count} verified 1:19 Global Atlas archives & refreshed active_mods in '{profile_name}' (preserved saves)."
        ),
        "preserved_binary_career" => format!(
            "Installed {installed_count} verified 1:19 Global Atlas archives & preserved existing '{profile_name}' career save (enable any newly added parts in Mod Manager)."
        ),
        _ => format!("Installed {installed_count} verified 1:19 Global Atlas archives into mod/."),
    };
    if !cleanup_warnings.is_empty() {
        msg.push_str(&format!(
            " (cleanup warning: {})",
            cleanup_warnings.join("; ")
        ));
    }

    Ok(Json(PluginEvent {
        status: "ok".to_string(),
        message: msg,
        data: Some(serde_json::json!({
            "installed_archives": installed_count,
            "profile_name": profile_name,
            "profile_status": profile_status,
            "map_module": format!("/map/{DEFAULT_ATLAS_WORLD}.mbd"),
            "cleanup_warnings": cleanup_warnings,
        })),
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorRunOutcome {
    MapLoaded,
    TimedOut,
    LogExceededLimit,
    ExitedEarly(Option<i32>),
}

async fn atlas19_validate_editor(
    State(state): State<AppState>,
    Json(req): Json<Atlas19GameActionRequest>,
) -> Result<Json<PluginEvent>, (StatusCode, Json<PluginEvent>)> {
    let game = parse_game_target(&req.game_target)?;
    let plugin = state
        .registry
        .get("scs")
        .cloned()
        .ok_or_else(|| json_err(StatusCode::NOT_FOUND, "SCS exporter plugin not registered"))?;
    let ws = state.workspace_root.clone();

    let ev = tokio::task::spawn_blocking(move || {
        // Strict global lock order: Atlas19Lease -> EDITOR_VALIDATION_LOCK
        let atlas_read = Atlas19ReadGuard::try_acquire(&ws)?;
        let editor_lock = EDITOR_VALIDATION_LOCK.get_or_init(|| Mutex::new(()));
        let _editor_guard = editor_lock.try_lock().map_err(|_| {
            json_err(
                StatusCode::CONFLICT,
                "Another ETS2/ATS Map Editor validation is already running; wait for it to finish.",
            )
        })?;

        let reg = load_atlas19_registry_err(&ws)?;
        let active_parts: Vec<Atlas19PartRecord> = reg
            .parts
            .iter()
            .filter(|p| p.game_target == game && p.enabled)
            .cloned()
            .collect();
        if active_parts.is_empty() {
            return Err(json_err(
                StatusCode::CONFLICT,
                "Enable at least one 1:19 Global Atlas part before running ETS2 editor validation",
            ));
        }
        let active_refs: Vec<&Atlas19PartRecord> = active_parts.iter().collect();
        let core = reg.cores.get(game).cloned().ok_or_else(|| {
            json_err(
                StatusCode::CONFLICT,
                "No 1:19 Global Atlas Core archive built yet. Rebuild Core before validating.",
            )
        })?;
        if !is_core_fresh_for_parts(&core, &active_refs, game) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Global Atlas Core is stale for the current active parts; rebuild Core before validating.",
            ));
        }

        let (core_src, core_base, _) = resolve_expected_atlas19_core_archive(&ws, &core, game)?;
        let core_sha = compute_file_sha256(&core_src)?;
        if !core_sha.eq_ignore_ascii_case(&core.archive_sha256) {
            return Err(json_err(
                StatusCode::CONFLICT,
                "1:19 Atlas Core SHA-256 mismatch; rebuild Core before editor validation",
            ));
        }
        let mut verified_parts = Vec::with_capacity(active_parts.len());
        for p in &active_parts {
            let (p_src, p_base, _) = resolve_expected_atlas19_part_archive(&ws, p, game)?;
            let p_sha = compute_file_sha256(&p_src)?;
            if !p_sha.eq_ignore_ascii_case(&p.archive_sha256) {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    format!(
                        "1:19 Atlas Part p{} ({}) SHA-256 mismatch; re-export before editor validation",
                        p.part_tag, p.label
                    ),
                ));
            }
            verified_parts.push((p_src, p_base, p_sha));
        }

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

        let iso_tmp = tempfile::Builder::new()
            .prefix("wf_edit_atlas19_")
            .tempdir()
            .map_err(|e| json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")))?;
        let iso_home = iso_tmp.path();
        let iso_game_home = iso_home.join(game_folder);
        let iso_mod_dir = iso_game_home.join("mod");

        // Stage immutable copies into iso_mod_dir under Atlas19ReadGuard, then verify THOSE exact staged files!
        let iso_core_scs =
            install_verified_scs_atomic(&core_src, &core_sha, &iso_mod_dir, &core_base, game)?;
        let mut iso_part_paths = Vec::with_capacity(verified_parts.len());
        for (p_src, p_base, p_sha) in &verified_parts {
            let dst = install_verified_scs_atomic(p_src, p_sha, &iso_mod_dir, p_base, game)?;
            iso_part_paths.push(dst.to_string_lossy().to_string());
        }
        // Snapshot is now 100% immutable inside iso_mod_dir; release shared read lease before 90s editor wait.
        drop(atlas_read);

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
            DEFAULT_ATLAS_WORLD,
        ]);
        let child = cmd.spawn().map_err(|e| {
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to start editor: {e}"),
            )
        })?;
        let mut child_guard = ChildKillGuard(Some(child));

        const MAX_LOG_BYTES: usize = 16 * 1024 * 1024;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        let mut run_outcome = EditorRunOutcome::TimedOut;
        while std::time::Instant::now() < deadline {
            if let Some(ref mut ch) = child_guard.0
                && let Ok(Some(exit_status)) = ch.try_wait()
            {
                let (loaded, exceeded) =
                    log_contains_marker_bounded(&log_path, "Map loaded", MAX_LOG_BYTES);
                run_outcome = if loaded {
                    EditorRunOutcome::MapLoaded
                } else if exceeded {
                    EditorRunOutcome::LogExceededLimit
                } else {
                    EditorRunOutcome::ExitedEarly(exit_status.code())
                };
                break;
            }
            let (loaded, exceeded) =
                log_contains_marker_bounded(&log_path, "Map loaded", MAX_LOG_BYTES);
            if loaded {
                std::thread::sleep(std::time::Duration::from_secs(2));
                run_outcome = EditorRunOutcome::MapLoaded;
                break;
            }
            if exceeded {
                run_outcome = EditorRunOutcome::LogExceededLimit;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
        child_guard.terminate();

        // P1-06: Fail explicitly on timeout, oversized log, or premature exit without full 'Map loaded'!
        match run_outcome {
            EditorRunOutcome::MapLoaded => {}
            EditorRunOutcome::TimedOut => {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    "ETS2/ATS Map Editor timed out after 90s before completing 'Map loaded'",
                ));
            }
            EditorRunOutcome::LogExceededLimit => {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    "ETS2/ATS Map Editor log exceeded 16 MiB limit before completing 'Map loaded'",
                ));
            }
            EditorRunOutcome::ExitedEarly(code) => {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "ETS2/ATS Map Editor exited prematurely (code {code:?}) before completing 'Map loaded'"
                    ),
                ));
            }
        }

        let parts_tf = write_parts_json_tempfile(&iso_part_paths)?;
        let core_str = iso_core_scs.to_string_lossy().to_string();
        let parts_file_str = parts_tf.to_string_lossy().to_string();
        let log_str = log_path.to_string_lossy().to_string();
        run_plugin_command_structured(
            &plugin,
            "verify-combo-log",
            &[
                "--log",
                &log_str,
                "--core",
                &core_str,
                "--parts-file",
                &parts_file_str,
                "--map",
                DEFAULT_ATLAS_WORLD,
                "--game",
                game,
            ],
        )
        .map_err(|e| json_err(StatusCode::BAD_REQUEST, format!("{e}")))
    })
    .await
    .map_err(|_| {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Atlas editor validation panicked",
        )
    })??;

    Ok(Json(ev))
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

    #[test]
    fn polygon_tile_selection_excludes_ocean_and_supports_arctic_and_full_earth() {
        use super::{parse_boundary_polygons, point_in_boundary_polygons, select_polygon_tiles};
        use wf_ir::schema::ScaleMode;

        // 1. L-shaped country (excludes empty NE quadrant completely!)
        let l_shape = serde_json::json!({
            "type": "Polygon",
            "coordinates": [[
                [10.0, 50.0], [12.0, 50.0], [12.0, 51.0],
                [11.0, 51.0], [11.0, 52.0], [10.0, 52.0], [10.0, 50.0]
            ]]
        });
        let polys = parse_boundary_polygons(&l_shape).unwrap();
        assert!(point_in_boundary_polygons(10.5, 51.5, &polys));
        assert!(!point_in_boundary_polygons(11.6, 51.6, &polys));
        let plan = select_polygon_tiles(&polys, 50.5, 10.5, ScaleMode::OneToTen, 256);
        assert!(plan.total_land_tiles >= 6 && plan.total_land_tiles < 30);
        assert_eq!(plan.tile_ids.len(), plan.total_land_tiles);

        // 2. High-Arctic Greenland (83.6°N) & Arctic Canada (83.2°N) must NOT be clipped at 72°N!
        let arctic = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [
                [[[-73.0, 60.0], [-12.0, 60.0], [-12.0, 83.6], [-73.0, 83.6], [-73.0, 60.0]]],
                [[[-95.0, 72.0], [-65.0, 72.0], [-65.0, 83.2], [-95.0, 83.2], [-95.0, 72.0]]]
            ]
        });
        let arctic_polys = parse_boundary_polygons(&arctic).unwrap();
        let arctic_plan =
            select_polygon_tiles(&arctic_polys, 78.0, -45.0, ScaleMode::OneToFifty, 4096);
        assert!(
            arctic_plan.query_bbox[2] > 82.0,
            "Arctic north bound must exceed 82°N, got {}",
            arctic_plan.query_bbox[2]
        );
        assert!(arctic_plan.tile_ids.len() == arctic_plan.total_land_tiles);

        // 3. Full Planet Earth (multi-continent MultiPolygon across all hemispheres) fits 100% at 1:250!
        let earth = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [
                [[[-140.0, 15.0], [-52.0, 15.0], [-52.0, 83.2], [-140.0, 83.2], [-140.0, 15.0]]],
                [[[-81.0, -55.0], [-35.0, -55.0], [-35.0, 12.0], [-81.0, 12.0], [-81.0, -55.0]]],
                [[[-10.0, 35.0], [180.0, 35.0], [180.0, 81.3], [-10.0, 81.3], [-10.0, 35.0]]],
                [[[-17.0, -35.0], [51.0, -35.0], [51.0, 37.0], [-17.0, 37.0], [-17.0, -35.0]]],
                [[[113.0, -44.0], [154.0, -44.0], [154.0, -10.0], [113.0, -10.0], [113.0, -44.0]]]
            ]
        });
        let earth_polys = parse_boundary_polygons(&earth).unwrap();
        let earth_plan = select_polygon_tiles(
            &earth_polys,
            20.0,
            10.0,
            ScaleMode::OneToTwoHundredFifty,
            4096,
        );
        assert_eq!(earth_plan.tile_ids.len(), earth_plan.total_land_tiles);
        assert!(
            earth_plan.total_land_tiles < 900,
            "Full Earth at 1:250 should cover 100% of continents well under 900 land tiles, got {}",
            earth_plan.total_land_tiles
        );

        // 4. Malformed / out-of-range / degenerate GeoJSON is cleanly rejected (P2-04)
        assert!(
            parse_boundary_polygons(&serde_json::json!({"type": "Point", "coordinates": [0, 0]}))
                .is_err()
        );
        assert!(parse_boundary_polygons(&serde_json::json!({"type": "Polygon", "coordinates": [[[200.0, 0.0], [0.0, 0.0], [0.0, 1.0], [200.0, 0.0]]]})).is_err());
        // Collinear zero-area ring must be rejected
        assert!(parse_boundary_polygons(&serde_json::json!({"type": "Polygon", "coordinates": [[[10.0, 50.0], [11.0, 50.0], [12.0, 50.0], [10.0, 50.0]]]})).is_err());
        // Duplicate-vertex degenerate ring with only 2 distinct vertices must be rejected
        assert!(parse_boundary_polygons(&serde_json::json!({"type": "Polygon", "coordinates": [[[10.0, 50.0], [10.0, 50.0], [11.0, 51.0], [10.0, 50.0]]]})).is_err());
    }

    #[test]
    fn v0120_pass1_fixes_clipping_holes_antimeridian_5digit_tiles_and_scope_scoring() {
        use super::{
            aggregate_query_bboxes, cell_geo_intervals, clip_polyline_xyz_to_boundary,
            parse_boundary_polygons, parse_tile_id_strict, polygon_intersects_boundary,
            score_boundary_candidate, select_polygon_tiles_cancellable,
        };
        use std::sync::atomic::AtomicBool;
        use wf_ir::projection::LocalProjector;
        use wf_ir::schema::ScaleMode;

        // 1. Five-digit tile indices (P1-09) & canonical anti-aliasing (P2-D)
        assert_eq!(parse_tile_id_strict("t+9999+0000"), Some((9999, 0)));
        assert_eq!(parse_tile_id_strict("t+09999+0000"), None);
        assert_eq!(parse_tile_id_strict("t+10000+0000"), Some((10000, 0)));
        assert_eq!(parse_tile_id_strict("t+10018-0005"), Some((10018, -5)));
        assert_eq!(parse_tile_id_strict("t-00000+0000"), None);

        // 2. True boundary clipping: crossing road with BOTH endpoints outside is KEPT & trimmed,
        //    and a road traversing a polygon hole is SPLIT with the hole interior removed (P1-04)!
        let donut = serde_json::json!({
            "type": "Polygon",
            "coordinates": [
                [[10.0, 50.0], [12.0, 50.0], [12.0, 52.0], [10.0, 52.0], [10.0, 50.0]],
                [[10.6, 50.6], [11.4, 50.6], [11.4, 51.4], [10.6, 51.4], [10.6, 50.6]]
            ]
        });
        let donut_polys = parse_boundary_polygons(&donut).unwrap();
        let proj = LocalProjector::new_for_span(49.5, 9.0, 4.0);
        let (x_w, y_mid) = proj.project(51.0, 9.5); // outside west
        let (x_e, _) = proj.project(51.0, 12.5); // outside east
        let crossing = vec![[x_w, 0.0, y_mid], [x_e, 0.0, y_mid]];
        let clipped = clip_polyline_xyz_to_boundary(&crossing, &proj, &donut_polys);
        assert_eq!(
            clipped.len(),
            2,
            "Road crossing outer square + central hole must split into 2 interior segments (west & east of hole), got {}",
            clipped.len()
        );
        for seg in &clipped {
            let (lat0, lon0) = proj.unproject(seg[0][0], seg[0][2]);
            let (lat1, lon1) = proj.unproject(seg[1][0], seg[1][2]);
            assert!((lat0 - 51.0).abs() < 0.05 && (lat1 - 51.0).abs() < 0.05);
            assert!(
                lon0 >= 9.99 && lon1 <= 12.01,
                "clipped road endpoints must stay inside outer border"
            );
            assert!(
                !(lon0 > 10.61 && lon1 < 11.39),
                "hole interior must be excluded"
            );
        }

        // Lake completely inside the hole must NOT intersect boundary; lake crossing outer border MUST!
        let lake_in_hole = [
            proj.project(50.8, 10.8),
            proj.project(50.8, 11.2),
            proj.project(51.2, 11.2),
            proj.project(51.2, 10.8),
        ]
        .map(|(x, y)| [x, y]);
        assert!(!polygon_intersects_boundary(
            &lake_in_hole,
            &proj,
            &donut_polys
        ));
        let lake_on_border = [
            proj.project(50.1, 9.8),
            proj.project(50.1, 10.2),
            proj.project(50.3, 10.2),
            proj.project(50.3, 9.8),
        ]
        .map(|(x, y)| [x, y]);
        assert!(polygon_intersects_boundary(
            &lake_on_border,
            &proj,
            &donut_polys
        ));

        // 3. Antimeridian dual-interval splitting + non-wrapping query boxes (P1-02)
        let am_proj = LocalProjector::new_for_span(-20.0, 178.0, 40.0);
        let ivs = cell_geo_intervals(&am_proj, 1, 0, 200_000.0);
        assert!(
            !ivs.is_empty(),
            "antimeridian tile must yield valid geo interval(s)"
        );
        let (_, split_boxes) =
            aggregate_query_bboxes(&[[64.0, 176.0, 68.0, 180.0], [64.0, -180.0, 68.0, -172.0]]);
        assert_eq!(
            split_boxes.len(),
            2,
            "Sparse antimeridian selection (Chukotka/Bering) must preserve 2 separate tight query boxes!"
        );

        // 4. Planner cancellation stops immediately (P0-01)
        let cancelled = AtomicBool::new(true);
        let res = select_polygon_tiles_cancellable(
            &donut_polys,
            51.0,
            11.0,
            ScaleMode::OneToOne,
            16,
            Some(&cancelled),
        );
        assert!(res.is_err(), "cancelled planner must return error cleanly");

        // 5. Scope + country + proximity candidate scoring rejects wrong scope (P1-07)
        let poly_geom = serde_json::json!({
            "type": "Polygon",
            "coordinates": [[[13.1, 52.3], [13.7, 52.3], [13.7, 52.7], [13.1, 52.7], [13.1, 52.3]]]
        });
        let country_item = serde_json::json!({
            "name": "Georgia",
            "display_name": "Georgia",
            "addresstype": "country",
            "lat": "42.0",
            "lon": "43.5",
            "boundingbox": ["41.0", "43.5", "40.0", "46.7"],
            "address": { "country_code": "ge" },
            "geojson": poly_geom
        });
        let state_item = serde_json::json!({
            "name": "Georgia",
            "display_name": "Georgia, United States",
            "addresstype": "state",
            "lat": "32.6",
            "lon": "-83.4",
            "boundingbox": ["30.3", "35.0", "-85.6", "-80.8"],
            "address": { "country_code": "us" },
            "geojson": poly_geom
        });
        assert!(
            score_boundary_candidate(&country_item, "region", Some("us"), Some(32.6), Some(-83.4))
                .is_none(),
            "Asking for US state Georgia must reject country Georgia!"
        );
        assert!(
            score_boundary_candidate(&state_item, "region", Some("us"), Some(32.6), Some(-83.4))
                .is_some(),
            "Asking for US state Georgia must accept state Georgia!"
        );

        // 6. P1-H: Non-administrative features (parks, buildings, industrial sites) must NEVER pass as city boundaries!
        let park_item = serde_json::json!({
            "name": "Central Park",
            "display_name": "Central Park, New York",
            "addresstype": "park",
            "class": "leisure",
            "lat": "40.78",
            "lon": "-73.96",
            "boundingbox": ["40.76", "40.80", "-73.98", "-73.94"],
            "address": { "country_code": "us" },
            "geojson": poly_geom
        });
        assert!(
            score_boundary_candidate(&park_item, "city", Some("us"), Some(40.78), Some(-73.96))
                .is_none(),
            "A leisure park must NEVER be accepted as a city administrative boundary!"
        );
    }

    #[test]
    fn v0120_pass2_fixes_two_holes_strip_polar_84n_dateline_clip_and_hole_ops_budget() {
        use super::{
            clip_segment_to_boundary_polygons, parse_boundary_polygons,
            select_polygon_tiles_cancellable,
        };
        use wf_ir::schema::ScaleMode;

        // 1. P1-A: Square 0..0.12° with TWO interior rectangular holes separated by a narrow land strip
        //    In the 4x4 grid (16 cells), 2 cells in col 2 (t+0002+0001, t+0002+0002) lie 100% inside Hole 2,
        //    while 2 cells in col 1 (t+0001+0001, t+0001+0002) have all corners/center in holes yet intersect
        //    the 0.058..0.062 land strip -> MUST retain exactly 14 sectors (never omit the strip!).
        let two_holes = serde_json::json!({
            "type": "Polygon",
            "coordinates": [
                [[0.0, 0.0], [0.12, 0.0], [0.12, 0.12], [0.0, 0.12], [0.0, 0.0]],
                [[0.005, 0.005], [0.058, 0.005], [0.058, 0.115], [0.005, 0.115], [0.005, 0.005]],
                [[0.062, 0.005], [0.115, 0.005], [0.115, 0.115], [0.062, 0.115], [0.062, 0.005]]
            ]
        });
        let th_polys = parse_boundary_polygons(&two_holes).unwrap();
        let th_plan =
            select_polygon_tiles_cancellable(&th_polys, 0.06, 0.06, ScaleMode::OneToOne, 64, None)
                .unwrap();
        assert!(th_plan.is_exact);
        assert_eq!(
            th_plan.tile_ids.len(),
            14,
            "Expected 14 land-intersecting sectors (retaining 2 strip cells, excluding 2 pure-hole cells), got {:?}",
            th_plan.tile_ids
        );
        assert!(
            th_plan.tile_ids.iter().any(|t| t == "t+0001+0001")
                && th_plan.tile_ids.iter().any(|t| t == "t+0001+0002"),
            "Both narrow-strip sectors between the two holes MUST be retained!"
        );
        assert!(
            !th_plan.tile_ids.iter().any(|t| t == "t+0002+0001")
                && !th_plan.tile_ids.iter().any(|t| t == "t+0002+0002"),
            "Pure-hole interior sectors MUST be excluded!"
        );

        // 2. P1-C: Narrow polar polygon above 84°N (84.2..84.4°N, 10.0..10.1°E) MUST intersect genuinely!
        let polar_poly = serde_json::json!({
            "type": "Polygon",
            "coordinates": [[
                [10.0, 84.2], [10.1, 84.2], [10.1, 84.4], [10.0, 84.4], [10.0, 84.2]
            ]]
        });
        let p_polys = parse_boundary_polygons(&polar_poly).unwrap();
        let p_plan =
            select_polygon_tiles_cancellable(&p_polys, 84.3, 10.05, ScaleMode::OneToOne, 64, None)
                .unwrap();
        assert!(p_plan.is_exact);
        assert!(
            p_plan
                .preview_rects
                .iter()
                .all(|r| r[2] >= 84.19 && r[0] <= 84.41),
            "Every exact polar sector must overlap [84.2, 84.4], got {:?}",
            p_plan.preview_rects
        );

        // 3. P1-B: Antimeridian-crossing segment 179.9°E -> -179.9°W splits cleanly at ±180° without traversing 0°!
        let fiji_pair = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [
                [[[179.5, -17.0], [180.0, -17.0], [180.0, -16.0], [179.5, -16.0], [179.5, -17.0]]],
                [[[-180.0, -17.0], [-179.5, -17.0], [-179.5, -16.0], [-180.0, -16.0], [-180.0, -17.0]]]
            ]
        });
        let fiji_polys = parse_boundary_polygons(&fiji_pair).unwrap();
        let segs = clip_segment_to_boundary_polygons([179.9, -16.5], [-179.9, -16.5], &fiji_polys);
        assert!(
            !segs.is_empty()
                && (segs[0].0 - 0.0).abs() < 1e-6
                && (segs.last().unwrap().1 - 1.0).abs() < 1e-6,
            "Dateline-crossing segment inside antimeridian MultiPolygon must survive intact across ±180°, got {:?}",
            segs
        );

        // 4. P0-B: Polygon with high-vertex holes is accounted against MAX_PLANNER_OPS work budget!
        let mut hole_ring = Vec::with_capacity(4001);
        for i in 0..4000 {
            let ang = (i as f64 / 4000.0) * std::f64::consts::TAU;
            hole_ring.push([5.0 + 2.0 * ang.cos(), 5.0 + 2.0 * ang.sin()]);
        }
        hole_ring.push(hole_ring[0]);
        let heavy_hole_poly = serde_json::json!({
            "type": "Polygon",
            "coordinates": [
                [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]],
                hole_ring
            ]
        });
        let heavy_polys = parse_boundary_polygons(&heavy_hole_poly).unwrap();
        let budget_res = select_polygon_tiles_cancellable(
            &heavy_polys,
            5.0,
            5.0,
            ScaleMode::OneToOne,
            4096,
            None,
        );
        assert!(
            budget_res.is_err(),
            "High-vertex hole polygon exceeding MAX_PLANNER_OPS must be rejected by work budget!"
        );

        // 5. P1-B: Antimeridian compiled vectors (eastern +179.9°E, western -179.9°W, and a single
        //    dateline-crossing road) ALL align into the intended planned IR tile X frame without dropping!
        use super::align_wrapped_vectors_to_tiles;
        use wf_ir::projection::LocalProjector;
        use wf_ir::schema::{RoadFeature, TileVectors};
        let am_proj = LocalProjector::new_for_span(-17.0, 178.0, 40.0);
        let circ = am_proj.web_circumference_m().unwrap();
        let tile_span_m = 4000.0 * ScaleMode::OneToOneHundred.divisor(); // 400 km
        // Tile t+0000+0000 covers [0, 400km] which spans 178°E across ±180° into ~-178.3°W!
        let (x_east, y_mid) = am_proj.project(-16.5, 179.9);
        let (x_west_raw, _) = am_proj.project(-16.5, -179.9);
        assert!(
            x_west_raw < -circ * 0.5,
            "Raw western -179.9°W projection starts wrapped near -circ: {x_west_raw}"
        );
        let mut vecs = TileVectors {
            roads: vec![
                RoadFeature {
                    id: 1,
                    class: "primary".into(),
                    lanes: 2,
                    width_m: 7.0,
                    surface: "asphalt".into(),
                    speed_kph: 80,
                    z_layer: 0,
                    oneway: false,
                    name: String::new(),
                    route_ref: String::new(),
                    bridge_structure: String::new(),
                    points_xyz: vec![[x_east, 0.0, y_mid], [x_east + 5000.0, 0.0, y_mid]],
                    ..Default::default()
                },
                RoadFeature {
                    id: 2,
                    class: "primary".into(),
                    lanes: 2,
                    width_m: 7.0,
                    surface: "asphalt".into(),
                    speed_kph: 80,
                    z_layer: 0,
                    oneway: false,
                    name: String::new(),
                    route_ref: String::new(),
                    bridge_structure: String::new(),
                    points_xyz: vec![[x_west_raw, 0.0, y_mid], [x_west_raw + 5000.0, 0.0, y_mid]],
                    ..Default::default()
                },
                RoadFeature {
                    id: 3,
                    class: "motorway".into(),
                    lanes: 2,
                    width_m: 10.0,
                    surface: "asphalt".into(),
                    speed_kph: 100,
                    z_layer: 0,
                    oneway: false,
                    name: String::new(),
                    route_ref: String::new(),
                    bridge_structure: String::new(),
                    points_xyz: vec![[x_east, 0.0, y_mid], [x_west_raw, 0.0, y_mid]],
                    ..Default::default()
                },
            ],
            ..TileVectors::default()
        };
        let mut lc = Vec::new();
        align_wrapped_vectors_to_tiles(
            &mut vecs,
            &mut lc,
            &["t+0000+0000".to_string()],
            tile_span_m,
            circ,
        );
        for road in &vecs.roads {
            for pt in &road.points_xyz {
                assert!(
                    pt[0] >= 0.0 && pt[0] <= tile_span_m,
                    "Aligned antimeridian road {} vertex x={} must lie inside t+0000+0000 [0, {}]",
                    road.id,
                    pt[0],
                    tile_span_m
                );
            }
        }
        let cross = vecs.roads.iter().find(|r| r.id == 3).unwrap();
        let dx = (cross.points_xyz[1][0] - cross.points_xyz[0][0]).abs();
        assert!(
            dx < 40_000.0,
            "Dateline-crossing road must stay continuous (~21 km), not stretch 40,000 km: dx={dx}"
        );

        // 6. NEW-P1-1: High-vertex real Nominatim country/region polygons (5k & 15k verts) at fine scales
        //    (1:1 and 1:10 with max_tiles=16) MUST succeed cleanly via anchor-windowed spiral planning
        //    rather than aborting with HTTP 422!
        for (verts, scale) in [
            (5_000usize, ScaleMode::OneToOne),
            (5_000usize, ScaleMode::OneToFive),
            (15_000usize, ScaleMode::OneToTen),
        ] {
            let mut de_ring = Vec::with_capacity(verts + 1);
            for i in 0..verts {
                let ang = (i as f64 / verts as f64) * std::f64::consts::TAU;
                de_ring.push([10.4 + 4.0 * ang.cos(), 51.1 + 3.5 * ang.sin()]);
            }
            de_ring.push(de_ring[0]);
            let nom_poly = serde_json::json!({
                "type": "Polygon",
                "coordinates": [de_ring]
            });
            let nom_polys = parse_boundary_polygons(&nom_poly).unwrap();
            let nom_plan = select_polygon_tiles_cancellable(
                &nom_polys, 51.1, 10.4, scale, 16, None,
            )
            .unwrap_or_else(|e| {
                panic!("Realistic {verts}-vertex region at {scale:?} (budget 16) must NOT 422: {e}")
            });
            assert_eq!(nom_plan.tile_ids.len(), 16);
            assert!(
                !nom_plan.is_exact,
                "Large fine-scale {verts}-vertex region must route to approximate anchor-windowed mode"
            );
        }

        // 7. NEW-P2-1: Global grid alignment produces distinct fragment IDs on dual-edge wrap without double-duplicating
        let earth_proj = LocalProjector::new_for_span(-84.8, -180.0, 360.0);
        let earth_circ = earth_proj.web_circumference_m().unwrap();
        let earth_span = 4000.0 * ScaleMode::OneToTwoHundredFifty.divisor(); // 1000 km
        let last_tx = (earth_circ / earth_span).floor() as i32; // wraps past +circ into west edge
        let mut gvecs = TileVectors {
            roads: vec![RoadFeature {
                id: 500,
                class: "primary".into(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".into(),
                speed_kph: 80,
                z_layer: 0,
                oneway: false,
                name: String::new(),
                route_ref: String::new(),
                bridge_structure: String::new(),
                points_xyz: vec![[10_000.0, 0.0, 100_000.0], [20_000.0, 0.0, 100_000.0]],
                ..Default::default()
            }],
            ..TileVectors::default()
        };
        let mut glc = Vec::new();
        let tiles_global = vec![
            "t+0000+0000".to_string(),
            wf_ir::projection::TileCoord { tx: last_tx, ty: 0 }.to_id(),
        ];
        align_wrapped_vectors_to_tiles(&mut gvecs, &mut glc, &tiles_global, earth_span, earth_circ);
        // Should exist in t+0000+0000 and (if last_tx overlaps +circ+10km) at most once with a distinct ID
        let unique_ids: std::collections::HashSet<u64> = gvecs.roads.iter().map(|r| r.id).collect();
        assert_eq!(
            unique_ids.len(),
            gvecs.roads.len(),
            "Every aligned global road copy must have a unique ID (no duplicate IDs)"
        );
        assert!(gvecs.roads.len() <= 2);

        // 8. v0.13.0: refine_boundary_geojson filters overseas territories via clip_bbox
        //    and caps high-vertex OSM rings cleanly while preserving bounding extrema!
        use super::refine_boundary_geojson;
        let mut metro_ring = Vec::with_capacity(4001);
        for i in 0..4000 {
            let ang = (i as f64 / 4000.0) * std::f64::consts::TAU;
            metro_ring.push([2.2 + 4.0 * ang.cos(), 46.5 + 3.5 * ang.sin()]);
        }
        metro_ring.push(metro_ring[0]);
        let guiana_ring = vec![
            [-54.0, 2.5],
            [-51.5, 2.5],
            [-51.5, 5.5],
            [-54.0, 5.5],
            [-54.0, 2.5],
        ];
        let france_with_overseas = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [[metro_ring], [guiana_ring]]
        });
        let (refined, rbbox) =
            refine_boundary_geojson(&france_with_overseas, Some([41.3, -5.2, 51.1, 9.6]), 1_200)
                .expect("refined boundary");
        assert_eq!(
            refined["type"], "Polygon",
            "French Guiana outside clip_bbox must be excluded leaving Metropolitan France Polygon"
        );
        assert!(
            rbbox[1] > -5.0 && rbbox[3] < 10.0,
            "Refined France bbox must stay in Europe: {:?}",
            rbbox
        );
        let kept_verts = refined["coordinates"][0].as_array().unwrap().len();
        assert!(
            (64..=1_205).contains(&kept_verts),
            "RDP simplification must cap vertices cleanly without collapsing shape, got {kept_verts}"
        );

        // 9. v0.13.0: Full 50m Earth scale (>1,600 island polygons & >84k vertices) MUST parse and
        //    plan cleanly without tripping MAX_BOUNDARY_POLYS or MAX_BOUNDARY_VERTS!
        let mut earth_scale_polys = Vec::with_capacity(1_650);
        for i in 0..1_650usize {
            let lon0 = -170.0 + ((i % 66) as f64) * 5.0;
            let lat0 = -70.0 + ((i / 66) as f64) * 5.5;
            let mut ring = Vec::with_capacity(55);
            for k in 0..54usize {
                let ang = (k as f64 / 54.0) * std::f64::consts::TAU;
                ring.push([lon0 + 1.2 * ang.cos(), lat0 + 1.2 * ang.sin()]);
            }
            ring.push(ring[0]);
            earth_scale_polys.push(vec![ring]);
        }
        let earth_50m_mock = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": earth_scale_polys
        });
        let parsed_earth = parse_boundary_polygons(&earth_50m_mock)
            .expect("50m Earth scale (1,650 polygons / ~90k vertices) must parse cleanly");
        assert_eq!(parsed_earth.len(), 1_650);
        let planned_earth = select_polygon_tiles_cancellable(
            &parsed_earth,
            0.0,
            0.0,
            ScaleMode::OneToTwoHundredFifty,
            4096,
            None,
        )
        .expect("50m Earth scale must plan cleanly at 1:250");
        assert!(!planned_earth.tile_ids.is_empty());

        // 10. v0.13.0 P1-5: refine_boundary_geojson drops tiny islets that become degenerate
        //     after 4-decimal rounding so parse_boundary_polygons never fails on cached output!
        let tiny_islet = vec![
            [10.00001, 54.00001],
            [10.00004, 54.00001],
            [10.00004, 54.00004],
            [10.00001, 54.00004],
            [10.00001, 54.00001],
        ];
        let mainland = vec![
            [9.5, 53.8],
            [10.5, 53.8],
            [10.5, 54.4],
            [9.5, 54.4],
            [9.5, 53.8],
        ];
        let with_tiny_islet = serde_json::json!({
            "type": "MultiPolygon",
            "coordinates": [[mainland], [tiny_islet]]
        });
        let (clean_geom, _) =
            refine_boundary_geojson(&with_tiny_islet, None, 1_000).expect("clean geom");
        assert_eq!(
            clean_geom["type"], "Polygon",
            "Collapsed tiny islet must be pruned after rounding"
        );
        parse_boundary_polygons(&clean_geom)
            .expect("Refined boundary with pruned tiny islet must always parse cleanly");

        // 11. v0.14.0: App self-updater semver, SHA-256 sidecar, strict host/asset pairing,
        //     Windows share-locked TOCTOU staging verification & ETA formatting checks
        use super::{
            format_eta_short, is_newer_version, is_trusted_github_asset_host,
            is_trusted_release_download_url, open_locked_and_verify_installer,
            parse_sha256_sidecar, select_paired_release_assets,
        };
        assert!(is_newer_version("0.13.0", "0.14.0"));
        assert!(is_newer_version("0.14.0", "v0.14.1"));
        assert!(is_newer_version("0.14.0", "1.0.0"));
        assert!(!is_newer_version("0.14.0", "0.14.0"));
        assert!(!is_newer_version("0.14.0", "0.13.9"));
        assert_eq!(
            parse_sha256_sidecar(
                "bb50e543d6bcdc971877e39a02c2aa9e59a93f07da8b8fade2fa2244e25d3732  WorldForge Studio_0.13.0_x64-setup.exe"
            )
            .as_deref(),
            Some("bb50e543d6bcdc971877e39a02c2aa9e59a93f07da8b8fade2fa2244e25d3732")
        );
        assert!(parse_sha256_sidecar("not-a-valid-sha").is_none());
        assert!(is_trusted_release_download_url(
            "https://github.com/legendary-cookie/worldforge/releases/download/v0.14.0/WorldForge.Studio_0.14.0_x64-setup.exe"
        ));
        assert!(!is_trusted_release_download_url(
            "https://evil.example/WorldForge.Studio_0.14.0_x64-setup.exe"
        ));
        // P1-2: Strict exact host allowlist (reject raw.githubusercontent.com & non-HTTPS)
        assert!(is_trusted_github_asset_host(
            &reqwest::Url::parse("https://objects.githubusercontent.com/abc").unwrap()
        ));
        assert!(is_trusted_github_asset_host(
            &reqwest::Url::parse("https://release-assets.githubusercontent.com/abc").unwrap()
        ));
        assert!(!is_trusted_github_asset_host(
            &reqwest::Url::parse("https://raw.githubusercontent.com/abc").unwrap()
        ));
        assert!(!is_trusted_github_asset_host(
            &reqwest::Url::parse("http://github.com/abc").unwrap()
        ));
        // P2-6: Exact <installer-name>.sha256 pairing rejects mismatched checksum from another asset
        let mismatched_assets = vec![
            serde_json::json!({
                "name": "WorldForge.Studio_0.14.0_x64-setup.exe",
                "size": 34_000_000u64,
                "browser_download_url": "https://github.com/legendary-cookie/worldforge/releases/download/v0.14.0/WorldForge.Studio_0.14.0_x64-setup.exe"
            }),
            serde_json::json!({
                "name": "OtherApp_0.14.0_x64-setup.exe.sha256",
                "size": 100u64,
                "browser_download_url": "https://github.com/legendary-cookie/worldforge/releases/download/v0.14.0/OtherApp_0.14.0_x64-setup.exe.sha256"
            }),
        ];
        let (aname, _, aurl, asha) = select_paired_release_assets(&mismatched_assets);
        assert_eq!(
            aname.as_deref(),
            Some("WorldForge.Studio_0.14.0_x64-setup.exe")
        );
        assert!(aurl.is_some());
        assert!(
            asha.is_none(),
            "Mismatched .sha256 filename must NOT be paired with installer"
        );
        // P1-1: Staged installer share-locked verification blocks concurrent write, delete & rename on Windows
        let stage_dir = tempfile::tempdir().unwrap();
        let staged = stage_dir.path().join("WorldForge-test-abcd1234.exe");
        let renamed_target = stage_dir.path().join("WorldForge-test-renamed.exe");
        let fake_exe = b"MZ-verified-installer-payload";
        std::fs::write(&staged, fake_exe).unwrap();
        let good_sha = {
            use sha2::Digest;
            hex::encode(sha2::Sha256::digest(fake_exe))
        };
        let (locked, verified_sha) = open_locked_and_verify_installer(&staged, &good_sha)
            .expect("valid staged installer must pass share-locked verification");
        assert_eq!(verified_sha, good_sha);
        #[cfg(windows)]
        {
            assert!(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&staged)
                    .is_err(),
                "FILE_SHARE_READ-only lock must block concurrent writes to verified installer"
            );
            assert!(
                std::fs::remove_file(&staged).is_err(),
                "FILE_SHARE_READ-only lock must block concurrent deletion of verified installer"
            );
            assert!(
                std::fs::rename(&staged, &renamed_target).is_err(),
                "FILE_SHARE_READ-only lock must block concurrent rename/swap of verified installer"
            );
        }
        let _ = &renamed_target;
        drop(locked);
        assert!(
            open_locked_and_verify_installer(&staged, &"0".repeat(64)).is_err(),
            "wrong SHA-256 must fail on-disk verification"
        );
        // P2-5: Failed update checks respect the 30s cooldown just like forced checks
        use super::app_update_cache_is_fresh;
        assert!(app_update_cache_is_fresh(
            std::time::Duration::from_secs(10),
            false,
            false
        ));
        assert!(app_update_cache_is_fresh(
            std::time::Duration::from_secs(10),
            false,
            true
        ));
        assert!(!app_update_cache_is_fresh(
            std::time::Duration::from_secs(31),
            false,
            false
        ));
        assert!(app_update_cache_is_fresh(
            std::time::Duration::from_secs(60),
            true,
            false
        ));
        assert!(!app_update_cache_is_fresh(
            std::time::Duration::from_secs(60),
            true,
            true
        ));
        // Pass-3 P2-3: Cancel ignores Discard reservations and only counts/cancels real Downloads
        {
            use super::{ActivePbfOp, active_pbf_ops, cancel_active_pbf_downloads_for};
            let discard_tok = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let dl_tok = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                let mut map = active_pbf_ops().lock().unwrap();
                map.insert(
                    "__test_discard_only".to_string(),
                    ActivePbfOp::Discard(discard_tok.clone()),
                );
                map.insert(
                    "__test_real_dl".to_string(),
                    ActivePbfOp::Download {
                        stem: "__test_real_dl".to_string(),
                        cancel: dl_tok.clone(),
                    },
                );
            }
            assert_eq!(
                cancel_active_pbf_downloads_for(Some("__test_discard_only")),
                0
            );
            assert!(!discard_tok.load(std::sync::atomic::Ordering::Relaxed));
            assert_eq!(cancel_active_pbf_downloads_for(Some("__test_real_dl")), 1);
            assert!(dl_tok.load(std::sync::atomic::Ordering::Relaxed));
            let mut map = active_pbf_ops().lock().unwrap();
            map.remove("__test_discard_only");
            map.remove("__test_real_dl");
        }
        assert_eq!(format_eta_short(45), "45s");
        assert_eq!(format_eta_short(125), "2m 05s");
        assert_eq!(format_eta_short(3725), "1h 02m");

        // v0.15.0: Plaintext profile active_mods refresh preserves career fields and refuses binary files
        let sample_sii = "SiiNunit\n{\nuser_profile : _nameless.wf.earth19 {\n company_name: \"My Logistics\"\n cached_experience: 9500\n active_mods: 1\n active_mods[0]: \"wf_earth19_core_ets2|Core\"\n save_time: 100\n}\n}\n";
        let refreshed = super::refresh_plaintext_profile_active_mods(
            sample_sii,
            &[
                "wf_earth19_core_ets2|Core".to_string(),
                "wf_earth19_p01_alps_ets2|Alps".to_string(),
            ],
            200,
        )
        .expect("plaintext profile.sii must refresh cleanly");
        assert!(refreshed.contains("company_name: \"My Logistics\""));
        assert!(refreshed.contains("cached_experience: 9500"));
        assert!(refreshed.contains("active_mods: 2"));
        assert!(refreshed.contains("active_mods[1]: \"wf_earth19_p01_alps_ets2|Alps\""));
        assert!(refreshed.contains("save_time: 200"));
        assert!(
            super::refresh_plaintext_profile_active_mods("ScsC\x00\x01binary", &[], 200).is_none(),
            "Binary ETS2 profile.sii must never be overwritten"
        );

        // v0.15.0 Pass-1 hardening regression tests:
        // P0-01: install_verified_scs_atomic rejects traversal, slash, absolute, or invalid game targets
        {
            let tmp = tempfile::tempdir().unwrap();
            let src = tmp.path().join("src.scs");
            std::fs::write(&src, b"PK\x05\x06").unwrap();
            let sha = super::compute_file_sha256(&src).unwrap();
            let mod_dir = tmp.path().join("mod");
            for bad_id in ["../evil", r"..\evil", "/abs/path", r"C:\evil", "a/b", ""] {
                assert!(
                    super::install_verified_scs_atomic(&src, &sha, &mod_dir, bad_id, "ets2")
                        .is_err(),
                    "install_verified_scs_atomic must reject unsafe id '{bad_id}'"
                );
            }
            assert!(
                super::install_verified_scs_atomic(&src, &sha, &mod_dir, "good_id", "badgame")
                    .is_err()
            );
            let ok_dst =
                super::install_verified_scs_atomic(&src, &sha, &mod_dir, "good_id", "ets2")
                    .expect("safe id must install cleanly");
            assert_eq!(ok_dst.parent(), Some(mod_dir.as_path()));
        }

        // P0-01 & P1-01: validated_part_archive_base_and_name & resolve_expected_atlas19_part_archive reject escaped/mismatched records
        {
            let tmp = tempfile::tempdir().unwrap();
            let parts_dir = tmp.path().join("atlas19/parts");
            std::fs::create_dir_all(&parts_dir).unwrap();
            let good_path = parts_dir.join("wf_earth19_p10_alps_ets2.scs");
            std::fs::write(&good_path, b"scs").unwrap();
            let outside_path = tmp.path().join("outside.scs");
            std::fs::write(&outside_path, b"evil").unwrap();

            let mut rec = crate::atlas19::Atlas19PartRecord {
                part_tag: "10".to_string(),
                project_id: "alps".to_string(),
                slug: "alps".to_string(),
                label: "Alps".to_string(),
                continent: "Europe".to_string(),
                catalog_slug: None,
                legacy_catalog_slug: None,
                game_target: "ets2".to_string(),
                archive_name: "../outside_ets2.scs".to_string(),
                archive_path: outside_path.to_string_lossy().to_string(),
                archive_sha256: "a".repeat(64),
                archive_bytes: 4,
                package_version: "0.15.0-wf.11111111".to_string(),
                sector_offset_x: 0,
                sector_offset_z: 0,
                local_tile_bounds: [0, 0, 0, 0],
                padded_sector_box: [-1, 1, -1, 1],
                emitted_sectors: vec![[0, 0]],
                gateway_ferry_token: "p10_gw".to_string(),
                gateway_ferry_name: "Alps Port".to_string(),
                origin_lat: 47.0,
                origin_lon: 9.5,
                bounds_min_x: 0.0,
                bounds_max_x: 4000.0,
                bounds_min_z: 0.0,
                bounds_max_z: 4000.0,
                spawn_position: [0.0, 0.0, 0.0],
                spawn_rotation: [0.0, 0.0, 0.0, 1.0],
                road_count: 1,
                building_count: 1,
                enabled: true,
                updated_at_unix: 1,
            };
            assert!(
                super::resolve_expected_atlas19_part_archive(tmp.path(), &rec, "ets2").is_err(),
                "Escaped archive_name must be rejected"
            );
            rec.archive_name = "wf_earth19_p10_alps_ets2.scs".to_string();
            assert!(
                super::resolve_expected_atlas19_part_archive(tmp.path(), &rec, "ets2").is_err(),
                "Disagreeing recorded archive_path outside atlas19/parts must be rejected"
            );
            rec.archive_path = good_path.to_string_lossy().to_string();
            assert!(super::resolve_expected_atlas19_part_archive(tmp.path(), &rec, "ets2").is_ok());
        }

        // P1-02: PromotedArchivePair rollback restores the exact prior generation bytes!
        {
            let tmp = tempfile::tempdir().unwrap();
            let live_scs = tmp.path().join("live.scs");
            let live_meta = tmp.path().join("live.scs.meta.json");
            let staged_scs = tmp.path().join("staged.scs");
            let staged_meta = tmp.path().join("staged.scs.meta.json");
            std::fs::write(&live_scs, b"old-scs-bytes").unwrap();
            std::fs::write(&live_meta, b"{\"ver\":\"old\"}").unwrap();
            std::fs::write(&staged_scs, b"new-scs-bytes").unwrap();
            std::fs::write(&staged_meta, b"{\"ver\":\"new\"}").unwrap();

            let promoted = super::PromotedArchivePair::promote(
                &staged_scs,
                &staged_meta,
                live_scs.clone(),
                live_meta.clone(),
            )
            .expect("promote");
            assert_eq!(std::fs::read(&live_scs).unwrap(), b"new-scs-bytes");
            promoted.rollback().expect("rollback must succeed");
            assert_eq!(std::fs::read(&live_scs).unwrap(), b"old-scs-bytes");
            assert_eq!(std::fs::read(&live_meta).unwrap(), b"{\"ver\":\"old\"}");

            // NEW-P1-02: Inject a rollback failure (block restore destination with a directory)
            // and verify rollback returns Err(...) while preserving recovery .bak files!
            let staged2_scs = tmp.path().join("staged2.scs");
            let staged2_meta = tmp.path().join("staged2.scs.meta.json");
            std::fs::write(&staged2_scs, b"v3-scs").unwrap();
            std::fs::write(&staged2_meta, b"{\"ver\":\"v3\"}").unwrap();
            let promoted2 = super::PromotedArchivePair::promote(
                &staged2_scs,
                &staged2_meta,
                live_scs.clone(),
                live_meta.clone(),
            )
            .expect("promote2");
            let saved_bak = promoted2.bak_scs.clone().expect("backup path must exist");
            std::fs::remove_file(&live_scs).unwrap();
            std::fs::create_dir(&live_scs).unwrap();
            let rb_res = promoted2.rollback();
            assert!(
                rb_res.is_err(),
                "Blocked rollback must return Err rather than failing silently"
            );
            assert!(
                saved_bak.is_file(),
                "Recovery .bak file must remain preserved when rollback fails"
            );
            let _ = std::fs::remove_dir(&live_scs);
        }

        // NEW-P1-01: resolve_safe_retired_core_path rejects redirected symlink / Windows junction at atlas19/core!
        {
            let tmp = tempfile::tempdir().unwrap();
            let victim_dir = tmp.path().join("victim_core");
            std::fs::create_dir_all(&victim_dir).unwrap();
            let atlas_dir = tmp.path().join("atlas19");
            std::fs::create_dir_all(&atlas_dir).unwrap();
            let core_link = atlas_dir.join("core");
            #[cfg(windows)]
            {
                let status = std::process::Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &core_link.to_string_lossy(),
                        &victim_dir.to_string_lossy(),
                    ])
                    .status()
                    .unwrap();
                assert!(status.success());
            }
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&victim_dir, &core_link).unwrap();
            }
            assert!(
                super::resolve_safe_retired_core_path(tmp.path(), "ets2").is_err(),
                "Redirected atlas19/core directory must be rejected on stale-Core cleanup"
            );
        }

        // P1-03: RW lease allows concurrent readers, blocks writer during read, blocks readers/writers during write
        {
            let ws = tempfile::tempdir().unwrap();
            let r1 = super::Atlas19ReadGuard::try_acquire(ws.path()).expect("r1");
            let r2 = super::Atlas19ReadGuard::try_acquire(ws.path()).expect("r2");
            assert!(super::Atlas19WriteGuard::try_acquire(ws.path()).is_err());
            drop(r1);
            assert!(super::Atlas19WriteGuard::try_acquire(ws.path()).is_err());
            drop(r2);
            let w1 = super::Atlas19WriteGuard::try_acquire(ws.path()).expect("w1");
            assert!(super::Atlas19ReadGuard::try_acquire(ws.path()).is_err());
            assert!(super::Atlas19WriteGuard::try_acquire(ws.path()).is_err());
            drop(w1);
            let _r3 = super::Atlas19ReadGuard::try_acquire(ws.path()).expect("r3");
        }

        // P1-10: SII string encoder escapes quotes, backslashes, and strips line breaks/control chars
        let encoded = super::encode_sii_string("Part \"A\" \\ Line1\r\nLine2\x07");
        assert_eq!(encoded, r#"Part \"A\" \\ Line1  Line2"#);
        assert!(!encoded.contains('\n') && !encoded.contains('\r'));
        let refreshed_esc = super::refresh_plaintext_profile_active_mods(
            sample_sii,
            &["wf_earth19_p10_a_ets2|Bad \"Quote\"\nBreak".to_string()],
            300,
        )
        .expect("escaped refresh");
        assert!(
            refreshed_esc
                .contains(r#"active_mods[0]: "wf_earth19_p10_a_ets2|Bad \"Quote\" Break""#),
            "Unexpected escaped profile line: {refreshed_esc}"
        );
    }

    /// Helper subprocess for `cross_process_atlas19_lock_blocks_second_process` (NEW-P1-03).
    #[test]
    #[ignore]
    fn cross_process_lock_holder_helper() {
        use std::io::{Read, Write};
        let lock_path = std::env::var("WF_HOLD_LOCK_PATH").expect("WF_HOLD_LOCK_PATH");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .expect("open lockfile");
        file.try_lock()
            .expect("child must acquire exclusive OS lock");
        let mut out = std::io::stdout();
        out.write_all(b"LOCKED\n").unwrap();
        out.flush().unwrap();
        let mut buf = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut buf);
        let _ = file.unlock();
    }

    /// NEW-P1-03: Verifies two independent OS processes coordinate via `.atlas19.lock`.
    #[test]
    fn cross_process_atlas19_lock_blocks_second_process() {
        use std::io::{BufRead, BufReader};
        let ws = tempfile::tempdir().unwrap();
        let atlas_dir = ws.path().join("atlas19");
        std::fs::create_dir_all(&atlas_dir).unwrap();
        let lock_path = atlas_dir.join(".atlas19.lock");

        let exe = std::env::current_exe().expect("test binary path");
        let mut child = std::process::Command::new(&exe)
            .args([
                "--exact",
                "api::tests::cross_process_lock_holder_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("WF_HOLD_LOCK_PATH", &lock_path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn lock holder process");

        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).expect("read child stdout");
            assert!(n > 0, "Child exited before signaling LOCKED");
            if line.trim() == "LOCKED" {
                break;
            }
        }

        // While child OS process holds exclusive lock, parent's shared read AND exclusive write MUST return 409 Conflict!
        let r_err = super::Atlas19ReadGuard::try_acquire(ws.path())
            .err()
            .expect("Read guard must be blocked by another process holding exclusive lock");
        assert_eq!(r_err.0, axum::http::StatusCode::CONFLICT);
        let w_err = super::Atlas19WriteGuard::try_acquire(ws.path())
            .err()
            .expect("Write guard must be blocked by another process holding exclusive lock");
        assert_eq!(w_err.0, axum::http::StatusCode::CONFLICT);

        // Close child stdin -> child unlocks and exits -> parent can now acquire exclusive lock cleanly!
        drop(child.stdin.take());
        let status = child.wait().expect("wait child");
        assert!(status.success());
        let _w_ok = super::Atlas19WriteGuard::try_acquire(ws.path())
            .expect("Write guard must succeed once child process releases OS lock");

        // P3-P1-04: Also verify cross-process OS contention for ProjectOsLock AND DestinationInstallOsLock!
        let proj_locks = ws.path().join("projects").join(".locks");
        std::fs::create_dir_all(&proj_locks).unwrap();
        let proj_lock_path =
            proj_locks.join(format!("{}.lock", super::active_build_key("demo_proj")));
        let mut child_proj = std::process::Command::new(&exe)
            .args([
                "--exact",
                "api::tests::cross_process_lock_holder_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("WF_HOLD_LOCK_PATH", &proj_lock_path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn project lock holder");
        let mut rdr_p = BufReader::new(child_proj.stdout.take().unwrap());
        loop {
            line.clear();
            let n = rdr_p.read_line(&mut line).unwrap();
            assert!(n > 0);
            if line.trim() == "LOCKED" {
                break;
            }
        }
        let builds_map: std::sync::Arc<
            std::sync::Mutex<
                std::collections::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicBool>>,
            >,
        > = Default::default();
        let p_err = super::ActiveBuildGuard::try_acquire(
            &builds_map,
            ws.path(),
            "demo_proj",
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            "busy".to_string(),
        )
        .err()
        .expect("ActiveBuildGuard must reject project locked by another process");
        assert_eq!(p_err.0, axum::http::StatusCode::CONFLICT);
        drop(child_proj.stdin.take());
        assert!(child_proj.wait().unwrap().success());
        let _p_ok = super::ActiveBuildGuard::try_acquire(
            &builds_map,
            ws.path(),
            "demo_proj",
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            "busy".to_string(),
        )
        .expect("ActiveBuildGuard must succeed after child unlocks");

        let docs_tmp = tempfile::tempdir().unwrap();
        let game_home = docs_tmp.path().join("Euro Truck Simulator 2");
        std::fs::create_dir_all(&game_home).unwrap();
        let dest_lock_path = game_home.join(".worldforge_install.lock");
        let mut child_dest = std::process::Command::new(&exe)
            .args([
                "--exact",
                "api::tests::cross_process_lock_holder_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("WF_HOLD_LOCK_PATH", &dest_lock_path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn dest lock holder");
        let mut rdr_d = BufReader::new(child_dest.stdout.take().unwrap());
        loop {
            line.clear();
            let n = rdr_d.read_line(&mut line).unwrap();
            assert!(n > 0);
            if line.trim() == "LOCKED" {
                break;
            }
        }
        let d_err = super::DestinationInstallOsLock::try_acquire(docs_tmp.path(), &game_home)
            .err()
            .expect("DestinationInstallOsLock must reject game folder locked by another process");
        assert_eq!(d_err.0, axum::http::StatusCode::CONFLICT);
        drop(child_dest.stdin.take());
        assert!(child_dest.wait().unwrap().success());
        let _d_ok = super::DestinationInstallOsLock::try_acquire(docs_tmp.path(), &game_home)
            .expect("DestinationInstallOsLock must succeed after child unlocks");
    }

    /// P3-P1-01 & Pass-4 Regression A: Exercises the ACTUAL production transaction coordinator
    /// (`promote_and_commit_atlas19_install_sync`) across 4 post-promotion failure modes WITHOUT manually
    /// calling archive rollback, asserting byte-identical restoration of every archive AND regular
    /// `profile.sii` / `profile.bak.sii` files!
    #[test]
    fn post_promotion_profile_failures_roll_back_archives_and_profile_backups() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("mod");
        let profiles_dir = tmp.path().join("profiles");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(&profiles_dir).unwrap();

        // Pre-existing live Core + Part v1 archives in mod/
        let live_core = mod_dir.join("wf_earth19_core_ets2.scs");
        let live_part = mod_dir.join("wf_earth19_p10_alps_ets2.scs");
        std::fs::write(&live_core, b"OLD-CORE-V1").unwrap();
        std::fs::write(&live_part, b"OLD-PART-V1").unwrap();

        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let new_core = src_dir.join("core_v2.scs");
        let new_part = src_dir.join("part_v2.scs");
        std::fs::write(&new_core, b"NEW-CORE-V2").unwrap();
        std::fs::write(&new_part, b"NEW-PART-V2").unwrap();
        let sha_core = super::compute_file_sha256(&new_core).unwrap();
        let sha_part = super::compute_file_sha256(&new_part).unwrap();

        let stage_only = |nonce: &str| {
            vec![
                super::stage_combo_archive_in_mod_dir(
                    &new_core,
                    &sha_core,
                    &mod_dir,
                    "wf_earth19_core",
                    "ets2",
                    nonce,
                )
                .unwrap(),
                super::stage_combo_archive_in_mod_dir(
                    &new_part,
                    &sha_part,
                    &mod_dir,
                    "wf_earth19_p10_alps",
                    "ets2",
                    nonce,
                )
                .unwrap(),
            ]
        };

        let hex_dir = hex::encode_upper(b"WF_earth19_atlas");
        let prof_dir = profiles_dir.join(&hex_dir);
        let mods = vec!["wf_earth19_core_ets2|Core".to_string()];
        let tags = vec!["10".to_string()];
        let orig_sii = "SiiNunit\n{\nuser_profile : _nameless.wf.earth19 {\n active_mods: 1\n active_mods[0]: \"old|Old\"\n save_time: 100\n}\n}\n";

        // Case 1: New-profile creation fails after archive promotion (target profile_dir blocked by non-empty dir).
        std::fs::create_dir_all(&prof_dir).unwrap();
        std::fs::write(prof_dir.join("blocker.txt"), b"busy").unwrap();
        let mut items1 = stage_only("run1");
        let res1 = super::promote_and_commit_atlas19_install_sync(
            &mut items1,
            "run1",
            true,
            &profiles_dir,
            &prof_dir,
            "WF_earth19_atlas",
            &hex_dir,
            "/map/wf_earth19.mbd",
            "ets2",
            false,
            None,
            &mods,
            &tags,
            1000,
            None,
        );
        assert!(res1.is_err());
        assert_eq!(std::fs::read(&live_core).unwrap(), b"OLD-CORE-V1");
        assert_eq!(std::fs::read(&live_part).unwrap(), b"OLD-PART-V1");
        std::fs::remove_dir_all(&prof_dir).unwrap();

        // Prepare a REAL regular profile.sii file for Cases 2, 3, and 4!
        std::fs::create_dir_all(&prof_dir).unwrap();
        let psii_path = prof_dir.join("profile.sii");
        let bak_path = prof_dir.join("profile.bak.sii");
        std::fs::write(&psii_path, orig_sii.as_bytes()).unwrap();

        // Case 2: Existing-profile backup creation fails after archive promotion (with prior backup present).
        std::fs::write(&bak_path, b"ORIGINAL-BACKUP-V0").unwrap();
        let mut items2 = stage_only("run2");
        let res2 = super::promote_and_commit_atlas19_install_sync(
            &mut items2,
            "run2",
            true,
            &profiles_dir,
            &prof_dir,
            "WF_earth19_atlas",
            &hex_dir,
            "/map/wf_earth19.mbd",
            "ets2",
            true,
            Some(orig_sii),
            &mods,
            &tags,
            2000,
            Some("backup_create"),
        );
        assert!(res2.is_err());
        assert_eq!(std::fs::read(&live_core).unwrap(), b"OLD-CORE-V1");
        assert_eq!(std::fs::read(&live_part).unwrap(), b"OLD-PART-V1");
        assert_eq!(std::fs::read(&psii_path).unwrap(), orig_sii.as_bytes());
        assert_eq!(std::fs::read(&bak_path).unwrap(), b"ORIGINAL-BACKUP-V0");

        // Case 3: Final profile.sii replacement fails when NO prior profile.bak.sii existed ->
        // production rollback MUST restore both archives, keep regular profile.sii byte-identical,
        // AND remove the newly created profile.bak.sii!
        std::fs::remove_file(&bak_path).unwrap();
        let mut items3 = stage_only("run3");
        let res3 = super::promote_and_commit_atlas19_install_sync(
            &mut items3,
            "run3",
            true,
            &profiles_dir,
            &prof_dir,
            "WF_earth19_atlas",
            &hex_dir,
            "/map/wf_earth19.mbd",
            "ets2",
            true,
            Some(orig_sii),
            &mods,
            &tags,
            3000,
            Some("profile_replace"),
        );
        assert!(res3.is_err());
        assert_eq!(std::fs::read(&live_core).unwrap(), b"OLD-CORE-V1");
        assert_eq!(std::fs::read(&live_part).unwrap(), b"OLD-PART-V1");
        assert_eq!(std::fs::read(&psii_path).unwrap(), orig_sii.as_bytes());
        assert!(
            !bak_path.exists(),
            "Failed first refresh must not leave an orphaned profile.bak.sii behind"
        );

        // Case 4: Final profile.sii replacement fails WITH a pre-existing profile.bak.sii ->
        // production rollback MUST restore both archives, keep regular profile.sii byte-identical,
        // AND restore original profile.bak.sii byte-identically!
        std::fs::write(&bak_path, b"ORIGINAL-BACKUP-V0").unwrap();
        let mut items4 = stage_only("run4");
        let res4 = super::promote_and_commit_atlas19_install_sync(
            &mut items4,
            "run4",
            true,
            &profiles_dir,
            &prof_dir,
            "WF_earth19_atlas",
            &hex_dir,
            "/map/wf_earth19.mbd",
            "ets2",
            true,
            Some(orig_sii),
            &mods,
            &tags,
            4000,
            Some("profile_replace"),
        );
        assert!(res4.is_err());
        assert_eq!(std::fs::read(&live_core).unwrap(), b"OLD-CORE-V1");
        assert_eq!(std::fs::read(&live_part).unwrap(), b"OLD-PART-V1");
        assert_eq!(std::fs::read(&psii_path).unwrap(), orig_sii.as_bytes());
        assert_eq!(
            std::fs::read(&bak_path).unwrap(),
            b"ORIGINAL-BACKUP-V0",
            "Pre-existing profile.bak.sii must be restored byte-identically on failed refresh"
        );
    }

    /// P3-P2-02 & Pass-4 Regression B: Two permutations of the exact same 11-part registry (>10 parts
    /// so the cyclic ferry ring is active!) MUST yield identical canonical manifest part order,
    /// identical fingerprint, identical global spawn part, and identical ferry-ring endpoints!
    #[test]
    fn canonical_core_manifest_and_fingerprint_invariant_across_11_part_permutations() {
        let make_part = |idx: usize| {
            let tag = format!("{:02}", 10 + idx);
            crate::atlas19::Atlas19PartRecord {
                part_tag: tag.clone(),
                project_id: format!("proj_{tag}"),
                slug: format!("r{tag}"),
                label: format!("Region {tag}"),
                continent: "Europe".to_string(),
                catalog_slug: None,
                legacy_catalog_slug: None,
                game_target: "ets2".to_string(),
                sector_offset_x: (idx as i32) * 20,
                sector_offset_z: (idx as i32) * 10,
                local_tile_bounds: [0, 0, 0, 0],
                padded_sector_box: [
                    (idx as i32) * 20 - 1,
                    (idx as i32) * 20 + 1,
                    (idx as i32) * 10 - 1,
                    (idx as i32) * 10 + 1,
                ],
                emitted_sectors: vec![[idx as i32, 0]],
                gateway_ferry_token: format!("p{tag}_gw"),
                gateway_ferry_name: format!("Port {tag}"),
                archive_name: format!("wf_earth19_p{tag}_r{tag}_ets2.scs"),
                archive_path: format!("/tmp/p{tag}.scs"),
                archive_sha256: format!("{:064x}", idx + 1),
                archive_bytes: 1024,
                package_version: format!("0.15.0-wf.{:08x}", idx + 1),
                road_count: 100,
                building_count: 500,
                origin_lat: 10.0 + idx as f64,
                origin_lon: 20.0 + idx as f64,
                bounds_min_x: 0.0,
                bounds_max_x: 4000.0,
                bounds_min_z: 0.0,
                bounds_max_z: 4000.0,
                spawn_position: [1000.0 + idx as f32, 10.0, 2000.0],
                spawn_rotation: [0.0, 0.0, 0.0, 1.0],
                enabled: true,
                updated_at_unix: 1000 + idx as u64,
            }
        };
        let perm_a: Vec<_> = [7, 2, 10, 0, 5, 9, 1, 8, 3, 6, 4]
            .into_iter()
            .map(make_part)
            .collect();
        let perm_b: Vec<_> = (0..11).rev().map(make_part).collect();

        let (parts_a, manifest_a, fp_a) =
            super::build_canonical_core_manifest_and_fingerprint(&perm_a, "ets2");
        let (parts_b, manifest_b, fp_b) =
            super::build_canonical_core_manifest_and_fingerprint(&perm_b, "ets2");

        assert_eq!(parts_a.len(), 11);
        assert_eq!(parts_b.len(), 11);
        assert_eq!(manifest_a, manifest_b);
        assert_eq!(fp_a, fp_b);
        // Spawn selection uses parts[0] -> must be identical ("10")
        assert_eq!(parts_a[0].part_tag, "10");
        assert_eq!(parts_a[0].spawn_position, parts_b[0].spawn_position);
        // Production >10-part topology (ScsMapBuilder.cs:2414-2424): cyclic successor `(i + 1) % n`
        // plus the 4 geographically nearest neighbors by Haversine distance in canonical manifest order.
        let haversine_km = |lat1: f64, lon1: f64, lat2: f64, lon2: f64| -> f64 {
            let dlat = (lat2 - lat1).to_radians();
            let dlon = (lon2 - lon1).to_radians();
            let a = (dlat / 2.0).sin().powi(2)
                + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
            6371.0 * 2.0 * a.sqrt().atan2((1.0 - a).sqrt())
        };
        let ferry_links = |ps: &[&crate::atlas19::Atlas19PartRecord]| -> Vec<(String, String)> {
            let n = ps.len();
            let mut out = Vec::new();
            for i in 0..n {
                out.push((
                    ps[i].gateway_ferry_token.clone(),
                    ps[(i + 1) % n].gateway_ferry_token.clone(),
                ));
                let mut others: Vec<(f64, usize)> = (0..n)
                    .filter(|&j| j != i)
                    .map(|j| {
                        (
                            haversine_km(
                                ps[i].origin_lat,
                                ps[i].origin_lon,
                                ps[j].origin_lat,
                                ps[j].origin_lon,
                            ),
                            j,
                        )
                    })
                    .collect();
                others.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                for (_, j) in others.into_iter().take(4) {
                    out.push((
                        ps[i].gateway_ferry_token.clone(),
                        ps[j].gateway_ferry_token.clone(),
                    ));
                }
            }
            out
        };
        assert_eq!(ferry_links(&parts_a), ferry_links(&parts_b));
    }

    #[test]
    fn career_desktop_brand_tokens_respect_scs_12_char_limit() {
        for game in ["ets2", "ats"] {
            let brand = super::default_career_desktop_brand(game);
            assert!(
                !brand.is_empty() && brand.len() <= 12,
                "SCS SII token '{brand}' for {game} exceeds 12-char limit"
            );
            assert!(
                brand
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "SCS SII token '{brand}' contains invalid token chars"
            );
        }
        assert_eq!(super::default_career_desktop_brand("ets2"), "volvo_fh16");
        assert_eq!(super::default_career_desktop_brand("ats"), "volvo_vnl");
    }
}
