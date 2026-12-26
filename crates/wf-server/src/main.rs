use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use wf_server::api::{AppState, build_router, generate_session_token};
use wf_server::plugin::{PluginRegistry, run_plugin_command};

#[derive(Parser)]
#[command(name = "wf", about = "WorldForge local real-world-to-game-mod studio")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Serve {
        #[arg(long, default_value = "127.0.0.1:4173")]
        addr: String,
    },
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
}

#[derive(Subcommand)]
enum PluginAction {
    List,
    Probe { id: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cwd = std::env::current_dir()?;
    let registry = Arc::new(PluginRegistry::discover(&cwd.join("plugins"))?);

    match cli.command {
        Commands::Serve { addr } => {
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            let local_addr = listener.local_addr()?;
            let origin = format!("http://{local_addr}");
            let token = generate_session_token();
            let (progress_tx, _) = broadcast::channel(64);
            let state = AppState {
                workspace_root: PathBuf::from(".wf-cache"),
                ui_dist_dir: PathBuf::from("studio-ui/dist"),
                registry,
                progress_tx,
                auth_token: Some(token),
                allowed_origin: Some(origin.clone()),
                ui_error_html: None,
                active_builds: Default::default(),
                documents_dir_override: None,
            };
            let app = build_router(state);
            println!("WorldForge server listening on {origin}");
            axum::serve(listener, app).await?;
        }
        Commands::Plugin { action } => match action {
            PluginAction::List => {
                for p in registry.list() {
                    println!("{} — {}", p.id, p.name);
                }
            }
            PluginAction::Probe { id } => {
                let plugin = registry
                    .get(&id)
                    .ok_or_else(|| anyhow::anyhow!("unknown plugin id: {id}"))?;
                let ev = run_plugin_command(plugin, "probe", &[])?;
                println!("{}", serde_json::to_string_pretty(&ev)?);
            }
        },
    }
    Ok(())
}
