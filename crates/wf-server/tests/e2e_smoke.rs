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

    // Offline demo build + gltf export via HTTP API (Fast vs Ultra produce distinct rasters)
    let export_before_build = client
        .post(format!("http://{addr}/api/projects/unbuilt_proj/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "t+0000+0000"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(export_before_build.status(), reqwest::StatusCode::CONFLICT);

    let beamng_probe: serde_json::Value = client
        .post(format!("http://{addr}/api/plugins/beamng/probe"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        beamng_probe["message"]
            .as_str()
            .unwrap()
            .contains("BeamNG.drive")
    );

    let build_fast: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/demo_fast/build"))
        .json(&serde_json::json!({
            "origin_lat": 52.52,
            "origin_lon": 13.405,
            "scale": "OneToOne",
            "preset": "Fast",
            "include_non_commercial": false,
            "offline_demo": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let build_ultra: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/demo_ultra/build"))
        .json(&serde_json::json!({
            "origin_lat": 52.52,
            "origin_lon": 13.405,
            "scale": "OneToOne",
            "preset": "Ultra",
            "include_non_commercial": false,
            "offline_demo": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(build_ultra["dem_resolution"].as_u64() > build_fast["dem_resolution"].as_u64());

    // Installing ATS without an ATS export MUST return 404 (never copy ETS2)
    let ats_missing = client
        .post(format!(
            "http://{addr}/api/projects/demo_fast/install-ets2?game=ats"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(ats_missing.status(), reqwest::StatusCode::NOT_FOUND);

    // Corrupted/truncated archive MUST be rejected with 409 Conflict (never installed!)
    let exp_dir = ws_root.join("projects/corrupt_proj/export");
    std::fs::create_dir_all(&exp_dir).unwrap();
    let scs_file = exp_dir.join("corrupt_proj_ets2.scs");
    let mut fake_zip = b"PK\x03\x04".to_vec();
    fake_zip.extend_from_slice(&[0xAB; 96]); // 100-byte truncated archive
    std::fs::write(&scs_file, &fake_zip).unwrap();
    // Missing metadata receipt -> MUST return 409 Conflict
    let no_meta = client
        .post(format!(
            "http://{addr}/api/projects/corrupt_proj/install-ets2?game=ets2"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(no_meta.status(), reqwest::StatusCode::CONFLICT);
    // Receipt with original SHA-256 that doesn't match truncated 100-byte file -> MUST return 409 Conflict
    std::fs::write(
        exp_dir.join("corrupt_proj_ets2.scs.meta.json"),
        serde_json::json!({
            "project_id": "corrupt_proj",
            "game_target": "ets2",
            "dlc_mode": "base",
            "perf_tier": "balanced",
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000"
        })
        .to_string(),
    )
    .unwrap();
    let bad_sha = client
        .post(format!(
            "http://{addr}/api/projects/corrupt_proj/install-ets2?game=ets2&dlc_mode=base&perf_tier=balanced"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sha.status(), reqwest::StatusCode::CONFLICT);

    let export_resp = client
        .post(format!("http://{addr}/api/projects/demo_fast/export"))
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
            .join("projects/demo_fast/export/t+0000+0000.glb")
            .exists()
    );
}
