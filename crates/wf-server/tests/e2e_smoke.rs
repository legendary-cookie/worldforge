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
        projection_span_lon_deg: None,
        scale: ScaleMode::OneToOne,
        preset: DataPreset::Balanced,
        tile_size_m: 4000.0,
        tiles: vec!["t+0000+0000".to_string()],
        attribution: vec![AttributionEntry {
            dataset: "OpenStreetMap".to_string(),
            license: "ODbL".to_string(),
            non_commercial: false,
        }],
        build_generation_id: None,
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
                ..Default::default()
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
        active_builds: Default::default(),
        documents_dir_override: None,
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

    // Offline demo at 1:19 scale MUST preserve road span across tile (not shrink to 180m)
    let build_19: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/demo_19/build"))
        .json(&serde_json::json!({
            "origin_lat": 47.16,
            "origin_lon": 9.55,
            "scale": "OneToNineteen",
            "preset": "Balanced",
            "include_non_commercial": false,
            "offline_demo": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(build_19["road_count"].as_u64().unwrap() >= 2);
    let vecs_19 =
        wf_ir::io::read_tile_vectors(&ws_root.join("projects/demo_19/ir/v1/tiles/t+0000+0000"))
            .unwrap();
    let max_road_x = vecs_19
        .roads
        .iter()
        .flat_map(|r| r.points_xyz.iter().map(|p| p[0]))
        .fold(0.0f64, f64::max);
    assert!(
        max_road_x > 3000.0,
        "1:19 offline demo road must span >3000m across tile, got {max_road_x}"
    );

    // GET /api/projects lists built projects
    let projects: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(projects.iter().any(|p| p["id"] == "demo_19"));

    // GET /api/projects/{id}/preview-world.glb serves valid stitched GLB
    let world_glb_resp = client
        .get(format!(
            "http://{addr}/api/projects/demo_19/preview-world.glb"
        ))
        .send()
        .await
        .unwrap();
    assert!(world_glb_resp.status().is_success());
    let world_glb_bytes = world_glb_resp.bytes().await.unwrap();
    let world_gltf = Gltf::from_slice(&world_glb_bytes).unwrap();
    assert!(world_gltf.nodes().any(|n| n.name() == Some("terrain")));

    // Cancel on idle project returns 404
    let cancel_idle = client
        .post(format!("http://{addr}/api/projects/demo_19/cancel"))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_idle.status(), reqwest::StatusCode::NOT_FOUND);

    // export-haulpack emits valid HaulPack manifest when .scs.meta.json exists
    let hp_dir = ws_root.join("projects/hp_proj/export");
    std::fs::create_dir_all(&hp_dir).unwrap();
    std::fs::write(
        hp_dir.join("hp_proj_ets2.scs.meta.json"),
        serde_json::json!({
            "project_id": "hp_proj",
            "game_target": "ets2",
            "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        })
        .to_string(),
    )
    .unwrap();
    let hp_resp: serde_json::Value = client
        .post(format!(
            "http://{addr}/api/projects/hp_proj/export-haulpack?game=ets2"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hp_resp["status"], "ok");
    assert_eq!(hp_resp["data"]["package_id"], "hp_proj_ets2");
    assert!(
        hp_resp["data"]["json"]
            .as_str()
            .unwrap()
            .contains("sha256:aaaa")
    );
    assert_eq!(
        hp_resp["data"]["manifest"]["items"][0]["packageId"],
        "hp_proj_ets2"
    );
    assert_eq!(hp_resp["data"]["manifest"]["items"][0]["enabled"], true);
    assert_eq!(
        hp_resp["data"]["manifest"]["items"][0]["contentFingerprint"],
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert!(hp_dir.join("hp_proj_ets2.haulpack.json").is_file());

    // DELETE /api/projects/{id} removes project folder cleanly
    let del_resp = client
        .delete(format!("http://{addr}/api/projects/demo_19"))
        .send()
        .await
        .unwrap();
    assert!(del_resp.status().is_success());
    assert!(!ws_root.join("projects/demo_19").exists());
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
        active_builds: Default::default(),
        documents_dir_override: None,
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
    assert!(
        csp.contains("https://*.openfreemap.org"),
        "CSP missing *.openfreemap.org: {csp}"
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

    // WS upgrade with disallowed Origin -> 403
    let ws_bad_origin = client
        .get(format!("http://{addr}/api/jobs/default/ws?token={token}"))
        .header("Origin", "https://attacker.example")
        .send()
        .await
        .unwrap();
    assert_eq!(ws_bad_origin.status(), reqwest::StatusCode::FORBIDDEN);

    // DELETE without token -> 401
    let del_unauth = client
        .delete(format!("http://{addr}/api/projects/demo"))
        .send()
        .await
        .unwrap();
    assert_eq!(del_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // POST /api/app/update-install without token -> 401
    let upd_unauth = client
        .post(format!("http://{addr}/api/app/update-install"))
        .send()
        .await
        .unwrap();
    assert_eq!(upd_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // preview-world.glb without token -> 401
    let world_unauth = client
        .get(format!("http://{addr}/api/projects/demo/preview-world.glb"))
        .send()
        .await
        .unwrap();
    assert_eq!(world_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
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
        active_builds: Default::default(),
        documents_dir_override: None,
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

#[tokio::test]
async fn delete_project_rejects_reparse_and_respects_active_build_lock() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let projects_root = ws_root.join("projects");
    std::fs::create_dir_all(&projects_root).unwrap();

    // Real project that can be safely deleted
    let real_proj = projects_root.join("realproj");
    std::fs::create_dir_all(&real_proj).unwrap();
    std::fs::write(real_proj.join("marker.txt"), "ok").unwrap();

    // Victim directory outside projects_root
    let victim = dir.path().join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("secret.txt"), "keep").unwrap();

    // Junction / symlink alias inside projects_root pointing to victim
    let alias_proj = projects_root.join("aliasproj");
    #[cfg(windows)]
    let alias_created = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &alias_proj.to_string_lossy(),
            &victim.to_string_lossy(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(unix)]
    let alias_created = std::os::unix::fs::symlink(&victim, &alias_proj).is_ok();

    let (progress_tx, _) = broadcast::channel(8);
    let active_builds: Arc<
        std::sync::Mutex<std::collections::HashMap<String, Arc<std::sync::atomic::AtomicBool>>>,
    > = Default::default();
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ws_root.join("missing"),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: active_builds.clone(),
        documents_dir_override: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });
    let client = reqwest::Client::new();

    if alias_created {
        let resp = client
            .delete(format!("http://{addr}/api/projects/aliasproj"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "deleting symlink/junction alias must fail with 400"
        );
        assert!(
            victim.join("secret.txt").exists(),
            "victim directory contents must survive rejected delete"
        );
    }

    // Active build lock (normalized lowercase on Windows) must reject delete with 409
    let lock_key = if cfg!(windows) {
        "realproj".to_string()
    } else {
        "RealProj".to_string()
    };
    active_builds.lock().unwrap().insert(
        lock_key.clone(),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    let target_name = "RealProj";
    let conflict = client
        .delete(format!("http://{addr}/api/projects/{target_name}"))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), reqwest::StatusCode::CONFLICT);
    assert!(real_proj.exists());
    active_builds.lock().unwrap().remove(&lock_key);

    // Safe delete now succeeds
    let ok = client
        .delete(format!("http://{addr}/api/projects/realproj"))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    assert!(!real_proj.exists());
}

#[tokio::test]
async fn export_supports_minecraft_scale_and_stitched_gltf_all_sectors() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ir_root = ws_root.join("projects/demo/ir/v1");
    let tiles = vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()];
    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: 52.52,
        origin_lon: 13.405,
        origin_sw_lat: None,
        origin_sw_lon: None,
        projection_span_lon_deg: None,
        scale: ScaleMode::OneToOne,
        preset: DataPreset::Balanced,
        tile_size_m: 4000.0,
        tiles: tiles.clone(),
        attribution: vec![],
        build_generation_id: None,
    };
    let inputs = tiles
        .iter()
        .map(|tid| TileInput {
            tile_id: tid.clone(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![10.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![0; 16],
                environment_rgba: vec![120; 64],
            },
            vectors: TileVectors::default(),
        })
        .collect();
    compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();

    let (progress_tx, _) = broadcast::channel(8);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ws_root.join("missing"),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Default::default(),
        documents_dir_override: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });
    let client = reqwest::Client::new();

    // Invalid minecraft_scale -> 400
    let bad = client
        .post(format!("http://{addr}/api/projects/demo/export"))
        .json(&serde_json::json!({
            "plugin_id": "minecraft",
            "tile_id": "__all__",
            "minecraft_scale": 3
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);

    // Valid minecraft_scale=8 -> 200 with requested_meters_per_block=8
    let good_mc = client
        .post(format!("http://{addr}/api/projects/demo/export"))
        .json(&serde_json::json!({
            "plugin_id": "minecraft",
            "tile_id": "__all__",
            "minecraft_scale": 8
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(good_mc.status(), reqwest::StatusCode::OK);
    let mc_body: serde_json::Value = good_mc.json().await.unwrap();
    assert_eq!(mc_body["data"]["requested_meters_per_block"], 8);
    assert!(
        mc_body["data"]["effective_meters_per_block"]
            .as_f64()
            .unwrap()
            > 0.0
    );

    // glTF with tile_id="__all__" -> exports stitched demo_world.glb + ATTRIBUTION.txt
    let good_glb = client
        .post(format!("http://{addr}/api/projects/demo/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "__all__"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(good_glb.status(), reqwest::StatusCode::OK);
    let world_glb = ws_root.join("projects/demo/export/demo_world.glb");
    assert!(world_glb.is_file(), "stitched world GLB must be written");
    assert!(
        ws_root
            .join("projects/demo/export/ATTRIBUTION.txt")
            .is_file()
    );
}

#[tokio::test]
async fn v0110_inspect_point_route_3d_and_standalone_ets2_profile() {
    use sha2::{Digest, Sha256};
    use wf_compiler::pipeline::{TileInput, compile_tiles_parallel};
    use wf_ir::schema::{
        BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters, TileVectors,
        WorldManifest,
    };

    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ir_root = ws_root.join("projects/metro/ir/v1");
    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: 40.7128,
        origin_lon: -74.0060,
        origin_sw_lat: Some(40.7000),
        origin_sw_lon: Some(-74.0200),
        projection_span_lon_deg: Some(0.05),
        scale: ScaleMode::OneToOne,
        preset: DataPreset::Balanced,
        tile_size_m: 4000.0,
        tiles: vec!["t+0000+0000".to_string()],
        attribution: vec![],
        build_generation_id: None,
    };
    let tv = TileVectors {
        roads: vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 4,
            width_m: 14.0,
            speed_kph: 60,
            oneway: false,
            z_layer: 1,
            surface: "asphalt".to_string(),
            name: "Brooklyn Bridge".to_string(),
            route_ref: "I-278".to_string(),
            bridge_structure: "suspension".to_string(),
            points_xyz: vec![[500.0, 12.0, 500.0], [900.0, 12.0, 500.0]],
            ..Default::default()
        }],
        buildings: vec![BuildingFeature {
            id: 2,
            height_m: 120.0,
            min_height_m: 0.0,
            ground_y: 12.0,
            floors: 36,
            roof_shape: "dome".to_string(),
            roof_color: "#888".to_string(),
            material: "glass".to_string(),
            use_kind: "commercial".to_string(),
            landmark: true,
            name: "One World Tower".to_string(),
            address: "285 Fulton Street".to_string(),
            footprint_xy: vec![
                [600.0, 600.0],
                [660.0, 600.0],
                [660.0, 660.0],
                [600.0, 660.0],
            ],
        }],
        ..Default::default()
    };
    compile_tiles_parallel(
        &ir_root,
        &manifest,
        vec![TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![12.0; 16],
                landcover: vec![4; 16],
                canopy_m: vec![0; 16],
                environment_rgba: vec![128; 64],
            },
            vectors: tv,
        }],
    )
    .unwrap();

    // Prepare verified .scs archives + SHA-256 receipts for two long-prefix projects + metro
    for proj_name in ["metro", "long_city_alpha_111111", "long_city_alpha_222222"] {
        let export_dir = ws_root.join(format!("projects/{proj_name}/export"));
        std::fs::create_dir_all(&export_dir).unwrap();
        let fake_zip = format!("PK\x03\x04worldforge-test-{proj_name}").into_bytes();
        let scs_path = export_dir.join(format!("{proj_name}_ets2.scs"));
        std::fs::write(&scs_path, &fake_zip).unwrap();
        let sha = hex::encode(Sha256::digest(&fake_zip));
        std::fs::write(
            export_dir.join(format!("{proj_name}_ets2.scs.meta.json")),
            serde_json::json!({
                "project_id": proj_name,
                "game_target": "ets2",
                "dlc_mode": "base",
                "perf_tier": "balanced",
                "building_budget_per_tile": 1800,
                "sha256": sha
            })
            .to_string(),
        )
        .unwrap();
    }

    let iso_docs = dir.path().join("iso_docs");
    std::fs::create_dir_all(&iso_docs).unwrap();

    let (progress_tx, _) = broadcast::channel(8);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ws_root.join("missing"),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Default::default(),
        documents_dir_override: Some(iso_docs.clone()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });
    let client = reqwest::Client::new();

    // 1. GET /api/projects/metro/inspect-point returns exact building + nearest road metadata,
    //    and rejects unknown tile IDs (404) & out-of-bounds single-tile coordinates (400)!
    let insp: serde_json::Value = client
        .get(format!(
            "http://{addr}/api/projects/metro/inspect-point?x=630&z=630&tile=t%2B0000%2B0000"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp["building"]["name"], "One World Tower");
    assert_eq!(insp["building"]["address"], "285 Fulton Street");
    assert_eq!(insp["building"]["roof_shape"], "dome");
    assert!(insp["lat"].as_f64().is_some());

    let bad_tile = client
        .get(format!(
            "http://{addr}/api/projects/metro/inspect-point?x=630&z=630&tile=t%2B0099%2B0099"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_tile.status(), reqwest::StatusCode::NOT_FOUND);

    let neg_zero_tile = client
        .get(format!(
            "http://{addr}/api/projects/metro/inspect-point?x=630&z=630&tile=t-0000%2B0000"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(neg_zero_tile.status(), reqwest::StatusCode::BAD_REQUEST);

    let oob_click = client
        .get(format!(
            "http://{addr}/api/projects/metro/inspect-point?x=99999&z=630&tile=t%2B0000%2B0000"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(oob_click.status(), reqwest::StatusCode::BAD_REQUEST);

    let insp_road: serde_json::Value = client
        .get(format!(
            "http://{addr}/api/projects/metro/inspect-point?x=700&z=505&tile=t%2B0000%2B0000"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp_road["nearest_road"]["name"], "Brooklyn Bridge");
    assert_eq!(insp_road["nearest_road"]["bridge_structure"], "suspension");

    // 2. GET /api/projects/metro/route-3d falls back to primary road spine when no route_waypoints saved
    let r3d: serde_json::Value = client
        .get(format!(
            "http://{addr}/api/projects/metro/route-3d?tile=t%2B0000%2B0000"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r3d["source"], "road_spine");
    assert!(r3d["points"].as_array().unwrap().len() >= 2);

    // 3. POST /api/projects/{id}/create-ets2-profile:
    //    (a) creates isolated non-Steam-Cloud career profile without env-var mutation (P2-01)
    //    (b) distinguishes two long-prefix projects via SHA-256 suffix (P0-01)
    //    (c) preserves existing career progress on repeat calls (P0-01)
    //    (d) refuses unowned/tampered marker with 409 WITHOUT overwriting existing .scs mod (P0-01 / P1-01)
    let prof_resp = client
        .post(format!(
            "http://{addr}/api/projects/metro/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(prof_resp.status(), reqwest::StatusCode::OK);
    let prof_json: serde_json::Value = prof_resp.json().await.unwrap();
    let prof_dir = std::path::PathBuf::from(prof_json["data"]["profile_dir"].as_str().unwrap());
    assert!(prof_dir.join("profile.sii").is_file());
    assert!(prof_dir.join(".worldforge_profile.json").is_file());
    let sii_text = std::fs::read_to_string(prof_dir.join("profile.sii")).unwrap();
    assert!(sii_text.contains(r#"map_path: "/map/metro.mbd""#));
    assert!(sii_text.contains(r#"active_mods[0]: "metro_ets2|WorldForge (ETS2): metro""#));
    assert!(
        iso_docs
            .join("Euro Truck Simulator 2/mod/metro_ets2.scs")
            .is_file()
    );

    // Simulate career progression in profile.sii and re-run create-ets2-profile -> MUST preserve progress!
    let progressed = sii_text.replace("cached_experience: 0", "cached_experience: 98765");
    std::fs::write(prof_dir.join("profile.sii"), &progressed).unwrap();
    let repeat_resp = client
        .post(format!(
            "http://{addr}/api/projects/metro/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(repeat_resp.status(), reqwest::StatusCode::OK);
    let repeat_json: serde_json::Value = repeat_resp.json().await.unwrap();
    assert_eq!(repeat_json["data"]["preserved_existing"], true);
    assert!(
        std::fs::read_to_string(prof_dir.join("profile.sii"))
            .unwrap()
            .contains("cached_experience: 98765")
    );

    // Two distinct long-prefix projects MUST resolve to distinct profile directories!
    let p1: serde_json::Value = client
        .post(format!(
            "http://{addr}/api/projects/long_city_alpha_111111/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p2: serde_json::Value = client
        .post(format!(
            "http://{addr}/api/projects/long_city_alpha_222222/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(
        p1["data"]["profile_dir"], p2["data"]["profile_dir"],
        "distinct long-prefix projects must never collide on profile directory"
    );

    // Tamper/remove ownership marker + write sentinel into mod file -> 409 Conflict MUST leave mod file UNTOUCHED!
    let mod_file = iso_docs.join("Euro Truck Simulator 2/mod/metro_ets2.scs");
    std::fs::write(&mod_file, b"SENTINEL_UNTOUCHED").unwrap();
    std::fs::remove_file(prof_dir.join(".worldforge_profile.json")).unwrap();
    let clobber_resp = client
        .post(format!(
            "http://{addr}/api/projects/metro/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(clobber_resp.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(&mod_file).unwrap(),
        b"SENTINEL_UNTOUCHED",
        "409 Conflict must NEVER modify an installed .scs mod!"
    );

    // P0-02: Symlink/junction redirected `profiles` directory MUST be rejected with 400 Bad Request!
    let evil_target = dir.path().join("evil_target");
    std::fs::create_dir_all(&evil_target).unwrap();
    let profiles_dir = iso_docs.join("Euro Truck Simulator 2/profiles");
    std::fs::remove_dir_all(&profiles_dir).unwrap();
    #[cfg(windows)]
    let link_ok = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &profiles_dir.to_string_lossy(),
            &evil_target.to_string_lossy(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(unix)]
    let link_ok = std::os::unix::fs::symlink(&evil_target, &profiles_dir).is_ok();
    if link_ok {
        let sym_resp = client
            .post(format!(
                "http://{addr}/api/projects/metro/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(sym_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        assert!(
            std::fs::read_dir(&evil_target).unwrap().next().is_none(),
            "Symlinked profiles directory must never receive any writes!"
        );
        #[cfg(windows)]
        std::fs::remove_dir(&profiles_dir).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(&profiles_dir).unwrap();
    }

    // NEW-P1-01: Concurrent create-ets2-profile requests for the same project MUST serialize cleanly so
    // BOTH the final profile AND the verified installed .scs archive survive intact!
    let conc_export = ws_root.join("projects/metro_conc/export");
    std::fs::create_dir_all(&conc_export).unwrap();
    let conc_zip = b"PK\x03\x04worldforge-concurrent-scs";
    std::fs::write(conc_export.join("metro_conc_ets2.scs"), conc_zip).unwrap();
    let conc_sha = hex::encode(Sha256::digest(conc_zip));
    std::fs::write(
        conc_export.join("metro_conc_ets2.scs.meta.json"),
        serde_json::json!({
            "project_id": "metro_conc",
            "game_target": "ets2",
            "dlc_mode": "base",
            "perf_tier": "balanced",
            "building_budget_per_tile": 1800,
            "sha256": conc_sha
        })
        .to_string(),
    )
    .unwrap();

    let mut handles = Vec::new();
    for _ in 0..6 {
        let c = client.clone();
        let url = format!(
            "http://{addr}/api/projects/metro_conc/create-ets2-profile?game=ets2&dlc_mode=base&perf_tier=balanced&building_budget=1800"
        );
        handles.push(tokio::spawn(
            async move { c.post(url).send().await.unwrap() },
        ));
    }
    let mut final_prof_dir: Option<std::path::PathBuf> = None;
    for h in handles {
        let resp = h.await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let j: serde_json::Value = resp.json().await.unwrap();
        final_prof_dir = Some(std::path::PathBuf::from(
            j["data"]["profile_dir"].as_str().unwrap(),
        ));
    }
    let conc_prof_dir = final_prof_dir.unwrap();
    assert!(conc_prof_dir.join("profile.sii").is_file());
    assert!(conc_prof_dir.join(".worldforge_profile.json").is_file());
    let installed_conc_mod = iso_docs.join("Euro Truck Simulator 2/mod/metro_conc_ets2.scs");
    assert!(
        installed_conc_mod.is_file(),
        "Concurrent profile creation must never delete the installed .scs mod!"
    );
    assert_eq!(std::fs::read(&installed_conc_mod).unwrap(), conc_zip);
}

#[tokio::test]
async fn v0120_boundary_polygon_tiling_macro_scales_and_overpass_cap() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ui_dir = dir.path().join("ui");
    std::fs::create_dir_all(&ui_dir).unwrap();
    std::fs::write(
        ui_dir.join("index.html"),
        "<html><head></head><body>ok</body></html>",
    )
    .unwrap();

    let (progress_tx, _) = broadcast::channel(8);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ui_dir,
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Default::default(),
        documents_dir_override: None,
    };
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();

    // 1. Malformed boundary_geojson must return 400 Bad Request
    let bad_resp = client
        .post(format!("http://{addr}/api/projects/bad_geom/build"))
        .json(&serde_json::json!({
            "origin_lat": 51.0,
            "origin_lon": 10.0,
            "scale": "OneToFifty",
            "preset": "Fast",
            "offline_demo": true,
            "max_tiles": 16,
            "boundary_geojson": { "type": "Point", "coordinates": [10.0, 51.0] }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 2. Live Overpass (> 64 sectors without pbf_path or offline_demo) must return 400 with actionable hint
    let earth_poly = serde_json::json!({
        "type": "MultiPolygon",
        "coordinates": [
            [[[-140.0, 15.0], [-52.0, 15.0], [-52.0, 83.2], [-140.0, 83.2], [-140.0, 15.0]]],
            [[[-10.0, 35.0], [180.0, 35.0], [180.0, 81.3], [-10.0, 81.3], [-10.0, 35.0]]],
            [[[113.0, -44.0], [154.0, -44.0], [154.0, -10.0], [113.0, -10.0], [113.0, -44.0]]]
        ]
    });
    let live_over_resp = client
        .post(format!("http://{addr}/api/projects/earth_live_cap/build"))
        .json(&serde_json::json!({
            "origin_lat": 20.0,
            "origin_lon": 10.0,
            "scale": "OneToTwoHundredFifty",
            "preset": "Fast",
            "offline_demo": false,
            "max_tiles": 512,
            "boundary_geojson": earth_poly,
            "clip_to_boundary": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(live_over_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. Offline Demo build with Full 100% multi-continent coverage (> 64 sectors, reaching Arctic > 81°N!) succeeds end-to-end!
    let earth_demo_resp = client
        .post(format!("http://{addr}/api/projects/earth_macro/build"))
        .json(&serde_json::json!({
            "origin_lat": 20.0,
            "origin_lon": 10.0,
            "scale": "OneToTwoHundredFifty",
            "preset": "Fast",
            "offline_demo": true,
            "max_tiles": 2048,
            "selection_name": "Earth — Full Planet",
            "boundary_geojson": earth_poly,
            "clip_to_boundary": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(earth_demo_resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = earth_demo_resp.json().await.unwrap();
    let tiles = body["tiles"].as_array().unwrap();
    let total_est = body["total_estimated_tiles"].as_u64().unwrap() as usize;
    assert!(
        tiles.len() > 64 && tiles.len() == total_est,
        "Full macro Earth build must cover 100% of land tiles beyond old 64 cap (got {} / {})",
        tiles.len(),
        total_est
    );
    assert!(
        body["built_bbox"].as_array().unwrap()[2].as_f64().unwrap() > 81.0,
        "Full macro Earth build must preserve Arctic Canada/Russia > 81°N"
    );

    // 4. Saved project sidecar persists boundary.geojson & clip/source config (P1-06)
    let projects: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let earth_proj = projects
        .iter()
        .find(|p| p["id"] == "earth_macro")
        .expect("earth_macro project must be listed");
    assert_eq!(earth_proj["has_boundary"], true);
    assert_eq!(earth_proj["clip_to_boundary"], true);
    assert_eq!(earth_proj["offline_demo"], true);
    let saved_boundary_resp = client
        .get(format!("http://{addr}/api/projects/earth_macro/boundary"))
        .send()
        .await
        .unwrap();
    assert_eq!(saved_boundary_resp.status(), reqwest::StatusCode::OK);
    let saved_boundary: serde_json::Value = saved_boundary_resp.json().await.unwrap();
    assert_eq!(saved_boundary["type"], "MultiPolygon");

    // 5. POST /api/atlas/plan-sectors returns authoritative exact plan (P1-01, P1-03)
    let plan_resp: serde_json::Value = client
        .post(format!("http://{addr}/api/atlas/plan-sectors"))
        .json(&serde_json::json!({
            "boundary_geojson": earth_poly,
            "anchor_lat": 20.0,
            "anchor_lon": 10.0,
            "scale": "OneToTwoHundredFifty",
            "max_tiles": 2048
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(plan_resp["is_exact"], true);
    assert_eq!(plan_resp["selected_tiles"], tiles.len());
    assert_eq!(plan_resp["total_land_tiles"], total_est);
    assert!(!plan_resp["preview_rects"].as_array().unwrap().is_empty());

    // 6. Home pin inside polygon hole MUST be rejected early with 422 (P1-08),
    //    while home pin inside polygon works across ALL 7 scales including 1:250 demo without double-scaling!
    let donut_poly = serde_json::json!({
        "type": "Polygon",
        "coordinates": [
            [[10.0, 48.0], [16.0, 48.0], [16.0, 54.0], [10.0, 54.0], [10.0, 48.0]],
            [[12.0, 50.0], [14.0, 50.0], [14.0, 52.0], [12.0, 52.0], [12.0, 50.0]]
        ]
    });
    let hole_pin_resp = client
        .post(format!("http://{addr}/api/projects/hole_pin_err/build"))
        .json(&serde_json::json!({
            "origin_lat": 51.0,
            "origin_lon": 13.0,
            "spawn_lat": 51.0,
            "spawn_lon": 13.0,
            "scale": "OneToTen",
            "preset": "Fast",
            "offline_demo": true,
            "max_tiles": 64,
            "boundary_geojson": donut_poly,
            "clip_to_boundary": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        hole_pin_resp.status(),
        reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        "Home pin inside polygon hole must be rejected early"
    );

    // Test home pin placement on 1:250 macro scale demo (verifying single scale division into 0..4000m!)
    let macro_pin_resp: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/pin_250/build"))
        .json(&serde_json::json!({
            "origin_lat": 51.0,
            "origin_lon": 13.0,
            "spawn_lat": 53.5,
            "spawn_lon": 15.5,
            "spawn_label": "Macro Home",
            "scale": "OneToTwoHundredFifty",
            "preset": "Fast",
            "offline_demo": true,
            "max_tiles": 16,
            "boundary_geojson": donut_poly,
            "clip_to_boundary": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pin_tiles = macro_pin_resp["tiles"].as_array().unwrap();
    let mut found_spawn = None;
    for tid_val in pin_tiles {
        let tid = tid_val.as_str().unwrap();
        let vecs =
            wf_ir::io::read_tile_vectors(&ws_root.join("projects/pin_250/ir/v1/tiles").join(tid))
                .unwrap();
        for p in vecs.props {
            if p.kind == "user_home_spawn" {
                found_spawn = Some((tid.to_string(), p.x, p.z));
            }
        }
    }
    let (_, sx, sz) = found_spawn.expect("user_home_spawn must be injected in 1:250 demo build");
    assert!(
        sx > 100.0 && sx < 3995.0 && sz > 100.0 && sz < 3995.0,
        "1:250 demo home pin must be accurately scaled once inside tile (not shrunk to 8m!), got ({sx}, {sz})"
    );

    // 7. P1-G: Deleting boundary.geojson sidecar from a boundary project MUST flag boundary_missing=true
    //    in GET /api/projects so reopening can NEVER certify stale geometry as fresh!
    std::fs::remove_file(ws_root.join("projects/earth_macro/boundary.geojson")).unwrap();
    let projects_after_del: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let earth_after = projects_after_del
        .iter()
        .find(|p| p["id"] == "earth_macro")
        .unwrap();
    assert_eq!(earth_after["has_boundary"], true);
    assert_eq!(
        earth_after["boundary_missing"], true,
        "Missing boundary sidecar must be explicitly reported"
    );

    // 8. P1-I: DEM allowance exhaustion tracks fallback_samples cleanly
    let dem_cache = wf_sources::cache::DiskCache::new(ws_root.join("dem_test_cache"));
    let rep = tokio::task::spawn_blocking(move || {
        let zero_limit = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(10));
        let cascade = wf_sources::elevation::ElevationCascade::new(vec![
            Box::new(wf_sources::elevation::TerrariumHttpProvider::with_limits(
                dem_cache, 4, zero_limit, 10, // already at limit!
                None,
            )),
            Box::new(wf_sources::elevation::FlatZeroProvider),
        ]);
        let proj_dem = wf_ir::projection::LocalProjector::new(47.0, 8.0);
        wf_sources::elevation::sample_elevation_grid_with_projector_cancellable(
            &cascade, &proj_dem, 0.0, 0.0, 4, 4, 4000.0, None,
        )
        .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(rep.total_samples, 16);
    assert_eq!(
        rep.fallback_samples, 16,
        "Exhausted DEM allowance must report all fallback samples!"
    );

    // 9. v0.13.0: PBF extract catalog exposes Planet Earth, continents, countries + clean cancel endpoint
    let catalog: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/sources/geofabrik/catalog"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(catalog.len() >= 70, "Catalog must include >=70 extracts");
    assert!(
        catalog
            .iter()
            .any(|e| e["key"] == "EARTH" && e["scope"] == "planet")
    );
    assert!(
        catalog
            .iter()
            .any(|e| e["key"] == "EUROPE" && e["scope"] == "continent")
    );
    assert!(
        catalog
            .iter()
            .any(|e| e["key"] == "DE" && e["scope"] == "country")
    );
    let cancel_res = client
        .post(format!("http://{addr}/api/sources/geofabrik/cancel"))
        .json(&serde_json::json!({ "country_code": "DE" }))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_res.status(), reqwest::StatusCode::OK);

    // Invalid or empty country_code must return 400 Bad Request (never cancel all downloads!)
    let bad_cancel = client
        .post(format!("http://{addr}/api/sources/geofabrik/cancel"))
        .json(&serde_json::json!({ "country_code": "INVALID_NO_SUCH" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_cancel.status(), reqwest::StatusCode::BAD_REQUEST);

    let empty_cancel = client
        .post(format!("http://{addr}/api/sources/geofabrik/cancel"))
        .json(&serde_json::json!({ "country_code": "" }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_cancel.status(), reqwest::StatusCode::BAD_REQUEST);

    let cancel_all_res = client
        .post(format!("http://{addr}/api/sources/geofabrik/cancel"))
        .json(&serde_json::json!({ "country_code": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_all_res.status(), reqwest::StatusCode::OK);

    // 10. v0.14.0: Catalog exposes recommended_streams (24 Planet S3, 4 Geofabrik),
    //     discard-partial validates key cleanly, and /api/app/update-check returns current version
    let earth_entry = catalog.iter().find(|e| e["key"] == "EARTH").unwrap();
    let de_entry = catalog.iter().find(|e| e["key"] == "DE").unwrap();
    assert_eq!(earth_entry["recommended_streams"], 24);
    assert_eq!(de_entry["recommended_streams"], 4);

    let bad_discard = client
        .post(format!(
            "http://{addr}/api/sources/geofabrik/discard-partial"
        ))
        .json(&serde_json::json!({ "country_code": "NO_SUCH_KEY" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_discard.status(), reqwest::StatusCode::BAD_REQUEST);

    let ok_discard = client
        .post(format!(
            "http://{addr}/api/sources/geofabrik/discard-partial"
        ))
        .json(&serde_json::json!({ "country_code": "DE" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_discard.status(), reqwest::StatusCode::OK);

    let upd_info: serde_json::Value = client
        .get(format!("http://{addr}/api/app/update-check"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(upd_info["current_version"], env!("CARGO_PKG_VERSION"));
    assert!(upd_info["in_place_supported"].is_boolean());
}

#[tokio::test]
async fn v0150_atlas19_multipart_status_export_verify_and_install() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ui_dir = dir.path().join("ui");
    let iso_docs = dir.path().join("docs");
    std::fs::create_dir_all(&ui_dir).unwrap();
    std::fs::create_dir_all(&iso_docs).unwrap();
    std::fs::write(ui_dir.join("index.html"), "<html><body>ok</body></html>").unwrap();

    // Point registry at the real repo plugins/ directory so the compiled exporter-scs runs end-to-end!
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let plugins_dir = repo_root.join("plugins");

    let (progress_tx, _) = broadcast::channel(32);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ui_dir,
        registry: Arc::new(PluginRegistry::discover(&plugins_dir).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Default::default(),
        documents_dir_override: Some(iso_docs.clone()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });
    let client = reqwest::Client::new();

    // 1. GET /api/atlas19/status returns all 36 curated 1:19 Earth regions
    let st0: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st0["atlas_world"], "wf_earth19");
    assert_eq!(st0["scale"], "OneToNineteen");
    assert_eq!(st0["catalog"].as_array().unwrap().len(), 36);
    assert_eq!(st0["summary"]["built_part_count"], 0);

    // 2. Build a non-1:19 project and confirm /api/atlas19/export-part rejects shrunk scales with 409!
    let shrunk = client
        .post(format!("http://{addr}/api/projects/shrunk_test/build"))
        .json(&serde_json::json!({
            "origin_lat": 47.14,
            "origin_lon": 9.52,
            "scale": "OneToFifty",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [47.05, 9.45, 47.25, 9.65],
            "max_tiles": 1,
            "selection_name": "Shrunk Test"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(shrunk.status(), reqwest::StatusCode::OK);
    let reject = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "shrunk_test",
            "game_target": "ets2"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reject.status(), reqwest::StatusCode::CONFLICT);

    // 3. Build TWO real offline-demo 1:19 projects (Alps & Singapore), export both into wf_earth19!
    for (pid, lat, lon, bbox, label) in [
        (
            "atlas_alps_19",
            47.14,
            9.52,
            [47.05, 9.45, 47.25, 9.65],
            "Alps 1:19",
        ),
        (
            "atlas_sg_19",
            1.35,
            103.82,
            [1.26, 103.68, 1.45, 103.98],
            "Singapore 1:19",
        ),
    ] {
        let b_res = client
            .post(format!("http://{addr}/api/projects/{pid}/build"))
            .json(&serde_json::json!({
                "origin_lat": lat,
                "origin_lon": lon,
                "scale": "OneToNineteen",
                "preset": "Fast",
                "offline_demo": true,
                "bbox": bbox,
                "max_tiles": 1,
                "selection_name": label
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(b_res.status(), reqwest::StatusCode::OK);

        let e_res = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": pid,
                "game_target": "ets2",
                "display_title": label,
                "dlc_mode": "base",
                "perf_tier": "balanced",
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        let e_status = e_res.status();
        let e_body = e_res.text().await.unwrap();
        assert_eq!(
            e_status,
            reqwest::StatusCode::OK,
            "export-part failed: {e_body}"
        );
    }

    // 4. Status now reports 2 active parts, Core ready with 2 cross-part ferry links!
    let st1: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st1["summary"]["built_part_count"], 2);
    assert_eq!(st1["summary"]["active_part_count"], 2);
    assert_eq!(st1["summary"]["core_ready"], true);
    assert!(
        st1["summary"]["ferry_connection_count"].as_u64().unwrap() >= 2,
        "Expected >=2 ferry connections, got st1={}",
        serde_json::to_string_pretty(&st1).unwrap()
    );

    // 5. POST /api/atlas19/verify-combo passes with 0 collisions & 0 errors!
    let ver_res = client
        .post(format!("http://{addr}/api/atlas19/verify-combo"))
        .json(&serde_json::json!({ "game_target": "ets2" }))
        .send()
        .await
        .unwrap();
    let ver_status = ver_res.status();
    let ver_body = ver_res.text().await.unwrap();
    assert_eq!(
        ver_status,
        reqwest::StatusCode::OK,
        "verify-combo failed: {ver_body}"
    );
    let ver_json: serde_json::Value = serde_json::from_str(&ver_body).unwrap();
    assert_eq!(
        ver_json["status"], "ok",
        "verify-combo returned error: {ver_body}"
    );

    // 6. POST /api/atlas19/install-ets2 installs Core + 2 Parts & creates WF_earth19_atlas profile!
    let inst_res = client
        .post(format!("http://{addr}/api/atlas19/install-ets2"))
        .json(&serde_json::json!({ "game_target": "ets2", "create_profile": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(inst_res.status(), reqwest::StatusCode::OK);
    let inst_json: serde_json::Value = inst_res.json().await.unwrap();
    assert_eq!(inst_json["data"]["installed_archives"], 3);
    assert_eq!(inst_json["data"]["profile_name"], "WF_earth19_atlas");
    assert_eq!(inst_json["data"]["profile_status"], "created");
    let mod_dir = iso_docs.join("Euro Truck Simulator 2/mod");
    assert!(mod_dir.join("wf_earth19_core_ets2.scs").is_file());
    let prof_hex = hex::encode_upper("WF_earth19_atlas".as_bytes());
    let psii = std::fs::read_to_string(
        iso_docs
            .join("Euro Truck Simulator 2/profiles")
            .join(&prof_hex)
            .join("profile.sii"),
    )
    .unwrap();
    assert!(psii.contains(r#"map_path: "/map/wf_earth19.mbd""#));
    assert!(psii.contains("active_mods: 3"));

    // 7. Toggle part p11 off & re-install -> preserves career & updates active_mods to 2!
    let tog_res = client
        .post(format!("http://{addr}/api/atlas19/toggle-part"))
        .json(&serde_json::json!({ "part_tag": "11", "game_target": "ets2", "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(tog_res.status(), reqwest::StatusCode::OK);
    let inst2: serde_json::Value = client
        .post(format!("http://{addr}/api/atlas19/install-ets2"))
        .json(&serde_json::json!({ "game_target": "ets2", "create_profile": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inst2["data"]["profile_status"], "updated_active_mods");
    let psii2 = std::fs::read_to_string(
        iso_docs
            .join("Euro Truck Simulator 2/profiles")
            .join(&prof_hex)
            .join("profile.sii"),
    )
    .unwrap();
    assert!(psii2.contains("active_mods: 2"));

    // 8. P1-10: profile.bak.sii MUST preserve the PREVIOUS valid profile (active_mods: 3), NOT the new one!
    let bak2 = std::fs::read_to_string(
        iso_docs
            .join("Euro Truck Simulator 2/profiles")
            .join(&prof_hex)
            .join("profile.bak.sii"),
    )
    .unwrap();
    assert!(
        bak2.contains("active_mods: 3"),
        "profile.bak.sii must preserve the previous valid profile (3 mods), got: {bak2}"
    );

    // 9. P1-05: Re-exporting a part with rebuild_core=false invalidates Core (core_ready=false, verify/install return 409)
    let no_core_res = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "atlas_alps_19",
            "game_target": "ets2",
            "display_title": "Alps \"Quoted\" 1:19",
            "dlc_mode": "base",
            "perf_tier": "balanced",
            "rebuild_core": false,
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_core_res.status(), reqwest::StatusCode::OK);
    let st_stale: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_stale["summary"]["core_ready"], false);
    assert!(st_stale["core"].is_null());
    let ver_stale = client
        .post(format!("http://{addr}/api/atlas19/verify-combo"))
        .json(&serde_json::json!({ "game_target": "ets2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ver_stale.status(), reqwest::StatusCode::CONFLICT);
    let inst_stale = client
        .post(format!("http://{addr}/api/atlas19/install-ets2"))
        .json(&serde_json::json!({ "game_target": "ets2", "create_profile": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(inst_stale.status(), reqwest::StatusCode::CONFLICT);

    // 10. Rebuild Core -> ready again -> install with quoted display title produces escaped SII!
    let reb_res = client
        .post(format!("http://{addr}/api/atlas19/rebuild-core"))
        .json(&serde_json::json!({ "game_target": "ets2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reb_res.status(), reqwest::StatusCode::OK);
    let inst3 = client
        .post(format!("http://{addr}/api/atlas19/install-ets2"))
        .json(&serde_json::json!({ "game_target": "ets2", "create_profile": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(inst3.status(), reqwest::StatusCode::OK);
    let psii3 = std::fs::read_to_string(
        iso_docs
            .join("Euro Truck Simulator 2/profiles")
            .join(&prof_hex)
            .join("profile.sii"),
    )
    .unwrap();
    assert!(
        psii3.contains(r#"Alps \"Quoted\" 1:19"#),
        "Quoted part label must be SII-escaped in profile.sii: {psii3}"
    );

    // 11. NEW-P1-05: Preflight profile ownership conflict MUST leave EVERY previously installed .scs byte-identical!
    let core_dst = mod_dir.join("wf_earth19_core_ets2.scs");
    let before_core_bytes = std::fs::read(&core_dst).unwrap();
    let prof_dir = iso_docs
        .join("Euro Truck Simulator 2/profiles")
        .join(&prof_hex);
    let marker_file = prof_dir.join(".worldforge_profile.json");
    let saved_marker = std::fs::read(&marker_file).unwrap();
    std::fs::write(&marker_file, br#"{"managed_by":"OtherTool"}"#).unwrap();
    let fail_inst = client
        .post(format!("http://{addr}/api/atlas19/install-ets2"))
        .json(&serde_json::json!({ "game_target": "ets2", "create_profile": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(fail_inst.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(&core_dst).unwrap(),
        before_core_bytes,
        "Failed combo install must leave pre-existing installed Core byte-identical"
    );
    std::fs::write(&marker_file, saved_marker).unwrap();

    // 12. NEW-P2-03: Curated region identity (tag 01, slug eu_central, archive name) survives rebuild + re-export WITHOUT catalog_slug!
    let b_cur = client
        .post(format!(
            "http://{addr}/api/projects/curated_eu_central/build"
        ))
        .json(&serde_json::json!({
            "origin_lat": 50.45,
            "origin_lon": 15.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [49.9, 14.4, 50.9, 15.6],
            "max_tiles": 1,
            "selection_name": "Central Europe & Alps"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(b_cur.status(), reqwest::StatusCode::OK);
    let e_cur1: serde_json::Value = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "curated_eu_central",
            "game_target": "ets2",
            "catalog_slug": "eu_central",
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(e_cur1["data"]["part"]["part_tag"], "01");
    assert_eq!(e_cur1["data"]["part"]["catalog_slug"], "eu_central");
    assert_eq!(
        e_cur1["data"]["part"]["archive_name"],
        "wf_earth19_p01_eu_central_ets2.scs"
    );
    // Rebuild the curated project and re-export WITHOUT passing catalog_slug (simulating reopen -> rebuild -> add)
    let b_cur2 = client
        .post(format!(
            "http://{addr}/api/projects/curated_eu_central/build"
        ))
        .json(&serde_json::json!({
            "origin_lat": 50.45,
            "origin_lon": 15.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [49.9, 14.4, 50.9, 15.6],
            "max_tiles": 1,
            "selection_name": "Central Europe & Alps"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(b_cur2.status(), reqwest::StatusCode::OK);
    let e_cur2: serde_json::Value = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "curated_eu_central",
            "game_target": "ets2",
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(e_cur2["data"]["part"]["part_tag"], "01");
    assert_eq!(e_cur2["data"]["part"]["catalog_slug"], "eu_central");
    assert_eq!(
        e_cur2["data"]["part"]["archive_name"],
        "wf_earth19_p01_eu_central_ets2.scs"
    );

    // 13. NEW-P1-04: Replacing an archive on disk with different bytes causes verify-combo to return 409 SHA-256 mismatch!
    let p01_path = ws_root.join("atlas19/parts/wf_earth19_p01_eu_central_ets2.scs");
    let orig_p01_bytes = std::fs::read(&p01_path).unwrap();
    let mut altered = orig_p01_bytes.clone();
    altered.push(0x00);
    std::fs::write(&p01_path, altered).unwrap();
    let tampered_ver = client
        .post(format!("http://{addr}/api/atlas19/verify-combo"))
        .json(&serde_json::json!({ "game_target": "ets2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        tampered_ver.status(),
        reqwest::StatusCode::CONFLICT,
        "verify-combo must reject archive whose SHA-256 disagrees with registry"
    );
    std::fs::write(&p01_path, orig_p01_bytes).unwrap();

    // 14. v0.16.0 regression guards:
    // (a) GET /api/atlas19/status MUST read `pbf_cache/` (NOT `pbf/`), surface `planet-latest.osm.pbf`
    //     as `EARTH` for all 34 packs, prefer narrower cached extracts (`EUROPE`) when present, and
    //     expose exact `full_rect_sectors_19 <= 4096` for every single curated pack!
    let pbf_cache_dir = ws_root.join("pbf_cache");
    std::fs::create_dir_all(&pbf_cache_dir).unwrap();
    let planet_stub = pbf_cache_dir.join("planet-latest.osm.pbf");
    std::fs::write(&planet_stub, vec![0u8; 2048]).unwrap();
    let st_planet: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cat_arr = st_planet["catalog"].as_array().unwrap();
    assert_eq!(cat_arr.len(), 36);
    assert!(
        cat_arr.iter().all(|c| {
            c["pbf_cached"] == true
                && c["pbf_source_key"] == "EARTH"
                && c["full_rect_sectors_19"].as_u64().unwrap_or(0) >= 1
                && c["full_rect_sectors_19"].as_u64().unwrap_or(9999) <= 4096
        }),
        "Cached pbf_cache/planet-latest.osm.pbf must mark all 36 curated 1:19 packs pbf_cached=true (EARTH) with full_rect_sectors_19 <= 4096"
    );
    // P1-01 end-to-end projection-coverage check on antimeridian-adjacent New Zealand (`166.4°E..179.9°E`):
    let nz_build: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/nz_cov_check/build"))
        .json(&serde_json::json!({
            "origin_lat": -31.65,
            "origin_lon": 173.15,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [-47.3, 166.4, -16.0, 179.9],
            "max_tiles": 532,
            "selection_name": "New Zealand & South Pacific"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let nz_bb = nz_build["built_bbox"].as_array().unwrap();
    assert!(
        nz_bb[2].as_f64().unwrap() >= -16.01 && nz_bb[3].as_f64().unwrap() >= 179.85,
        "New Zealand build must cover full east extent up to 179.9°E without antimeridian collapse: {nz_bb:?}"
    );
    assert_eq!(
        nz_build["tiles"].as_array().unwrap().len(),
        nz_build["total_estimated_tiles"].as_u64().unwrap() as usize
    );
    // Exact narrower extract precedence over EARTH:
    let europe_stub = pbf_cache_dir.join("europe-latest.osm.pbf");
    std::fs::write(&europe_stub, vec![0u8; 2048]).unwrap();
    let st_eu: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let eu_item = st_eu["catalog"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["slug"] == "eu_central")
        .unwrap();
    let jp_item = st_eu["catalog"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["slug"] == "as_korea_japan")
        .unwrap();
    assert_eq!(
        eu_item["pbf_source_key"], "EUROPE",
        "Exact regional PBF extract must take precedence over Planet Earth fallback"
    );
    assert_eq!(jp_item["pbf_source_key"], "EARTH");

    // (b) Interrupted deferred-Core recovery: exporting with rebuild_core=false surfaces
    //     `core_needs_rebuild: true`, and POST /api/atlas19/rebuild-core clears it cleanly!
    let def_exp = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "curated_eu_central",
            "game_target": "ets2",
            "rebuild_core": false,
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(def_exp.status(), reqwest::StatusCode::OK);
    let st_need_core: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_need_core["summary"]["core_ready"], false);
    assert_eq!(st_need_core["summary"]["core_needs_rebuild"], true);
    let rec_core = client
        .post(format!("http://{addr}/api/atlas19/rebuild-core"))
        .json(&serde_json::json!({ "game_target": "ets2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rec_core.status(), reqwest::StatusCode::OK);
    let st_rec: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_rec["summary"]["core_ready"], true);
    assert_eq!(st_rec["summary"]["core_needs_rebuild"], false);

    // (c) Spill-root symlink/junction reparse rejection during PBF build
    let evil_spill_target = dir.path().join("evil_spill_target");
    std::fs::create_dir_all(&evil_spill_target).unwrap();
    let pbf_tmp_link = ws_root.join("pbf_tmp");
    #[cfg(windows)]
    let spill_link_ok = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &pbf_tmp_link.to_string_lossy(),
            &evil_spill_target.to_string_lossy(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    #[cfg(unix)]
    let spill_link_ok = std::os::unix::fs::symlink(&evil_spill_target, &pbf_tmp_link).is_ok();
    if spill_link_ok {
        let bad_spill_resp = client
            .post(format!(
                "http://{addr}/api/projects/spill_reparse_test/build"
            ))
            .json(&serde_json::json!({
                "origin_lat": 47.14,
                "origin_lon": 9.52,
                "scale": "OneToNineteen",
                "preset": "Fast",
                "offline_demo": false,
                "bbox": [47.0, 9.4, 47.2, 9.6],
                "max_tiles": 1,
                "pbf_path": planet_stub.to_string_lossy()
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            bad_spill_resp.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "Symlink/junction pbf_tmp spill directory must be rejected with 400 Bad Request"
        );
        #[cfg(windows)]
        let _ = std::fs::remove_dir(&pbf_tmp_link);
        #[cfg(unix)]
        let _ = std::fs::remove_file(&pbf_tmp_link);
    }

    // (d) Pass-3 P2-05: Southern Hemisphere Transverse Mercator (`[-40, 140, -35, 150]`, span_lon=10°)
    //     must emit negative `ty` tiles so the ~48 km southern TM parallel sag is fully covered!
    let sth_tm_build: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/sth_tm_cov/build"))
        .json(&serde_json::json!({
            "origin_lat": -37.5,
            "origin_lon": 145.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [-40.0, 140.0, -35.0, 150.0],
            "max_tiles": 256,
            "selection_name": "Southern Victoria TM Check"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sth_tiles = sth_tm_build["tiles"].as_array().unwrap();
    assert_eq!(
        sth_tiles.len(),
        sth_tm_build["total_estimated_tiles"].as_u64().unwrap() as usize
    );
    assert!(
        sth_tiles
            .iter()
            .any(|t| t.as_str().is_some_and(|id| id.contains('-'))),
        "Southern TM build must include negative tile row covering the ~48 km southern parallel sag: {sth_tiles:?}"
    );
    let sth_bb = sth_tm_build["built_bbox"].as_array().unwrap();
    assert!(
        sth_bb[0].as_f64().unwrap() <= -39.99 && sth_bb[2].as_f64().unwrap() >= -35.01,
        "Southern TM built_bbox must cover full [-40..-35] latitude range: {sth_bb:?}"
    );

    // (e) Pass-3 P2-06: Existing v0.15 registry containing renamed slug `na_canada_east_gl` (tag `0r`)
    //     MUST load cleanly and allow re-exporting its project without passing an explicit replacement slug!
    let ca_build = client
        .post(format!(
            "http://{addr}/api/projects/v015_canada_east_gl/build"
        ))
        .json(&serde_json::json!({
            "origin_lat": 48.0,
            "origin_lon": -72.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [47.8, -72.2, 48.2, -71.8],
            "max_tiles": 1,
            "selection_name": "Eastern Canada v0.15 Legacy"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ca_build.status(), reqwest::StatusCode::OK);
    // Inject a genuine v0.15 registry entry referencing legacy `na_canada_east_gl` (`0r`)
    let reg_path = ws_root.join("atlas19").join("registry.json");
    let mut reg_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_json["parts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "part_tag": "0r",
            "project_id": "v015_canada_east_gl",
            "slug": "na_canada_east_gl",
            "label": "Eastern Canada & Greenland",
            "continent": "North America",
            "catalog_slug": "na_canada_east_gl",
            "game_target": "ets2",
            "archive_name": "wf_earth19_p0r_na_canada_east_gl_ets2.scs",
            "archive_path": "",
            "archive_sha256": "",
            "archive_bytes": 0,
            "package_version": "0.15.0",
            "sector_offset_x": -72,
            "sector_offset_z": -56,
            "local_tile_bounds": [0, 0, 0, 0],
            "padded_sector_box": [-73, -71, -57, -55],
            "emitted_sectors": [[-72, -56]],
            "gateway_ferry_token": "p0r_gw",
            "gateway_ferry_name": "Montreal Port",
            "origin_lat": 48.0,
            "origin_lon": -72.0,
            "bounds_min_x": -292000.0,
            "bounds_max_x": -284000.0,
            "bounds_min_z": -228000.0,
            "bounds_max_z": -220000.0,
            "spawn_position": [-288000.0, 10.0, -224000.0],
            "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
            "road_count": 10,
            "building_count": 5,
            "enabled": true,
            "updated_at_unix": 1700000000
        }));
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_json).unwrap()).unwrap();
    // Re-export WITHOUT specifying `catalog_slug` -> must seamlessly resolve legacy slug to `na_canada_east` (`0r`)!
    let legacy_reexport = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "v015_canada_east_gl",
            "game_target": "ets2",
            "rebuild_core": false,
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        legacy_reexport.status(),
        reqwest::StatusCode::OK,
        "v0.15 legacy `na_canada_east_gl` project must re-export seamlessly without Unknown catalog error (P2-06)"
    );
    let st_migrated: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        st_migrated["catalog"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["slug"] == "na_canada_east" && c["built"] == true),
        "Migrated v0.15 `na_canada_east_gl` project must show `na_canada_east` as built"
    );

    // (f) Pass-4 NEW-P2-02 & Pass-5 P1: Budget-limited `max_tiles=1` builds MUST preserve the
    //     original SW grid projector across tile selection AND coverage unprojection without
    //     shifting off the requested center or panicking near ±180°!
    let sth_small: serde_json::Value = client
        .post(format!("http://{addr}/api/projects/sth_tm_budget1/build"))
        .json(&serde_json::json!({
            "origin_lat": -39.95,
            "origin_lon": 140.05,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [-40.0, 140.0, -39.9, 140.1],
            "max_tiles": 1,
            "selection_name": "Small Southern TM Budget 1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        sth_small["tiles"].as_array().unwrap(),
        &vec![serde_json::json!("t+0000+0000")],
        "Constrained max_tiles=1 Southern TM build must select anchor row 0 (`t+0000+0000`), not row -1"
    );

    // Pass-5 P1 counterexample #1: `[0, 0, 10, 20]` at 1:19, max_tiles=1 -> built_bbox MUST contain center `(5, 10)`!
    let eq_con_resp = client
        .post(format!("http://{addr}/api/projects/eq_con_budget1/build"))
        .json(&serde_json::json!({
            "origin_lat": 5.0,
            "origin_lon": 10.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [0.0, 0.0, 10.0, 20.0],
            "max_tiles": 1,
            "selection_name": "Equatorial Constrained Budget 1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(eq_con_resp.status(), reqwest::StatusCode::OK);
    let eq_con: serde_json::Value = eq_con_resp.json().await.unwrap();
    let eq_bb = eq_con["built_bbox"].as_array().unwrap();
    assert!(
        eq_bb[0].as_f64().unwrap() <= 5.0
            && eq_bb[2].as_f64().unwrap() >= 5.0
            && eq_bb[1].as_f64().unwrap() <= 10.0
            && eq_bb[3].as_f64().unwrap() >= 10.0,
        "Constrained [0, 0, 10, 20] max_tiles=1 built_bbox must cover requested center (5, 10): {eq_bb:?}"
    );

    // Pass-5 P1 counterexample #2: `[60, 160, 70, 180]` at 1:19, max_tiles=1 -> MUST return 200 (zero clamp panic!) AND cover center `(65, 170)`!
    let ant_con_resp = client
        .post(format!("http://{addr}/api/projects/ant_con_budget1/build"))
        .json(&serde_json::json!({
            "origin_lat": 65.0,
            "origin_lon": 170.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [60.0, 160.0, 70.0, 180.0],
            "max_tiles": 1,
            "selection_name": "Antimeridian High-Lat Constrained Budget 1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        ant_con_resp.status(),
        reqwest::StatusCode::OK,
        "Constrained [60, 160, 70, 180] max_tiles=1 build must succeed without clamp panic (Pass-5 P1)"
    );
    let ant_con: serde_json::Value = ant_con_resp.json().await.unwrap();
    let ant_bb = ant_con["built_bbox"].as_array().unwrap();
    assert!(
        ant_bb[0].as_f64().unwrap() <= 65.0
            && ant_bb[2].as_f64().unwrap() >= 65.0
            && ant_bb[1].as_f64().unwrap() <= 170.0
            && ant_bb[3].as_f64().unwrap() >= 170.0,
        "Constrained [60, 160, 70, 180] max_tiles=1 built_bbox must cover requested center (65, 170): {ant_bb:?}"
    );

    // Pass-6 P1-01 counterexample: polar Mercator bbox `[-85.05, -180, 85.05, 180]` at 1:19,
    // max_tiles=1 -> MUST reuse `grid.proj` so built_bbox strictly covers requested center `(0, 0)`!
    let polar_con_resp = client
        .post(format!(
            "http://{addr}/api/projects/polar_con_budget1/build"
        ))
        .json(&serde_json::json!({
            "origin_lat": 0.0,
            "origin_lon": 0.0,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "bbox": [-85.05, -180.0, 85.05, 180.0],
            "max_tiles": 1,
            "selection_name": "Polar Constrained Budget 1"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(polar_con_resp.status(), reqwest::StatusCode::OK);
    let polar_con: serde_json::Value = polar_con_resp.json().await.unwrap();
    let polar_bb = polar_con["built_bbox"].as_array().unwrap();
    assert!(
        polar_bb[0].as_f64().unwrap() <= 0.0
            && polar_bb[2].as_f64().unwrap() >= 0.0
            && polar_bb[1].as_f64().unwrap() <= 0.0
            && polar_bb[3].as_f64().unwrap() >= 0.0,
        "Constrained [-85.05, -180, 85.05, 180] max_tiles=1 built_bbox must cover requested center (0, 0): {polar_bb:?}"
    );

    // (g) Pass-4 P2-06 & Pass-5 P2: Three real v0.15 legacy migration scenarios:
    //     1. Northern Canadian project at (65.0, -90.0) under `na_canada_east_gl` (`0r`) -> TWO
    //        consecutive implicit re-exports BOTH succeed via persisted `legacy_catalog_slug`!
    //     2. Greenland project at Nuuk (64.2, -51.7) pre-migration under `0r` -> `atlas19/status`
    //        marks ONLY `na_greenland` as built (NOT both `na_canada_east` and `na_greenland`!),
    //        and two consecutive implicit re-exports migrate `0r` -> `00` with zero duplicates!
    //     3. Actual v0.15 `na_us_west` (`0n`) Anchorage project at (61.2, -149.9) -> `atlas19/status`
    //        marks ONLY `na_alaska` as built pre-migration, and two consecutive implicit re-exports
    //        migrate `0n` -> `0y` (`na_alaska`) with zero duplicates!
    for (pid, lat, lon, bb) in [
        (
            "v015_nunavut_65_m90",
            65.0,
            -90.0,
            [64.8, -90.2, 65.2, -89.8],
        ),
        (
            "v015_nuuk_greenland",
            64.2,
            -51.7,
            [64.0, -51.9, 64.4, -51.5],
        ),
        (
            "v015_anchorage_us_west",
            61.2,
            -149.9,
            [61.0, -150.1, 61.4, -149.7],
        ),
    ] {
        let b = client
            .post(format!("http://{addr}/api/projects/{pid}/build"))
            .json(&serde_json::json!({
                "origin_lat": lat,
                "origin_lon": lon,
                "scale": "OneToNineteen",
                "preset": "Fast",
                "offline_demo": true,
                "bbox": bb,
                "max_tiles": 1,
                "selection_name": pid
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(b.status(), reqwest::StatusCode::OK);
    }
    // 1. Two consecutive implicit re-exports of (65, -90) from v0.15 `na_canada_east_gl` (`0r`)!
    let mut reg_json2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_json2["parts"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["part_tag"] != "0r");
    reg_json2["parts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "part_tag": "0r",
            "project_id": "v015_nunavut_65_m90",
            "slug": "na_canada_east_gl",
            "label": "Nunavut v0.15",
            "continent": "North America",
            "catalog_slug": "na_canada_east_gl",
            "game_target": "ets2",
            "archive_name": "wf_earth19_p0r_na_canada_east_gl_ets2.scs",
            "archive_path": "",
            "archive_sha256": "",
            "archive_bytes": 0,
            "package_version": "0.15.0",
            "sector_offset_x": -72,
            "sector_offset_z": -56,
            "local_tile_bounds": [0, 0, 0, 0],
            "padded_sector_box": [-73, -71, -57, -55],
            "emitted_sectors": [[-72, -56]],
            "gateway_ferry_token": "p0r_gw",
            "gateway_ferry_name": "Nunavut Port",
            "origin_lat": 65.0,
            "origin_lon": -90.0,
            "bounds_min_x": -292000.0,
            "bounds_max_x": -284000.0,
            "bounds_min_z": -228000.0,
            "bounds_max_z": -220000.0,
            "spawn_position": [-288000.0, 10.0, -224000.0],
            "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
            "road_count": 10,
            "building_count": 5,
            "enabled": true,
            "updated_at_unix": 1700000000
        }));
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_json2).unwrap()).unwrap();
    for attempt in 1..=2 {
        let nunavut_exp = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": "v015_nunavut_65_m90",
                "game_target": "ets2",
                "rebuild_core": false,
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            nunavut_exp.status(),
            reqwest::StatusCode::OK,
            "v0.15 Canadian project at (65, -90) implicit re-export attempt #{attempt} must succeed via durable legacy_catalog_slug (Pass-5 P2)"
        );
    }
    // Pass-7 P2-02: Confirm both canonical `na_canada_east` and historical `na_canada_east_gl`
    // persisted in registry, then test TWO Studio-style EXPLICIT canonical `na_canada_east`
    // re-exports (reloading registry between exports) AND verify provenance stays intact!
    let reg_after_nunavut: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    let nunavut_rec = reg_after_nunavut["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["project_id"] == "v015_nunavut_65_m90")
        .unwrap();
    assert_eq!(nunavut_rec["catalog_slug"], "na_canada_east");
    assert_eq!(nunavut_rec["legacy_catalog_slug"], "na_canada_east_gl");
    for explicit_attempt in 1..=2 {
        let studio_exp = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": "v015_nunavut_65_m90",
                "game_target": "ets2",
                "catalog_slug": "na_canada_east",
                "rebuild_core": false,
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            studio_exp.status(),
            reqwest::StatusCode::OK,
            "Studio explicit canonical `na_canada_east` re-export #{explicit_attempt} of migrated Nunavut must succeed (Pass-7 P2-02)"
        );
        let reloaded_reg: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
        let reloaded_rec = reloaded_reg["parts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["project_id"] == "v015_nunavut_65_m90")
            .unwrap();
        assert_eq!(reloaded_rec["catalog_slug"], "na_canada_east");
        assert_eq!(
            reloaded_rec["legacy_catalog_slug"], "na_canada_east_gl",
            "Explicit canonical re-export #{explicit_attempt} must preserve legacy_catalog_slug"
        );
    }

    // 2. Nuuk (64.2, -51.7) pre-migration under `0r` (`na_canada_east_gl`): status must mark ONLY
    //    `na_greenland` as built (NOT both!), then two consecutive implicit exports migrate `0r` -> `00`!
    let mut reg_json3: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_json3["parts"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["part_tag"] != "0r" && p["part_tag"] != "00");
    reg_json3["parts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "part_tag": "0r",
            "project_id": "v015_nuuk_greenland",
            "slug": "na_canada_east_gl",
            "label": "Greenland v0.15",
            "continent": "North America",
            "catalog_slug": "na_canada_east_gl",
            "game_target": "ets2",
            "archive_name": "wf_earth19_p0r_na_canada_east_gl_ets2.scs",
            "archive_path": "",
            "archive_sha256": "",
            "archive_bytes": 0,
            "package_version": "0.15.0",
            "sector_offset_x": -72,
            "sector_offset_z": -56,
            "local_tile_bounds": [0, 0, 0, 0],
            "padded_sector_box": [-73, -71, -57, -55],
            "emitted_sectors": [[-72, -56]],
            "gateway_ferry_token": "p0r_gw",
            "gateway_ferry_name": "Nuuk Port",
            "origin_lat": 64.2,
            "origin_lon": -51.7,
            "bounds_min_x": -292000.0,
            "bounds_max_x": -284000.0,
            "bounds_min_z": -228000.0,
            "bounds_max_z": -220000.0,
            "spawn_position": [-288000.0, 10.0, -224000.0],
            "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
            "road_count": 10,
            "building_count": 5,
            "enabled": true,
            "updated_at_unix": 1700000000
        }));
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_json3).unwrap()).unwrap();
    let st_pre_nuuk: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pre_cat = st_pre_nuuk["catalog"].as_array().unwrap();
    let pre_gl = pre_cat
        .iter()
        .find(|c| c["slug"] == "na_greenland")
        .unwrap();
    let pre_ce = pre_cat
        .iter()
        .find(|c| c["slug"] == "na_canada_east")
        .unwrap();
    assert_eq!(
        pre_gl["built"], true,
        "Pre-migration Nuuk `0r` record must mark `na_greenland` as built"
    );
    assert_eq!(
        pre_ce["built"], false,
        "Pre-migration Nuuk `0r` record must NOT double-mark `na_canada_east` as built (Pass-5 P2)"
    );
    for attempt in 1..=2 {
        let nuuk_exp = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": "v015_nuuk_greenland",
                "game_target": "ets2",
                "rebuild_core": false,
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            nuuk_exp.status(),
            reqwest::StatusCode::OK,
            "Nuuk migration implicit export attempt #{attempt} must succeed"
        );
    }
    let st_nuuk: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let nuuk_records: Vec<&serde_json::Value> = st_nuuk["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["project_id"] == "v015_nuuk_greenland")
        .collect();
    assert_eq!(
        nuuk_records.len(),
        1,
        "Migrating `v015_nuuk_greenland` from `0r` -> `00` must replace the old `0r` entry with zero duplicates: {nuuk_records:?}"
    );
    assert_eq!(nuuk_records[0]["part_tag"], "00");
    assert_eq!(nuuk_records[0]["catalog_slug"], "na_greenland");

    // 3. Actual v0.15 `na_us_west` (`0n`) Anchorage project (61.2, -149.9): pre-migration status
    //    marks ONLY `na_alaska` as built (NOT `na_us_west`), and two consecutive implicit exports
    //    migrate `0n` -> `0y` (`na_alaska`) with zero duplicates!
    let mut reg_json4: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_json4["parts"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["part_tag"] != "0n" && p["part_tag"] != "0y");
    reg_json4["parts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "part_tag": "0n",
            "project_id": "v015_anchorage_us_west",
            "slug": "na_us_west",
            "label": "US West & Alaska v0.15",
            "continent": "North America",
            "catalog_slug": "na_us_west",
            "game_target": "ets2",
            "archive_name": "wf_earth19_p0n_na_us_west_ets2.scs",
            "archive_path": "",
            "archive_sha256": "",
            "archive_bytes": 0,
            "package_version": "0.15.0",
            "sector_offset_x": -114,
            "sector_offset_z": -40,
            "local_tile_bounds": [0, 0, 0, 0],
            "padded_sector_box": [-115, -113, -41, -39],
            "emitted_sectors": [[-114, -40]],
            "gateway_ferry_token": "p0n_gw",
            "gateway_ferry_name": "Anchorage Port",
            "origin_lat": 61.2,
            "origin_lon": -149.9,
            "bounds_min_x": -460000.0,
            "bounds_max_x": -452000.0,
            "bounds_min_z": -164000.0,
            "bounds_max_z": -156000.0,
            "spawn_position": [-456000.0, 10.0, -160000.0],
            "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
            "road_count": 10,
            "building_count": 5,
            "enabled": true,
            "updated_at_unix": 1700000000
        }));
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_json4).unwrap()).unwrap();
    let st_pre_ak: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ak_cat = st_pre_ak["catalog"].as_array().unwrap();
    assert_eq!(
        ak_cat.iter().find(|c| c["slug"] == "na_alaska").unwrap()["built"],
        true,
        "Pre-migration v0.15 `na_us_west` Anchorage record must mark `na_alaska` as built"
    );
    assert_eq!(
        ak_cat.iter().find(|c| c["slug"] == "na_us_west").unwrap()["built"],
        false,
        "Pre-migration v0.15 `na_us_west` Anchorage record must NOT double-mark `na_us_west` as built"
    );
    for attempt in 1..=2 {
        let ak_exp = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": "v015_anchorage_us_west",
                "game_target": "ets2",
                "rebuild_core": false,
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            ak_exp.status(),
            reqwest::StatusCode::OK,
            "v0.15 `na_us_west` Anchorage implicit export attempt #{attempt} must migrate cleanly to `na_alaska` (Pass-5 P2)"
        );
    }
    let st_ak: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ak_records: Vec<&serde_json::Value> = st_ak["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["project_id"] == "v015_anchorage_us_west")
        .collect();
    assert_eq!(
        ak_records.len(),
        1,
        "Migrating `v015_anchorage_us_west` from `0n` -> `0y` must leave zero duplicate records: {ak_records:?}"
    );
    assert_eq!(ak_records[0]["part_tag"], "0y");
    assert_eq!(ak_records[0]["catalog_slug"], "na_alaska");

    // (h) Pass-6 P1-02 + P2-01 + P2-02 regressions:
    //     1. P1-02: Exporting a new Eastern Canada (`0r`) project while unmigrated legacy Nuuk
    //        occupies physical tag `0r` MUST fail with HTTP 409 Conflict and preserve Nuuk's
    //        registry record AND archive file byte-for-byte!
    //     2. P2-01: Fresh explicit `catalog_slug: "na_us_west"` at `(40.0, -140.0)` MUST be
    //        rejected with HTTP 409 Conflict (historical union bounds apply ONLY to registered
    //        legacy records, NEVER fresh explicit selections!).
    //     3. P2-02 + Hawaii: Legacy v0.15 `na_us_west` Honolulu `(21.3, -157.8)` migrates to
    //        `0z` (`na_hawaii`), and narrowed v0.15 `as_siberia_far_east` `(52.0, 117.0)` +
    //        `af_west` `(23.0, 10.0)` pass TWO consecutive implicit re-exports!
    for (pid, lat, lon, bb) in [
        ("fresh_montreal_0r", 45.5, -73.6, [45.3, -73.8, 45.7, -73.4]),
        (
            "fresh_pacific_us_west",
            40.0,
            -140.0,
            [39.8, -140.2, 40.2, -139.8],
        ),
        (
            "fresh_nunavut_unreg",
            65.0,
            -90.0,
            [64.8, -90.2, 65.2, -89.8],
        ),
        (
            "v015_honolulu_us_west",
            21.3,
            -157.8,
            [21.1, -158.0, 21.5, -157.6],
        ),
        ("v015_siberia_117", 52.0, 117.0, [51.8, 116.8, 52.2, 117.2]),
        ("v015_af_west_23", 23.0, 10.0, [22.8, 9.8, 23.2, 10.2]),
    ] {
        let b = client
            .post(format!("http://{addr}/api/projects/{pid}/build"))
            .json(&serde_json::json!({
                "origin_lat": lat,
                "origin_lon": lon,
                "scale": "OneToNineteen",
                "preset": "Fast",
                "offline_demo": true,
                "bbox": bb,
                "max_tiles": 1,
                "selection_name": pid
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(b.status(), reqwest::StatusCode::OK);
    }

    // 1. P1-02: Plant legacy Nuuk on tag `0r` with a sentinel archive on disk; exporting
    //    `fresh_montreal_0r` into `na_canada_east` MUST return 409 and preserve Nuuk's file!
    let legacy_nuuk_scs = ws_root
        .join("atlas19/parts")
        .join("wf_earth19_p0r_na_canada_east_gl_ets2.scs");
    std::fs::write(&legacy_nuuk_scs, b"LEGACY_NUUK_SENTINEL_BYTES").unwrap();
    let mut reg_p102: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_p102["parts"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["part_tag"] != "0r" && p["project_id"] != "v015_nuuk_greenland");
    reg_p102["parts"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "part_tag": "0r",
            "project_id": "v015_nuuk_greenland",
            "slug": "na_canada_east_gl",
            "label": "Greenland v0.15",
            "continent": "North America",
            "catalog_slug": "na_canada_east_gl",
            "game_target": "ets2",
            "archive_name": "wf_earth19_p0r_na_canada_east_gl_ets2.scs",
            "archive_path": legacy_nuuk_scs.to_string_lossy(),
            "archive_sha256": "",
            "archive_bytes": 26,
            "package_version": "0.15.0",
            "sector_offset_x": -72,
            "sector_offset_z": -56,
            "local_tile_bounds": [0, 0, 0, 0],
            "padded_sector_box": [-73, -71, -57, -55],
            "emitted_sectors": [[-72, -56]],
            "gateway_ferry_token": "p0r_gw",
            "gateway_ferry_name": "Nuuk Port",
            "origin_lat": 64.2,
            "origin_lon": -51.7,
            "bounds_min_x": -292000.0,
            "bounds_max_x": -284000.0,
            "bounds_min_z": -228000.0,
            "bounds_max_z": -220000.0,
            "spawn_position": [-288000.0, 10.0, -224000.0],
            "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
            "road_count": 10,
            "building_count": 5,
            "enabled": true,
            "updated_at_unix": 1700000000
        }));
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_p102).unwrap()).unwrap();
    let collision_resp = client
        .post(format!("http://{addr}/api/atlas19/export-part"))
        .json(&serde_json::json!({
            "project_id": "fresh_montreal_0r",
            "game_target": "ets2",
            "catalog_slug": "na_canada_east",
            "rebuild_core": false,
            "allow_synthetic_catalog": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        collision_resp.status(),
        reqwest::StatusCode::CONFLICT,
        "Exporting modern `na_canada_east` (`0r`) must return 409 while unmigrated legacy Nuuk occupies `0r` (Pass-6 P1-02)"
    );
    assert_eq!(
        std::fs::read(&legacy_nuuk_scs).unwrap(),
        b"LEGACY_NUUK_SENTINEL_BYTES",
        "Rejected tag-collision export must leave legacy Nuuk archive byte-identical on disk"
    );

    // 2. P2-01 & Pass-7 P2-01: Fresh unregistered projects MUST be rejected with HTTP 409 for
    //    BOTH modern narrowed slugs (`na_us_west`, `na_canada_east`) AND legacy aliases
    //    (`na_alaska_hawaii`, `na_canada_east_gl`) when outside resolved modern bounds!
    for (pid, slug_arg) in [
        ("fresh_pacific_us_west", "na_us_west"),
        ("fresh_pacific_us_west", "na_alaska_hawaii"),
        ("fresh_nunavut_unreg", "na_canada_east_gl"),
        ("fresh_nunavut_unreg", "na_canada_east"),
    ] {
        let fresh_resp = client
            .post(format!("http://{addr}/api/atlas19/export-part"))
            .json(&serde_json::json!({
                "project_id": pid,
                "game_target": "ets2",
                "catalog_slug": slug_arg,
                "rebuild_core": false,
                "allow_synthetic_catalog": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            fresh_resp.status(),
            reqwest::StatusCode::CONFLICT,
            "Fresh unregistered `{pid}` with explicit `{slug_arg}` must fail against modern bbox (Pass-7 P2-01)"
        );
        let fresh_body = fresh_resp.text().await.unwrap();
        assert!(
            fresh_body.contains("lies outside curated region"),
            "Expected modern bounding-box rejection (not unrelated tag collision) for `{pid}`/`{slug_arg}`, got: {fresh_body}"
        );
    }

    // 3. P2-02 + Hawaii: Inject legacy records for Honolulu (`0n`/`na_us_west`), Siberia (`0c`/`as_siberia_far_east`),
    //    and West Africa (`0k`/`af_west`) and verify TWO consecutive implicit exports pass for each!
    let mut reg_p202: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    reg_p202["parts"]
        .as_array_mut()
        .unwrap()
        .retain(|p| !matches!(p["part_tag"].as_str(), Some("0n" | "0z" | "0c" | "0k")));
    for (tag, pid, slug, lat, lon) in [
        ("0n", "v015_honolulu_us_west", "na_us_west", 21.3, -157.8),
        ("0c", "v015_siberia_117", "as_siberia_far_east", 52.0, 117.0),
        ("0k", "v015_af_west_23", "af_west", 23.0, 10.0),
    ] {
        reg_p202["parts"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "part_tag": tag,
                "project_id": pid,
                "slug": slug,
                "label": pid,
                "continent": "Legacy",
                "catalog_slug": slug,
                "game_target": "ets2",
                "archive_name": format!("wf_earth19_p{tag}_{slug}_ets2.scs"),
                "archive_path": "",
                "archive_sha256": "",
                "archive_bytes": 0,
                "package_version": "0.15.0",
                "sector_offset_x": 0,
                "sector_offset_z": 0,
                "local_tile_bounds": [0, 0, 0, 0],
                "padded_sector_box": [-1, 1, -1, 1],
                "emitted_sectors": [[0, 0]],
                "gateway_ferry_token": format!("p{tag}_gw"),
                "gateway_ferry_name": "Legacy Port",
                "origin_lat": lat,
                "origin_lon": lon,
                "bounds_min_x": -4000.0,
                "bounds_max_x": 4000.0,
                "bounds_min_z": -4000.0,
                "bounds_max_z": 4000.0,
                "spawn_position": [0.0, 10.0, 0.0],
                "spawn_rotation": [0.0, 0.0, 0.0, 1.0],
                "road_count": 10,
                "building_count": 5,
                "enabled": true,
                "updated_at_unix": 1700000000
            }));
    }
    std::fs::write(&reg_path, serde_json::to_string_pretty(&reg_p202).unwrap()).unwrap();
    for pid in [
        "v015_honolulu_us_west",
        "v015_siberia_117",
        "v015_af_west_23",
    ] {
        for attempt in 1..=2 {
            let resp = client
                .post(format!("http://{addr}/api/atlas19/export-part"))
                .json(&serde_json::json!({
                    "project_id": pid,
                    "game_target": "ets2",
                    "rebuild_core": false,
                    "allow_synthetic_catalog": true
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::OK,
                "Legacy v0.15 project `{pid}` consecutive implicit export #{attempt} must succeed (Pass-6 P2-02)"
            );
        }
    }
    let st_final_p6: serde_json::Value = client
        .get(format!("http://{addr}/api/atlas19/status?game=ets2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hi_recs: Vec<&serde_json::Value> = st_final_p6["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["project_id"] == "v015_honolulu_us_west")
        .collect();
    assert_eq!(hi_recs.len(), 1);
    assert_eq!(hi_recs[0]["part_tag"], "0z");
    assert_eq!(hi_recs[0]["catalog_slug"], "na_hawaii");
}

#[tokio::test]
async fn v0170_persistent_settings_and_pbf_delta_endpoints_work() {
    let dir = tempfile::tempdir().unwrap();
    let ws_root = dir.path().join("ws");
    let pbf_cache = ws_root.join("pbf_cache");
    std::fs::create_dir_all(&pbf_cache).unwrap();

    // Seed two cached PBFs (planet-latest.osm.pbf + a smaller custom extract outside pbf_cache)
    let planet_pbf = pbf_cache.join("planet-latest.osm.pbf");
    std::fs::write(&planet_pbf, vec![0u8; 4096]).unwrap();
    let custom_dir = dir.path().join("custom_maps");
    std::fs::create_dir_all(&custom_dir).unwrap();
    let custom_pbf = custom_dir.join("my-custom.osm.pbf");
    std::fs::write(&custom_pbf, vec![0u8; 2048]).unwrap();

    let (tx, _rx) = broadcast::channel::<String>(64);
    let token = "wf_v0170_test_token";
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: dir.path().join("no_ui"),
        registry: Arc::new(PluginRegistry::default()),
        progress_tx: tx,
        auth_token: Some(token.to_string()),
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        documents_dir_override: Some(dir.path().join("docs")),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();

    // 1. Fresh launch with no settings.json auto-detects cached planet-latest.osm.pbf!
    let s0: serde_json::Value = client
        .get(format!("http://{addr}/api/app/settings"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(s0["saved_pbf_missing"], false);
    assert!(
        s0["effective_pbf_path"]
            .as_str()
            .unwrap_or("")
            .ends_with("planet-latest.osm.pbf"),
        "Fresh launch must auto-detect cached planet-latest.osm.pbf: {s0}"
    );
    assert_eq!(s0["cached_pbfs"].as_array().unwrap().len(), 1);

    // 2. Unauthenticated PUT /api/app/settings and delta endpoints MUST be rejected (401)
    let unauth_put = client
        .put(format!("http://{addr}/api/app/settings"))
        .json(&serde_json::json!({ "theme": "light" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_put.status(), reqwest::StatusCode::UNAUTHORIZED);
    let unauth_del = client
        .delete(format!("http://{addr}/api/sources/pbf/delta"))
        .json(&serde_json::json!({ "path": custom_pbf.to_string_lossy() }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_del.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 3. Authenticated PUT saves custom PBF + streams + theme; subsequent partial PUT preserves PBF!
    let put1: serde_json::Value = client
        .put(format!("http://{addr}/api/app/settings"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({
            "default_pbf_path": custom_pbf.to_string_lossy(),
            "preferred_source_kind": "pbf",
            "pbf_streams": 32,
            "game_target": "ats",
            "theme": "light"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        put1["settings"]["default_pbf_path"]
            .as_str()
            .unwrap_or("")
            .ends_with("my-custom.osm.pbf")
    );
    assert_eq!(put1["settings"]["pbf_streams"], 32);
    assert_eq!(put1["settings"]["game_target"], "ats");

    // Partial update of theme MUST NOT clobber default_pbf_path or pbf_streams!
    let put2: serde_json::Value = client
        .put(format!("http://{addr}/api/app/settings"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({ "theme": "dark" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(put2["settings"]["theme"], "dark");
    assert_eq!(put2["settings"]["pbf_streams"], 32);
    assert!(
        put2["settings"]["default_pbf_path"]
            .as_str()
            .unwrap_or("")
            .ends_with("my-custom.osm.pbf"),
        "Partial PUT must preserve saved default_pbf_path"
    );
    assert!(ws_root.join("settings.json").is_file());

    // 4. Invalid inputs MUST return 400 Bad Request
    for bad_body in [
        serde_json::json!({ "pbf_streams": 999 }),
        serde_json::json!({ "preferred_source_kind": "ftp" }),
        serde_json::json!({ "default_pbf_path": "\\\\evil\\share\\a.osm.pbf" }),
        serde_json::json!({ "default_pbf_path": custom_dir.join("missing.osm.pbf").to_string_lossy() }),
    ] {
        let r = client
            .put(format!("http://{addr}/api/app/settings"))
            .header("X-WF-Token", token)
            .json(&bad_body)
            .send()
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "Invalid settings payload must return 400: {bad_body}"
        );
    }

    // 5. Delta check on custom PBF with no replication header returns supported=false cleanly,
    //    and DELETE /api/sources/pbf/delta removes sidecar files while leaving base PBF intact!
    let sidecar_bin = custom_dir.join("my-custom.osm.pbf.wfdelta.bin");
    let sidecar_meta = custom_dir.join("my-custom.osm.pbf.wfdelta.meta.json");
    std::fs::write(&sidecar_bin, b"dummy").unwrap();
    std::fs::write(&sidecar_meta, b"{}").unwrap();
    let del_res = client
        .delete(format!("http://{addr}/api/sources/pbf/delta"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({ "path": custom_pbf.to_string_lossy() }))
        .send()
        .await
        .unwrap();
    assert_eq!(del_res.status(), reqwest::StatusCode::OK);
    assert!(!sidecar_bin.exists());
    assert!(!sidecar_meta.exists());
    assert!(
        custom_pbf.exists(),
        "Base PBF MUST stay untouched on delta delete"
    );

    // 6. Empty delta-cancel MUST return 400 Bad Request (P1-06); explicit op_id / path returns 200 OK
    let bad_cancel = client
        .post(format!("http://{addr}/api/sources/pbf/delta-cancel"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_cancel.status(), reqwest::StatusCode::BAD_REQUEST);

    let cancel_res: serde_json::Value = client
        .post(format!("http://{addr}/api/sources/pbf/delta-cancel"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({ "op_id": "op_nonexistent_123" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_res["data"]["cancelled_count"], 0);

    // 7. Settings revision concurrency control rejects stale expected_revision with 409 Conflict (P1-07)
    assert_eq!(put2["case_insensitive_paths"], cfg!(windows));
    let cur_rev = put2["settings"]["revision"].as_u64().unwrap();
    assert!(cur_rev >= 2);
    let stale_put = client
        .put(format!("http://{addr}/api/app/settings"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({
            "expected_revision": cur_rev - 1,
            "theme": "light"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_put.status(), reqwest::StatusCode::CONFLICT);
    let ok_rev_put = client
        .put(format!("http://{addr}/api/app/settings"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({
            "expected_revision": cur_rev,
            "theme": "light"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_rev_put.status(), reqwest::StatusCode::OK);

    // 8. Shared <pbf>.lock conflict blocks delta delete with 409 Conflict (P0-01)
    let shared_lock_path = custom_dir.join("my-custom.osm.pbf.lock");
    let held_lock = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&shared_lock_path)
        .unwrap();
    held_lock.try_lock().unwrap();
    let conflict_del = client
        .delete(format!("http://{addr}/api/sources/pbf/delta"))
        .header("X-WF-Token", token)
        .json(&serde_json::json!({ "path": custom_pbf.to_string_lossy() }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_del.status(), reqwest::StatusCode::CONFLICT);
    let _ = held_lock.unlock();
}

#[tokio::test]
async fn v0180_project_summary_enforces_generation_consistency_and_restores_non_commercial_attribution()
 {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ui_dir = dir.path().join("ui");
    std::fs::create_dir_all(&ui_dir).unwrap();
    std::fs::write(
        ui_dir.join("index.html"),
        "<html><head></head><body>ok</body></html>",
    )
    .unwrap();

    let (progress_tx, _) = broadcast::channel(8);
    let state = AppState {
        workspace_root: ws_root.clone(),
        ui_dist_dir: ui_dir,
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
        auth_token: None,
        allowed_origin: None,
        ui_error_html: None,
        active_builds: Default::default(),
        documents_dir_override: None,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv =
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    let client = reqwest::Client::new();

    // 1. Clean offline demo build -> project.json and manifest.json share matching build_generation_id
    let build_resp = client
        .post(format!("http://{addr}/api/projects/gen_check/build"))
        .json(&serde_json::json!({
            "origin_lat": 52.52,
            "origin_lon": 13.405,
            "scale": "OneToNineteen",
            "preset": "Fast",
            "offline_demo": true,
            "include_non_commercial": false,
            "selection_name": "Gen Check",
            "bbox": [52.45, 13.30, 52.58, 13.50],
            "max_tiles": 1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(build_resp.status(), reqwest::StatusCode::OK);

    let list1: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p1 = list1.iter().find(|p| p["id"] == "gen_check").unwrap();
    assert_eq!(p1["metadata_consistent"], true);
    assert_eq!(p1["include_non_commercial"], false);
    assert_eq!(p1["has_non_commercial"], false);
    assert!(p1["attribution"].is_array());

    // 2. Simulate an interrupted rebuild where manifest.json was published with EOX non-commercial
    //    imagery and a NEW build_generation_id while project.json still carries the OLD generation
    //    and include_non_commercial=false (P1-01 + P2-01)!
    let ir_root = ws_root.join("projects/gen_check/ir/v1");
    let mut manifest = wf_ir::io::read_manifest(&ir_root).unwrap();
    manifest.build_generation_id = Some("diverged_gen_9999".to_string());
    manifest.attribution.push(AttributionEntry {
        dataset: wf_sources::aerial::EOX_SENTINEL2_2024_ATTRIBUTION.to_string(),
        license: wf_sources::aerial::EOX_SENTINEL2_2024_LICENSE.to_string(),
        non_commercial: true,
    });
    wf_ir::io::write_manifest(&ir_root, &manifest).unwrap();

    let list2: Vec<serde_json::Value> = client
        .get(format!("http://{addr}/api/projects"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p2 = list2.iter().find(|p| p["id"] == "gen_check").unwrap();
    assert_eq!(
        p2["metadata_consistent"], false,
        "Divergent manifest/project generation MUST invalidate freshness (P1-01)"
    );
    assert_eq!(
        p2["has_non_commercial"], true,
        "Reopened summary MUST surface actual manifest non-commercial state (P2-01)"
    );
    assert!(
        p2["attribution"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["non_commercial"] == true)
    );

    // 3. Pass-4 P1-01 regression: export_project MUST reject inconsistent manifest/project.json
    //    generations with 409 Conflict, and reject tiles absent from manifest.tiles with 404!
    let bad_export = client
        .post(format!("http://{addr}/api/projects/gen_check/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "t+0000+0000"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        bad_export.status(),
        reqwest::StatusCode::CONFLICT,
        "export_project must reject divergent manifest/project.json generations with 409"
    );

    // Restore matching project.json generation + consent, then verify unknown tile returns 404
    let proj_json_path = ws_root.join("projects/gen_check/project.json");
    let mut pj: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proj_json_path).unwrap()).unwrap();
    pj["build_generation_id"] = serde_json::json!("diverged_gen_9999");
    pj["include_non_commercial"] = serde_json::json!(true);
    std::fs::write(&proj_json_path, pj.to_string()).unwrap();

    let missing_tile_export = client
        .post(format!("http://{addr}/api/projects/gen_check/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "t+0099+0099"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        missing_tile_export.status(),
        reqwest::StatusCode::NOT_FOUND,
        "export_project must reject single-tile export for a tile absent from manifest.tiles"
    );

    // 4. Pass-5 P2-01 regression: cached tile preview MUST return 404 once tile is excluded from manifest!
    let ok_preview = client
        .get(format!(
            "http://{addr}/api/projects/gen_check/tiles/t%2B0000%2B0000/preview.glb"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_preview.status(), reqwest::StatusCode::OK);
    // Remove tile from manifest while leaving tile directory & cached preview GLB on disk -> MUST 404!
    let mut trimmed = wf_ir::io::read_manifest(&ir_root).unwrap();
    trimmed.tiles.clear();
    wf_ir::io::write_manifest(&ir_root, &trimmed).unwrap();
    let stale_preview = client
        .get(format!(
            "http://{addr}/api/projects/gen_check/tiles/t%2B0000%2B0000/preview.glb"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(
        stale_preview.status(),
        reqwest::StatusCode::NOT_FOUND,
        "Cached tile preview must return 404 once tile is absent from manifest.tiles (Pass-5 P2-01)"
    );

    // 5. Pass-5 P1-02 regression: `.publish_in_progress` marker MUST reject export with 409 Conflict!
    let marker = ir_root.join(wf_compiler::pipeline::PUBLISH_IN_PROGRESS_MARKER);
    std::fs::write(&marker, "nonce=crash\n").unwrap();
    let crash_export = client
        .post(format!("http://{addr}/api/projects/gen_check/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "__all__"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        crash_export.status(),
        reqwest::StatusCode::CONFLICT,
        "Interrupted publication marker must block exports with 409 Conflict (Pass-5 P1-02)"
    );
    std::fs::remove_file(&marker).unwrap();

    // 6. Pass-5 P2-02 regression: legacy manifest (no build_generation_id) with non-commercial
    //    attribution and missing project.json MUST still be rejected with 409 Conflict!
    let mut legacy_nc = wf_ir::io::read_manifest(&ir_root).unwrap();
    legacy_nc.build_generation_id = None;
    legacy_nc.tiles = vec!["t+0000+0000".to_string()];
    wf_ir::io::write_manifest(&ir_root, &legacy_nc).unwrap();
    std::fs::remove_file(&proj_json_path).unwrap();
    let legacy_nc_export = client
        .post(format!("http://{addr}/api/projects/gen_check/export"))
        .json(&serde_json::json!({
            "plugin_id": "gltf",
            "tile_id": "t+0000+0000"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        legacy_nc_export.status(),
        reqwest::StatusCode::CONFLICT,
        "Legacy non-commercial manifest without project.json consent must be rejected (Pass-5 P2-02)"
    );
}
