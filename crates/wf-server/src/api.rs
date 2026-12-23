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
use wf_export_gltf::{GlbExportOptions, LodLevel, export_tile_glb};

#[derive(Clone)]
pub struct AppState {
    pub workspace_root: PathBuf,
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
pub struct ExportRequest {
    pub plugin_id: String,
    pub tile_id: String,
}

fn is_safe_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", post(create_project))
        .route("/api/projects/{id}/export", post(export_project))
        .route(
            "/api/projects/{id}/tiles/{tile_id}/preview.glb",
            get(preview_glb),
        )
        .route("/api/jobs/{job_id}/ws", get(job_ws))
        .layer(CorsLayer::permissive())
        .with_state(state)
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

async fn export_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ExportRequest>,
) -> Result<Json<PluginEvent>, StatusCode> {
    if !is_safe_segment(&id) || !is_safe_segment(&req.plugin_id) || !is_safe_segment(&req.tile_id) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let plugin = state
        .registry
        .get(&req.plugin_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    if plugin.executable == "builtin" {
        let ir_root = state
            .workspace_root
            .join("projects")
            .join(&id)
            .join("ir/v1");
        let out_glb = state
            .workspace_root
            .join("projects")
            .join(&id)
            .join("export")
            .join(format!("{}.glb", req.tile_id));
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
        }));
    }
    let ev =
        run_plugin_command(plugin, "export", &[]).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(ev))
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
