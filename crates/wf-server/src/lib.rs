pub mod api;
pub mod atlas19;
pub mod plugin;

#[cfg(test)]
mod tests {
    use super::plugin::PluginRegistry;

    #[test]
    fn registry_always_includes_builtin_gltf() {
        let dir = tempfile::tempdir().unwrap();
        let reg = PluginRegistry::discover(dir.path()).unwrap();
        assert!(reg.get("gltf").is_some());
    }
}
