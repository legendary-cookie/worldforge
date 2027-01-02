use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
}

impl DiskCache {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn key_path(&self, namespace: &str, key: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        let digest = hex::encode(hasher.finalize());
        self.root.join(namespace).join(format!("{digest}.bin"))
    }

    pub fn get_bytes(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>> {
        let path = self.key_path(namespace, key);
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    pub fn get_bytes_bounded(
        &self,
        namespace: &str,
        key: &str,
        max_bytes: u64,
    ) -> Result<Option<Vec<u8>>> {
        let path = self.key_path(namespace, key);
        let meta = match fs::metadata(&path) {
            Ok(m) if m.is_file() => m,
            _ => return Ok(None),
        };
        if meta.len() > max_bytes {
            let _ = fs::remove_file(&path);
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    pub fn put_bytes(&self, namespace: &str, key: &str, bytes: &[u8]) -> Result<()> {
        let path = self.key_path(namespace, key);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut rand_bytes = [0u8; 8];
        let _ = getrandom::fill(&mut rand_bytes);
        let nonce = hex::encode(rand_bytes);
        let tmp_path = path.with_extension(format!("bin.{}.{nonce}.tmp", std::process::id()));
        fs::write(&tmp_path, bytes)?;
        fs::rename(&tmp_path, &path)?;
        // Enforce bounded disk quotas for external geocoder/boundary/aerial caches (P1-10 / v0.18.0 P0-03)
        if matches!(namespace, "nominatim" | "nominatim_boundary" | "osrm") {
            let _ = self.evict_namespace_if_over_quota(namespace, 2_000, 64 * 1024 * 1024);
        } else if namespace == "eox_s2_2024" {
            let _ = self.evict_namespace_if_over_quota(namespace, 4_000, 128 * 1024 * 1024);
        }
        Ok(())
    }

    pub fn evict_namespace_if_over_quota(
        &self,
        namespace: &str,
        max_files: usize,
        max_total_bytes: u64,
    ) -> Result<()> {
        let dir = self.root.join(namespace);
        if !dir.is_dir() {
            return Ok(());
        }
        let mut entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total_bytes = 0u64;
        for entry in fs::read_dir(&dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("bin") {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                let len = meta.len();
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                total_bytes = total_bytes.saturating_add(len);
                entries.push((path, len, mtime));
            }
        }
        if entries.len() <= max_files && total_bytes <= max_total_bytes {
            return Ok(());
        }
        entries.sort_by_key(|(_, _, mtime)| *mtime);
        let mut remaining_files = entries.len();
        for (path, len, _) in entries {
            if remaining_files <= max_files && total_bytes <= max_total_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                remaining_files = remaining_files.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
        Ok(())
    }
}
