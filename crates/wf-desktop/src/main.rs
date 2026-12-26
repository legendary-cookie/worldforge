#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod paths;

use paths::{is_valid_ui_dist, resolve_asset_dir, resolve_ui_dist_dir};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::broadcast;
use wf_server::api::{AppState, build_router, generate_session_token};
use wf_server::plugin::PluginRegistry;

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn build_missing_ui_html(ui_dist_dir: &std::path::Path) -> String {
    let dir_str = escape_html(&ui_dist_dir.display().to_string());
    format!(
        r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>WorldForge Studio | UI Bundle Missing</title>
<style>body{{background:#070b10;color:#f1f5f9;font-family:system-ui,sans-serif;padding:40px;line-height:1.5}}code{{background:#141e2c;padding:2px 6px;border-radius:6px;color:#2dd4bf}}</style>
</head>
<body>
<h1>WorldForge Studio UI assets not found</h1>
<p>The bundled frontend directory <code>{dir_str}</code> is missing <code>index.html</code> or its referenced <code>/assets/*</code> bundles.</p>
<p>Run <code>pnpm --dir studio-ui build</code> before launching the desktop app, or reinstall the WorldForge Studio package.</p>
</body>
</html>"#
    )
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let workspace_root = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| PathBuf::from(".wf-cache"));
            std::fs::create_dir_all(&workspace_root)?;

            let resource_dir = app.path().resource_dir().ok();
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

            let mut ui_candidates = Vec::new();
            let mut plugin_candidates = Vec::new();
            if let Some(res) = &resource_dir {
                ui_candidates.push(res.join("studio-ui/dist"));
                plugin_candidates.push(res.join("plugins"));
            }
            if let Some(exe) = &exe_dir {
                ui_candidates.push(exe.join("studio-ui/dist"));
                plugin_candidates.push(exe.join("plugins"));
            }
            ui_candidates.push(cwd.join("studio-ui/dist"));
            plugin_candidates.push(cwd.join("plugins"));

            let ui_dist_dir = resolve_ui_dist_dir(&ui_candidates);
            let plugins_dir = resolve_asset_dir(&plugin_candidates);
            let ui_error_html = if !is_valid_ui_dist(&ui_dist_dir) {
                eprintln!(
                    "WorldForge warning: UI dist directory {:?} is missing index.html or referenced /assets/* bundles",
                    ui_dist_dir
                );
                Some(build_missing_ui_html(&ui_dist_dir))
            } else {
                None
            };

            let registry = Arc::new(PluginRegistry::discover(&plugins_dir)?);
            let (progress_tx, _) = broadcast::channel(64);
            let tokio_listener = tauri::async_runtime::block_on(async {
                tokio::net::TcpListener::bind("127.0.0.1:0").await
            })?;
            let port = tokio_listener.local_addr()?.port();
            let token = generate_session_token();
            let origin = format!("http://127.0.0.1:{port}");

            let state = AppState {
                workspace_root,
                ui_dist_dir,
                registry,
                progress_tx,
                auth_token: Some(token.clone()),
                allowed_origin: Some(origin.clone()),
                ui_error_html,
                active_builds: Default::default(),
                documents_dir_override: None,
            };

            tauri::async_runtime::spawn(async move {
                let _ = axum::serve(tokio_listener, build_router(state)).await;
            });

            let url: url::Url = origin.parse()?;
            // Guard window.__WF_TOKEN__ injection strictly to the app's exact local origin
            // (and <meta name="wf-token"> in served index.html already supplies it).
            let init_script = format!(
                "if (window.location.origin === {origin:?}) {{ window.__WF_TOKEN__ = {token:?}; }}"
            );
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(url))
                .title("WorldForge Studio")
                .inner_size(1440.0, 900.0)
                .min_inner_size(1024.0, 680.0)
                .center()
                .resizable(true)
                .initialization_script(&init_script)
                .build()?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running WorldForge Studio");
}
