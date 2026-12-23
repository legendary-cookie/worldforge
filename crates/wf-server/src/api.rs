use crate::plugin::{PluginEvent, PluginManifest, PluginRegistry, run_plugin_command};
use axum::extract::{Path, State, ws::WebSocketUpgrade};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use wf_compiler::pipeline::{TileInput, compile_tiles_parallel};
use wf_export_gltf::{GlbExportOptions, LodLevel, export_tile_glb};
use wf_ir::projection::LocalProjector;
use wf_ir::schema::{
    AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
    TileVectors, WorldManifest,
};
use wf_sources::cache::DiskCache;
use wf_sources::elevation::{
    ElevationCascade, FlatZeroProvider, TerrariumHttpProvider, sample_elevation_grid,
};
use wf_sources::enrichers::AttributionCollector;
use wf_sources::osm::fetch_osm_bbox;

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
}

#[derive(Serialize)]
pub struct BuildProjectResponse {
    pub project_id: String,
    pub tiles: Vec<String>,
    pub road_count: usize,
    pub building_count: usize,
    pub used_live_osm: bool,
    pub attribution: Vec<AttributionEntry>,
    pub has_non_commercial: bool,
}

#[derive(Deserialize)]
pub struct ExportRequest {
    pub plugin_id: String,
    pub tile_id: String,
    #[serde(default = "default_dlc_mode")]
    pub dlc_mode: String,
    #[serde(default = "default_perf_tier")]
    pub perf_tier: String,
}

fn default_dlc_mode() -> String {
    "base".to_string()
}

fn default_perf_tier() -> String {
    "balanced".to_string()
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
}

pub fn build_router(state: AppState) -> Router {
    let ui_dist = state.ui_dist_dir.clone();
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", post(create_project))
        .route("/api/projects/{id}/build", post(build_project))
        .route("/api/projects/{id}/export", post(export_project))
        .route("/api/projects/{id}/open-export", post(open_export_folder))
        .route(
            "/api/projects/{id}/tiles/{tile_id}/preview.glb",
            get(preview_glb),
        )
        .route("/api/jobs/{job_id}/ws", get(job_ws))
        .layer(CorsLayer::permissive())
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

async fn list_plugins(State(state): State<AppState>) -> Json<Vec<PluginManifest>> {
    Json(state.registry.list().into_iter().cloned().collect())
}

async fn probe_plugin(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<PluginEvent>, StatusCode> {
    if !is_safe_segment(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let plugin = state.registry.get(&id).ok_or(StatusCode::NOT_FOUND)?;
    let ev =
        run_plugin_command(plugin, "probe", &[]).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
) -> Result<Json<BuildProjectResponse>, StatusCode> {
    if !is_safe_segment(&id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _ = state.progress_tx.send(format!("Starting build for {id}"));

    let mut collector = AttributionCollector::for_preset(req.preset);
    if req.include_non_commercial {
        collector.add_optional("FABDEM", "CC BY-NC-SA 4.0", true);
        collector.add_optional("EOX Sentinel-2 Cloudless", "CC BY-NC-SA 4.0", true);
    }
    let attribution = collector.entries();
    let has_non_commercial = attribution.iter().any(|a| a.non_commercial);

    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let tile_id = "t+0000+0000".to_string();
    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: req.origin_lat,
        origin_lon: req.origin_lon,
        scale: req.scale,
        preset: req.preset,
        tile_size_m: 4000.0,
        tiles: vec![tile_id.clone()],
        attribution: attribution.clone(),
    };

    let tile_dir = ir_root.join("tiles").join(&tile_id);
    if tile_dir.exists() {
        let _ = std::fs::remove_dir_all(&tile_dir);
    }

    let mut used_live_osm = false;
    let (rasters, vectors) = if req.offline_demo {
        let _ = state
            .progress_tx
            .send("Generating offline demo 4km x 4km tile...".to_string());
        build_demo_tile_data()
    } else {
        let _ = state
            .progress_tx
            .send("Fetching OSM + Terrarium DEM...".to_string());
        let cache = DiskCache::new(state.workspace_root.join("http_cache"));
        let proj = LocalProjector::new(req.origin_lat, req.origin_lon);
        let dlat = 4000.0 / 111_320.0;
        let dlon = dlat / req.origin_lat.to_radians().cos().max(0.1);
        let mut vectors = match fetch_osm_bbox(
            req.origin_lat,
            req.origin_lon,
            req.origin_lat + dlat,
            req.origin_lon + dlon,
            &cache,
            &proj,
        )
        .await
        {
            Ok(v) => {
                used_live_osm = true;
                v
            }
            Err(_) => build_demo_tile_data().1,
        };

        let origin_lat = req.origin_lat;
        let origin_lon = req.origin_lon;
        let elevation_m = tokio::task::spawn_blocking(move || {
            let cascade = ElevationCascade::new(vec![
                Box::new(TerrariumHttpProvider::new(cache, 12)),
                Box::new(FlatZeroProvider),
            ]);
            sample_elevation_grid(&cascade, origin_lat, origin_lon, 32, 32, 4000.0)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

        for road in &mut vectors.roads {
            for pt in &mut road.points_xyz {
                pt[1] = sample_grid_elev(&elevation_m, 32, 32, 4000.0, pt[0], pt[2]);
            }
        }

        let rasters = TileRasters {
            width: 32,
            height: 32,
            elevation_m,
            landcover: vec![1; 32 * 32],
            canopy_m: vec![6; 32 * 32],
            environment_rgba: vec![128; 32 * 32 * 4],
        };
        (rasters, vectors)
    };

    let road_count = vectors.roads.len();
    let building_count = vectors.buildings.len();

    let _ = state
        .progress_tx
        .send("Compiling World IR (smoothing, junctions, buildings)...".to_string());
    compile_tiles_parallel(
        &ir_root,
        &manifest,
        vec![TileInput {
            tile_id: tile_id.clone(),
            rasters,
            vectors,
        }],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let _ = state.progress_tx.send(format!("Build complete for {id}"));
    Ok(Json(BuildProjectResponse {
        project_id: id,
        tiles: vec![tile_id],
        road_count,
        building_count,
        used_live_osm,
        attribution,
        has_non_commercial,
    }))
}

fn sample_grid_elev(elev: &[f32], w: u32, h: u32, tile_size_m: f64, x: f64, z: f64) -> f64 {
    if elev.is_empty() || w == 0 || h == 0 {
        return 0.0;
    }
    let px = ((x / tile_size_m) * f64::from(w - 1)).clamp(0.0, f64::from(w - 1)) as usize;
    let py = ((z / tile_size_m) * f64::from(h - 1)).clamp(0.0, f64::from(h - 1)) as usize;
    f64::from(elev[py * (w as usize) + px])
}

fn build_demo_tile_data() -> (TileRasters, TileVectors) {
    let w = 16u32;
    let h = 16u32;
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
) -> Result<Json<PluginEvent>, StatusCode> {
    if !is_safe_segment(&id)
        || !is_safe_segment(&req.plugin_id)
        || !is_safe_segment(&req.tile_id)
        || !is_safe_segment(&req.dlc_mode)
        || !is_safe_segment(&req.perf_tier)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let plugin = state
        .registry
        .get(&req.plugin_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    let ir_root = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("ir/v1");
    let export_dir = state
        .workspace_root
        .join("projects")
        .join(&id)
        .join("export");

    if plugin.executable == "builtin" {
        let out_glb = export_dir.join(format!("{}.glb", req.tile_id));
        export_tile_glb(
            &ir_root,
            &req.tile_id,
            &out_glb,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        return Ok(Json(PluginEvent {
            status: "ok".to_string(),
            message: format!("exported {}", req.tile_id),
            data: Some(serde_json::json!({ "path": out_glb })),
        }));
    }

    let ir_str = ir_root.to_string_lossy().to_string();
    let out_str = export_dir.to_string_lossy().to_string();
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
        ],
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = run_plugin_command(plugin, "verify", &["--out", &out_str, "--name", &id])
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
