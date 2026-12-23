use std::path::PathBuf;

pub fn resolve_asset_dir(candidates: &[PathBuf]) -> PathBuf {
    for candidate in candidates {
        if candidate.exists() {
            return candidate.clone();
        }
    }
    candidates.last().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::resolve_asset_dir;
    use std::path::PathBuf;

    #[test]
    fn prefers_first_existing_candidate() {
        let cwd = std::env::current_dir().unwrap();
        let missing = PathBuf::from("nonexistent_dir_12345");
        let chosen = resolve_asset_dir(&[missing, cwd.clone()]);
        assert_eq!(chosen, cwd);
    }
}
