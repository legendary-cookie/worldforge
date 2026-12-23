use gltf::Gltf;
use std::sync::Arc;
use tempfile::tempdir;
use tokio::sync::broadcast;
use wf_compiler::pipeline::{TileInput, compile_tiles_parallel};
use wf_ir::schema::{
    AttributionEntry, DataPreset, RoadFeature, ScaleMode, TileRasters, TileVectors, WorldManifest,
};
use wf_server::api::{AppState, build_router};
use wf_server::plugin::PluginRegistry;

#[tokio::test]
async fn live_server_serves_compiled_tile_glb_and_attribution() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ir_root = ws_root.join("projects/demo/ir/v1");

    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: 52.52,
        origin_lon: 13.405,
        scale: ScaleMode::OneToOne,
        preset: DataPreset::Balanced,
        tile_size_m: 4000.0,
        tiles: vec!["t+0000+0000".to_string()],
        attribution: vec![AttributionEntry {
            dataset: "OpenStreetMap".to_string(),
            license: "ODbL".to_string(),
            non_commercial: false,
        }],
    };
    let inputs = vec![TileInput {
        tile_id: "t+0000+0000".to_string(),
        rasters: TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![12.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![8; 16],
            environment_rgba: vec![128; 64],
        },
        vectors: TileVectors {
            roads: vec![RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[0.0, 12.0, 0.0], [500.0, 12.0, 0.0]],
            }],
            ..Default::default()
        },
    }];
    compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();

    let (progress_tx, _) = broadcast::channel(16);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ws_root.join("studio-ui/dist"),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });

    let client = reqwest::Client::new();
    let health = client
        .get(format!("http://{addr}/api/health"))
        .send()
        .await
        .unwrap();
    assert!(health.status().is_success());

    let plugins = client
        .get(format!("http://{addr}/api/plugins"))
        .send()
        .await
        .unwrap();
    assert!(plugins.status().is_success());

    let probe = client
        .post(format!("http://{addr}/api/plugins/gltf/probe"))
        .send()
        .await
        .unwrap();
    assert!(probe.status().is_success());

    let glb_resp = client
        .get(format!(
            "http://{addr}/api/projects/demo/tiles/t+0000+0000/preview.glb"
        ))
        .send()
        .await
        .unwrap();
    assert!(glb_resp.status().is_success());
    assert_eq!(
        glb_resp.headers().get("content-type").unwrap(),
        "model/gltf-binary"
    );
    let bytes = glb_resp.bytes().await.unwrap();
    let parsed = Gltf::from_slice(&bytes).unwrap();
    assert!(!parsed.meshes().collect::<Vec<_>>().is_empty());
    assert!(
        ws_root
            .join("projects/demo/preview/ATTRIBUTION.txt")
            .exists()
    );

    // Path traversal guard check
    let bad = client
        .get(format!(
            "http://{addr}/api/projects/..%2Fetc/tiles/t+0000+0000/preview.glb"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);

    // Live build + gltf export via HTTP API
    let build_resp = client
        .post(format!("http://{addr}/api/projects/demo_http/build"))
        .json(&serde_json::json!({
            "origin_lat": 52.52,
            "origin_lon": 13.405,
            "scale": "OneToOne",
            "preset": "Balanced",
            "include_non_commercial": false,
            "offline_demo": true
        }))
        .send()
        .await
        .unwrap();
    assert!(build_resp.status().is_success());

    let export_resp = client
        .post(format!("http://{addr}/api/projects/demo_http/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "t+0000+0000"
        }))
        .send()
        .await
        .unwrap();
    assert!(export_resp.status().is_success());
    assert!(
        ws_root
            .join("projects/demo_http/export/t+0000+0000.glb")
            .exists()
    );
}
