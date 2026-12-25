use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEvent {
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Default, Clone)]
pub struct PluginRegistry {
    plugins: HashMap<String, PluginManifest>,
}

impl PluginRegistry {
    pub fn discover(plugins_root: &Path) -> Result<Self> {
        let mut plugins = HashMap::new();
        plugins.insert(
            "gltf".to_string(),
            PluginManifest {
                id: "gltf".to_string(),
                name: "Built-in glTF/GLB Exporter".to_string(),
                executable: "builtin".to_string(),
                dir: PathBuf::new(),
            },
        );
        plugins.insert(
            "beamng".to_string(),
            PluginManifest {
                id: "beamng".to_string(),
                name: "BeamNG.drive (.zip)".to_string(),
                executable: "builtin".to_string(),
                dir: PathBuf::new(),
            },
        );
        plugins.insert(
            "fs25".to_string(),
            PluginManifest {
                id: "fs25".to_string(),
                name: "Farming Simulator 22/25 (.zip)".to_string(),
                executable: "builtin".to_string(),
                dir: PathBuf::new(),
            },
        );
        plugins.insert(
            "minecraft".to_string(),
            PluginManifest {
                id: "minecraft".to_string(),
                name: "Minecraft Java (.zip)".to_string(),
                executable: "builtin".to_string(),
                dir: PathBuf::new(),
            },
        );
        if plugins_root.exists() {
            for entry in fs::read_dir(plugins_root)? {
                let entry = entry?;
                let manifest_path = entry.path().join("plugin.json");
                if manifest_path.exists() {
                    let mut manifest: PluginManifest =
                        serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
                    manifest.dir = entry.path();
                    plugins.insert(manifest.id.clone(), manifest);
                }
            }
        }
        Ok(Self { plugins })
    }

    pub fn list(&self) -> Vec<&PluginManifest> {
        self.plugins.values().collect()
    }

    pub fn get(&self, id: &str) -> Option<&PluginManifest> {
        self.plugins.get(id)
    }
}

pub fn run_plugin_command(
    plugin: &PluginManifest,
    subcmd: &str,
    args: &[&str],
) -> Result<PluginEvent> {
    if plugin.executable == "builtin" {
        return Ok(PluginEvent {
            status: "ok".to_string(),
            message: format!("{} ({subcmd}) ready", plugin.name),
            data: None,
        });
    }
    #[cfg_attr(target_os = "windows", allow(unused_mut))]
    let mut exe = plugin.dir.join(&plugin.executable);
    #[cfg(not(target_os = "windows"))]
    if !exe.exists()
        && let Some(stripped) = plugin.executable.strip_suffix(".exe")
    {
        let unix_exe = plugin.dir.join(stripped);
        if unix_exe.exists() {
            exe = unix_exe;
        }
    }
    let output = Command::new(&exe)
        .arg(subcmd)
        .args(args)
        .output()
        .with_context(|| format!("running {:?}", exe))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        if let Ok(event) = serde_json::from_str::<PluginEvent>(stdout.trim()) {
            anyhow::bail!("{}", event.message);
        }
        anyhow::bail!(
            "plugin {} failed: {}",
            plugin.id,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let event: PluginEvent = serde_json::from_str(stdout.trim())?;
    Ok(event)
}

/// Like `run_plugin_command`, but preserves a structured JSON `PluginEvent` (such as a failed
/// `ValidationReport`) even when the plugin exits non-zero.
pub fn run_plugin_command_structured(
    plugin: &PluginManifest,
    subcmd: &str,
    args: &[&str],
) -> Result<PluginEvent> {
    if plugin.executable == "builtin" {
        return Ok(PluginEvent {
            status: "ok".to_string(),
            message: format!("{} ({subcmd}) ready", plugin.name),
            data: None,
        });
    }
    #[cfg_attr(target_os = "windows", allow(unused_mut))]
    let mut exe = plugin.dir.join(&plugin.executable);
    #[cfg(not(target_os = "windows"))]
    if !exe.exists()
        && let Some(stripped) = plugin.executable.strip_suffix(".exe")
    {
        let unix_exe = plugin.dir.join(stripped);
        if unix_exe.exists() {
            exe = unix_exe;
        }
    }
    let output = Command::new(&exe)
        .arg(subcmd)
        .args(args)
        .output()
        .with_context(|| format!("running {:?}", exe))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Ok(event) = serde_json::from_str::<PluginEvent>(stdout.trim()) {
        return Ok(event);
    }
    if !output.status.success() {
        anyhow::bail!(
            "plugin {} failed: {}",
            plugin.id,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    anyhow::bail!("plugin {} returned invalid JSON output", plugin.id)
}
