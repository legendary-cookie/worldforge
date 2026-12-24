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
        origin_sw_lat: Some(52.50),
        origin_sw_lon: Some(13.38),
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
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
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

    // Invalid game_target must be rejected with 400 Bad Request
    let bad_game = client
        .post(format!(
            "http://{addr}/api/projects/demo_fast/install-ets2?game=invalid_sim"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_game.status(), reqwest::StatusCode::BAD_REQUEST);

    // Supported Geofabrik countries endpoint returns valid array
    let supported: Vec<String> = client
        .get(format!("http://{addr}/api/sources/geofabrik/supported"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(supported.contains(&"CH".to_string()));
    assert!(supported.contains(&"US".to_string()));
}

#[tokio::test]
async fn auth_token_protects_post_and_ws_and_injects_meta() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ui_dir = ws_root.join("studio-ui/dist");
    std::fs::create_dir_all(&ui_dir).unwrap();
    std::fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><html><head><title>WF</title></head><body>ok</body></html>",
    )
    .unwrap();

    let token = wf_server::api::generate_session_token();
    assert_eq!(token.len(), 64);

    let (progress_tx, _) = broadcast::channel(16);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ui_dir,
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: Some(token.clone()),
        allowed_origin: Some(format!("http://{addr}")),
        ui_error_html: None,
    };
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });

    let client = reqwest::Client::new();
    // DNS rebinding defense: Host header evil.example.com MUST be rejected with 403 Forbidden
    let rebind = client
        .get(format!("http://{addr}/"))
        .header("Host", "evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(rebind.status(), reqwest::StatusCode::FORBIDDEN);
    let rebind_body = rebind.text().await.unwrap();
    assert!(!rebind_body.contains(&token));

    // Index HTML must inject session token meta tag AND emit real HTTP CSP header
    let html_resp = client.get(format!("http://{addr}/")).send().await.unwrap();
    assert!(html_resp.status().is_success());
    let csp = html_resp
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        csp.contains("default-src 'self'"),
        "missing CSP header: {csp}"
    );
    assert!(
        csp.contains("script-src 'self'"),
        "CSP script-src wrong: {csp}"
    );
    let html = html_resp.text().await.unwrap();
    assert!(html.contains(&format!(r#"<meta name="wf-token" content="{token}" />"#)));

    // POST from disallowed Origin header -> 403 Forbidden
    let bad_origin = client
        .post(format!("http://{addr}/api/plugins/gltf/probe"))
        .header("Origin", "https://attacker.example")
        .header("X-WF-Token", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), reqwest::StatusCode::FORBIDDEN);

    // preview.glb without token -> 401 Unauthorized
    let glb_unauth = client
        .get(format!(
            "http://{addr}/api/projects/demo/tiles/t+0000+0000/preview.glb"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(glb_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // POST without token -> 401
    let no_tok = client
        .post(format!("http://{addr}/api/plugins/gltf/probe"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_tok.status(), reqwest::StatusCode::UNAUTHORIZED);

    // POST with wrong token -> 401
    let bad_tok = client
        .post(format!("http://{addr}/api/plugins/gltf/probe"))
        .header("X-WF-Token", "deadbeef")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tok.status(), reqwest::StatusCode::UNAUTHORIZED);

    // POST with valid token -> 200
    let ok_tok = client
        .post(format!("http://{addr}/api/plugins/gltf/probe"))
        .header("X-WF-Token", &token)
        .send()
        .await
        .unwrap();
    assert!(ok_tok.status().is_success());

    // WS upgrade without valid token -> 401
    let ws_unauth = client
        .get(format!("http://{addr}/api/jobs/default/ws"))
        .send()
        .await
        .unwrap();
    assert_eq!(ws_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn diagnostic_html_served_when_ui_error_set() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let (progress_tx, _) = broadcast::channel(8);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ws_root.join("missing"),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: Some("<h1>UI Missing Diagnostic</h1>".to_string()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });
    let resp = reqwest::get(format!("http://{addr}/")).await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(resp.text().await.unwrap().contains("UI Missing Diagnostic"));
}
