use std::path::{Path, PathBuf};

pub fn resolve_asset_dir(candidates: &[PathBuf]) -> PathBuf {
    for candidate in candidates {
        if candidate.exists() {
            return candidate.clone();
        }
    }
    candidates.last().cloned().unwrap_or_default()
}

/// Validates that a UI dist directory contains `index.html` AND all `/assets/...`
/// JS/CSS bundles referenced by `index.html` (preventing white-screen launches
/// caused by flattened resource layouts).
pub fn is_valid_ui_dist(dir: &Path) -> bool {
    let index_path = dir.join("index.html");
    let Ok(html) = std::fs::read_to_string(&index_path) else {
        return false;
    };
    let mut referenced_assets = 0usize;
    let mut rest = html.as_str();
    while let Some(pos) = rest.find("/assets/") {
        rest = &rest[pos + 1..];
        let end = rest.find(['"', '\'', ' ', '>']).unwrap_or(rest.len());
        let rel = &rest[..end];
        if !rel.is_empty() {
            referenced_assets += 1;
            if !dir.join(rel).is_file() {
                return false;
            }
        }
        rest = &rest[end..];
    }
    referenced_assets > 0 || dir.join("assets").is_dir()
}

pub fn resolve_ui_dist_dir(candidates: &[PathBuf]) -> PathBuf {
    for candidate in candidates {
        if is_valid_ui_dist(candidate) {
            return candidate.clone();
        }
    }
    resolve_asset_dir(candidates)
}

#[cfg(test)]
mod tests {
    use super::{is_valid_ui_dist, resolve_asset_dir, resolve_ui_dist_dir};
    use std::path::PathBuf;

    #[test]
    fn prefers_first_existing_candidate() {
        let cwd = std::env::current_dir().unwrap();
        let missing = PathBuf::from("nonexistent_dir_12345");
        let chosen = resolve_asset_dir(&[missing, cwd.clone()]);
        assert_eq!(chosen, cwd);
    }

    #[test]
    fn rejects_flattened_ui_dist_missing_assets_subdir() {
        let tmp = tempfile::tempdir().unwrap();
        let flattened = tmp.path().join("flattened");
        std::fs::create_dir_all(&flattened).unwrap();
        std::fs::write(
            flattened.join("index.html"),
            r#"<script type="module" src="/assets/app.js"></script>"#,
        )
        .unwrap();
        std::fs::write(flattened.join("app.js"), "console.log('flat');").unwrap();

        let valid = tmp.path().join("valid");
        std::fs::create_dir_all(valid.join("assets")).unwrap();
        std::fs::write(
            valid.join("index.html"),
            r#"<script type="module" src="/assets/app.js"></script>"#,
        )
        .unwrap();
        std::fs::write(valid.join("assets/app.js"), "console.log('ok');").unwrap();

        assert!(!is_valid_ui_dist(&flattened));
        assert!(is_valid_ui_dist(&valid));
        assert_eq!(resolve_ui_dist_dir(&[flattened, valid.clone()]), valid);
    }
}
