#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod paths;

use paths::resolve_asset_dir;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::broadcast;
use wf_server::api::{AppState, build_router};
use wf_server::plugin::PluginRegistry;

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

            let ui_dist_dir = resolve_asset_dir(&ui_candidates);
            let plugins_dir = resolve_asset_dir(&plugin_candidates);

            let registry = Arc::new(PluginRegistry::discover(&plugins_dir)?);
            let (progress_tx, _) = broadcast::channel(64);
            let state = AppState {
                workspace_root,
                ui_dist_dir,
                registry,
                progress_tx,
            };

            let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            std_listener.set_nonblocking(true)?;
            let port = std_listener.local_addr()?.port();
            let tokio_listener = tokio::net::TcpListener::from_std(std_listener)?;

            tauri::async_runtime::spawn(async move {
                let _ = axum::serve(tokio_listener, build_router(state)).await;
            });

            let url: url::Url = format!("http://127.0.0.1:{port}").parse()?;
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(url))
                .title("WorldForge Studio")
                .inner_size(1440.0, 900.0)
                .min_inner_size(1024.0, 680.0)
                .center()
                .resizable(true)
                .build()?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running WorldForge Studio");
}
