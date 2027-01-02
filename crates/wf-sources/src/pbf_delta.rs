//! Pure-Rust Incremental `.osc.gz` Delta Overlay Engine for Local `.osm.pbf` Extracts (`v0.17.0`).
//!
//! Instead of re-downloading an entire `89.94 GB` `planet-latest.osm.pbf` (or multi-GB Geofabrik
//! extract) and spending 45+ minutes rewriting 90 GB on SSD, WorldForge reads the PBF's embedded
//! `OSMHeader` replication timestamp/sequence, fetches ONLY the missing daily `.osc.gz` OsmChange
//! diffs (~50–150 MB/day for Planet Earth, ~1–15 MB/day for Geofabrik regions), and writes a
//! compact SHA-256-verified sorted binary sidecar (`<pbf>.wfdelta.bin` + `<pbf>.wfdelta.meta.json`)
//! without ever modifying or risking the base `.osm.pbf` archive.

use crate::osm::{
    MAX_REL_MEMBERS_INSPECTED, MAX_REL_OUTER_WAYS, MAX_STREAMING_RAW_WAY_REFS, MAX_TAG_VALUE_BYTES,
    PbfExtractFileLock, is_pbf_lock_conflict_error, is_regional_rel_interesting,
    is_relevant_pbf_node_tag_key, is_relevant_regional_tag_key, pbf_canonical_stem,
    pbf_extract_catalog, pbf_lock_path_for_file, read_validated_blob_from_header,
    read_validated_pbf_header,
};
use anyhow::Result;
use flate2::read::MultiGzDecoder;
use osmpbf::BlobDecode;
use quick_xml::Reader as XmlReader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const DELTA_MAGIC: &[u8; 8] = b"WFDLTA01";
const DELTA_FORMAT_VERSION: u32 = 2;

const MAX_XML_ATTRS_PER_ELEM: usize = 64;

/// Safety ceilings protecting memory, bandwidth, and decompression against malformed or huge diffs.
pub const MAX_DELTA_DIFFS_PER_RUN: u64 = 45;
pub const MAX_STATE_TXT_BYTES: usize = 16 * 1024;
pub const MAX_SINGLE_OSC_GZ_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB compressed
pub const MAX_SINGLE_OSC_XML_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB uncompressed
pub const MAX_SINGLE_XML_EVENT_BYTES: usize = 4 * 1024 * 1024; // 4 MiB max single XML event
pub const MAX_DELTA_NODES: usize = 60_000_000;
pub const MAX_DELTA_WAYS: usize = 10_000_000;
pub const MAX_DELTA_RELS: usize = 500_000;
pub const MAX_DELTA_TAG_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_DELTA_TOTAL_WAY_REFS: usize = 100_000_000;
pub const MAX_DELTA_TOTAL_REL_OUTERS: usize = 4_000_000;
#[cfg(target_pointer_width = "64")]
pub const MAX_DELTA_TOTAL_MEM_BYTES: u64 = 8 * 1024 * 1024 * 1024; // 8 GiB conservative peak RAM cap (incl. HashMap capacity & serialization sort buffers)
#[cfg(not(target_pointer_width = "64"))]
pub const MAX_DELTA_TOTAL_MEM_BYTES: u64 = 1536 * 1024 * 1024;

#[derive(Debug)]
pub struct PbfDeltaLockConflictError(pub String);

impl std::fmt::Display for PbfDeltaLockConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PbfDeltaLockConflictError {}

pub fn is_pbf_delta_lock_conflict_error(err: &anyhow::Error) -> bool {
    err.downcast_ref::<PbfDeltaLockConflictError>().is_some() || is_pbf_lock_conflict_error(err)
}

pub fn pbf_delta_paths(pbf_path: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let os = pbf_path.as_os_str();
    let mut bin = os.to_os_string();
    bin.push(".wfdelta.bin");
    let mut meta = os.to_os_string();
    meta.push(".wfdelta.meta.json");
    let lock = pbf_lock_path_for_file(pbf_path);
    (PathBuf::from(bin), PathBuf::from(meta), lock)
}

fn pbf_delta_gen_filename(pbf_path: &Path, gen_hex: &str) -> String {
    let base_name = pbf_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("local.osm.pbf");
    format!("{base_name}.wfdelta.g{gen_hex}.bin")
}

fn resolve_validated_delta_bin_path(pbf_path: &Path, delta_filename: &str) -> Option<PathBuf> {
    let base_name = pbf_path.file_name().and_then(|n| n.to_str())?;
    // P4-05: Reject directory separators and traversal components without banning valid
    // consecutive dots inherited from a legitimate basename (e.g. `region..2026.osm.pbf`).
    if base_name.is_empty()
        || base_name == "."
        || base_name == ".."
        || base_name.contains('/')
        || base_name.contains('\\')
        || delta_filename.is_empty()
        || delta_filename == "."
        || delta_filename == ".."
        || delta_filename.contains('/')
        || delta_filename.contains('\\')
    {
        return None;
    }
    let expected_prefix = format!("{base_name}.wfdelta.g");
    if !delta_filename.starts_with(&expected_prefix) || !delta_filename.ends_with(".bin") {
        return None;
    }
    let hex_part = &delta_filename[expected_prefix.len()..delta_filename.len() - 4];
    if hex_part.is_empty()
        || hex_part.len() > 32
        || !hex_part.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(pbf_path.with_file_name(delta_filename))
}

fn reject_reparse_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if m.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("Refusing symlink sidecar path: {}", path.display()),
                ));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
                if (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("Refusing NTFS reparse sidecar path: {}", path.display()),
                    ));
                }
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn remove_file_safe_no_reparse(path: &Path) -> std::io::Result<()> {
    reject_reparse_if_exists(path)?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn is_hex_token(s: &str, min_len: usize, max_len: usize) -> bool {
    (min_len..=max_len).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_sha256_hex(s: &str) -> bool {
    is_hex_token(s, 64, 64)
}

fn parent_dir_or_dot(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Strict allowlist for sidecar cleanup (P3-01): ONLY matches exact WorldForge delta sidecar
/// filenames so unrelated user files (e.g. `map.pbf.wfdelta.backup.bin`) are NEVER deleted.
fn is_recognized_delta_sidecar_artifact(base_name: &str, name_str: &str) -> bool {
    // 1. Immutable v2 generation binary: `<base>.wfdelta.g<1..=32 hex>.bin`
    let gen_prefix = format!("{base_name}.wfdelta.g");
    if let Some(rest) = name_str.strip_prefix(&gen_prefix)
        && let Some(hex_part) = rest.strip_suffix(".bin")
        && is_hex_token(hex_part, 1, 32)
    {
        return true;
    }
    // 2. Legacy v1 binary: `<base>.wfdelta.bin`
    if name_str == format!("{base_name}.wfdelta.bin") {
        return true;
    }
    // 3. Atomic temp / legacy backup files with exact hex suffix:
    for prefix in [
        format!("{base_name}.wfdelta.meta.json.tmp."),
        format!("{base_name}.wfdelta.meta.json.bak."),
        format!("{base_name}.wfdelta.bin.tmp."),
        format!("{base_name}.wfdelta.bin.bak."),
    ] {
        if let Some(hex_part) = name_str.strip_prefix(&prefix)
            && is_hex_token(hex_part, 1, 32)
        {
            return true;
        }
    }
    false
}

fn cleanup_stale_delta_bins(pbf_path: &Path, keep_filename: Option<&str>) {
    let parent = parent_dir_or_dot(pbf_path);
    let Some(base_name) = pbf_path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let Ok(rd) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if keep_filename.is_some_and(|k| k == name_str) {
            continue;
        }
        if is_recognized_delta_sidecar_artifact(base_name, name_str) {
            let _ = remove_file_safe_no_reparse(&entry.path());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PbfDeltaMeta {
    pub format_version: u32,
    pub base_bytes: u64,
    pub base_fingerprint_sha256: String,
    pub base_replication_timestamp: Option<i64>,
    pub base_replication_sequence: Option<u64>,
    pub base_mtime_unix: u64,
    pub replication_base_url: String,
    pub cadence: String,
    pub start_sequence: u64,
    pub current_sequence: u64,
    pub current_timestamp_unix: i64,
    pub applied_diffs: u64,
    pub delta_filename: String,
    pub delta_sha256: String,
    pub delta_bytes: u64,
    pub node_count: u64,
    pub way_count: u64,
    pub rel_count: u64,
    #[serde(default)]
    pub deleted_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PbfLocalReplicationInfo {
    pub base_bytes: u64,
    pub base_mtime_unix: u64,
    pub base_timestamp_unix: Option<i64>,
    pub base_sequence: Option<u64>,
    pub replication_base_url: Option<String>,
    pub cadence: String,
    pub delta_active: bool,
    pub delta_sequence: Option<u64>,
    pub delta_timestamp_unix: Option<i64>,
    pub delta_bytes: u64,
    pub applied_diffs: u64,
    pub pbf_generation_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PbfDeltaCheckResult {
    pub path: String,
    pub supported: bool,
    pub reason: Option<String>,
    pub replication_base_url: Option<String>,
    pub cadence: String,
    pub base_bytes: u64,
    pub base_timestamp_unix: Option<i64>,
    pub local_sequence: Option<u64>,
    pub local_timestamp_unix: Option<i64>,
    pub remote_sequence: Option<u64>,
    pub remote_timestamp_unix: Option<i64>,
    pub pending_diffs: u64,
    pub behind_hours: Option<u64>,
    pub outdated_summary: Option<String>,
    pub est_download_mb: u64,
    pub delta_active: bool,
    pub delta_bytes: u64,
    pub applied_diffs_total: u64,
    pub recommend_full_refresh: bool,
    pub pbf_generation_key: String,
}

/// Canonical cryptographic generation token binding build/export freshness to the exact base PBF
/// snapshot AND active delta overlay (identical across settings cache, delta checks, and builds).
pub fn format_pbf_generation_key(
    base_bytes: u64,
    base_fingerprint_sha256: &str,
    delta_active: bool,
    delta_sequence: Option<u64>,
    delta_sha256: Option<&str>,
    delta_bytes: u64,
) -> String {
    let fp_short: String = base_fingerprint_sha256.chars().take(16).collect();
    if delta_active {
        let d_short: String = delta_sha256
            .map(|s| s.chars().take(16).collect())
            .unwrap_or_else(|| "-".to_string());
        format!(
            "v2:{base_bytes}:{fp_short}:1:{}:{d_short}:{delta_bytes}",
            delta_sequence.unwrap_or(0)
        )
    } else {
        format!("v2:{base_bytes}:{fp_short}:0:0:-:0")
    }
}

#[derive(Debug, Clone, Default)]
pub struct PbfDeltaApplyProgress {
    pub current_diff: u64,
    pub total_diffs: u64,
    pub sequence: u64,
    pub downloaded_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PbfDeltaApplyResult {
    pub path: String,
    pub applied_now: u64,
    pub downloaded_bytes: u64,
    pub updated_nodes: u64,
    pub updated_ways: u64,
    pub updated_rels: u64,
    pub deleted_elements: u64,
    pub status: PbfDeltaCheckResult,
}

pub fn replication_cadence_from_url(url: &str) -> &'static str {
    let lower = url.trim().trim_end_matches('/').to_ascii_lowercase();
    if lower.ends_with("/replication/minute") {
        "minute"
    } else if lower.ends_with("/replication/hour") {
        "hour"
    } else {
        "day"
    }
}

fn cadence_lookback_window(cadence: &str) -> u64 {
    match cadence {
        "minute" => 60 * 24 * 7,
        "hour" => 24 * 60,
        _ => 365,
    }
}

fn cadence_noun(cadence: &str) -> &'static str {
    match cadence {
        "minute" => "minutely",
        "hour" => "hourly",
        _ => "daily",
    }
}

fn format_lag_human(behind_secs: i64) -> String {
    if behind_secs <= 0 {
        return "up to date".to_string();
    }
    let hours = (behind_secs as u64) / 3600;
    if hours >= 48 {
        format!("{} days behind", hours / 24)
    } else if hours >= 24 {
        let rem = hours % 24;
        if rem > 0 {
            format!("1 day {rem}h behind")
        } else {
            "1 day behind".to_string()
        }
    } else if hours >= 1 {
        format!("{hours} hour{} behind", if hours == 1 { "" } else { "s" })
    } else {
        let mins = ((behind_secs as u64) / 60).max(1);
        format!("{mins} min behind")
    }
}

fn format_utc_date_ymd(ts: i64) -> String {
    let z = ts.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn file_mtime_unix(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// Validates that a replication base URL points strictly to a trusted OSM/Geofabrik HTTPS endpoint
/// (or loopback in tests when `require_https == false`), preventing SSRF or path traversal.
pub fn normalize_and_validate_replication_url(raw: &str, require_https: bool) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") {
        return None;
    }
    // Upgrade legacy Geofabrik / OSM `http://` PBF header replication URLs to `https://`
    let normalized = if require_https && let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    let parsed = reqwest::Url::parse(&normalized).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path();
    if path.contains("..") || parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    if require_https {
        if parsed.scheme() != "https" {
            return None;
        }
        let trusted = match host.as_str() {
            "planet.openstreetmap.org" | "planet.osm.org" => {
                path == "/replication/day"
                    || path == "/replication/hour"
                    || path == "/replication/minute"
            }
            "download.geofabrik.de" => {
                (path.ends_with("-updates") || path.ends_with("/updates")) && path.starts_with('/')
            }
            _ => false,
        };
        if !trusted {
            return None;
        }
    } else if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return None;
    }
    Some(parsed.as_str().trim_end_matches('/').to_string())
}

fn infer_replication_url_from_filename(pbf_path: &Path) -> Option<String> {
    let fname = pbf_path
        .file_name()
        .and_then(|n| n.to_str())?
        .to_ascii_lowercase();
    if fname == "planet-latest.osm.pbf"
        || fname.starts_with("planet-") && fname.ends_with(".osm.pbf")
    {
        return Some("https://planet.openstreetmap.org/replication/day".to_string());
    }
    for spec in pbf_extract_catalog() {
        let canonical = format!("{}-latest.osm.pbf", pbf_canonical_stem(spec));
        let url_fname = spec
            .url
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if fname == canonical || (!url_fname.is_empty() && fname == url_fname) {
            if spec.key == "EARTH" {
                return Some("https://planet.openstreetmap.org/replication/day".to_string());
            }
            if let Some(base) = spec.url.strip_suffix("-latest.osm.pbf")
                && base.starts_with("https://download.geofabrik.de/")
            {
                return Some(format!("{base}-updates"));
            }
        }
    }
    None
}

fn build_delta_http_client(require_https: bool) -> Result<reqwest::Client> {
    let redirect = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects during OSM replication request");
        }
        let scheme = attempt.url().scheme().to_string();
        let host = attempt
            .url()
            .host_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if require_https {
            if scheme != "https" {
                return attempt.error("Refusing non-HTTPS redirect during OSM replication request");
            }
            if !matches!(
                host.as_str(),
                "planet.openstreetmap.org"
                    | "planet.osm.org"
                    | "download.geofabrik.de"
                    | "osm-planet-eu-central-1.s3.amazonaws.com"
                    | "osm-planet-eu-central-1.s3.dualstack.eu-central-1.amazonaws.com"
                    | "osm-planet-us-west-2.s3.amazonaws.com"
                    | "osm-planet-us-west-2.s3.dualstack.us-west-2.amazonaws.com"
            ) {
                return attempt.error(format!(
                    "Refusing untrusted redirect host during OSM replication request: {host}"
                ));
            }
        } else if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
            return attempt.error(format!(
                "Refusing untrusted redirect host in delta test mode: {host}"
            ));
        }
        attempt.follow()
    });
    Ok(reqwest::Client::builder()
        .user_agent("WorldForge/0.18.0 (+https://github.com/legendary-cookie/worldforge)")
        .redirect(redirect)
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()?)
}

/// Parses an ISO-8601 UTC replication timestamp (`2026-12-27T00\:00\:00Z` or `2026-12-27T00:00:00Z`)
/// into Unix seconds using Howard Hinnant's exact civil-to-days algorithm.
pub fn parse_osm_replication_timestamp(raw: &str) -> Option<i64> {
    let cleaned = raw.trim().replace("\\:", ":");
    let b = cleaned.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let parse_num = |s: &[u8]| -> Option<i64> {
        if !s.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(s).ok()?.parse::<i64>().ok()
    };
    let year = parse_num(&b[0..4])?;
    let month = u32::try_from(parse_num(&b[5..7])?).ok()?;
    let day = u32::try_from(parse_num(&b[8..10])?).ok()?;
    let hour = parse_num(&b[11..13])?;
    let minute = parse_num(&b[14..16])?;
    let second = parse_num(&b[17..19])?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if day < 1 || day > max_day {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicationState {
    pub sequence_number: u64,
    pub timestamp_unix: i64,
}

pub fn parse_replication_state_txt(text: &str) -> Option<ReplicationState> {
    let mut seq: Option<u64> = None;
    let mut ts: Option<i64> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "sequenceNumber" => {
                    seq = v.trim().parse::<u64>().ok();
                }
                "timestamp" => {
                    ts = parse_osm_replication_timestamp(v);
                }
                _ => {}
            }
        }
    }
    Some(ReplicationState {
        sequence_number: seq?,
        timestamp_unix: ts?,
    })
}

pub fn replication_seq_subpath(seq: u64) -> String {
    let a = seq / 1_000_000;
    let b = (seq / 1_000) % 1_000;
    let c = seq % 1_000;
    format!("{a:03}/{b:03}/{c:03}")
}

/// OS-level file identity captured from an open handle's metadata so mid-stream in-place edits
/// (anywhere in the file) and Unix unlink/rename replacements are always detected (P4-01).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PbfFileIdentity {
    pub len: u64,
    pub mtime_nanos: u128,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
    #[cfg(unix)]
    pub ctime: i64,
    #[cfg(unix)]
    pub ctime_nsec: i64,
    #[cfg(windows)]
    pub creation_time: u64,
    #[cfg(windows)]
    pub last_write_time: u64,
}

impl PbfFileIdentity {
    fn from_metadata(meta: &std::fs::Metadata) -> Self {
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                len: meta.len(),
                mtime_nanos,
                dev: meta.dev(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            Self {
                len: meta.len(),
                mtime_nanos,
                creation_time: meta.creation_time(),
                last_write_time: meta.last_write_time(),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self {
                len: meta.len(),
                mtime_nanos,
            }
        }
    }
}

#[derive(Debug, Clone)]
struct BasePbfHeaderMeta {
    base_bytes: u64,
    base_mtime_unix: u64,
    base_identity: PbfFileIdentity,
    base_fingerprint_sha256: String,
    replication_timestamp: Option<i64>,
    replication_sequence: Option<u64>,
    replication_base_url: Option<String>,
    header_had_explicit_base_url: bool,
}

fn compute_base_pbf_fingerprint(
    file: &mut std::fs::File,
    file_len: u64,
    rep_ts: Option<i64>,
    rep_seq: Option<u64>,
    rep_url: Option<&str>,
) -> Result<String> {
    const SAMPLE_LEN: usize = 64 * 1024;
    let mut hasher = Sha256::new();
    hasher.update(b"WFPBFFP1");
    hasher.update(file_len.to_le_bytes());
    hasher.update(rep_ts.unwrap_or(i64::MIN).to_le_bytes());
    hasher.update(rep_seq.unwrap_or(u64::MAX).to_le_bytes());
    if let Some(u) = rep_url {
        hasher.update((u.len() as u64).to_le_bytes());
        hasher.update(u.as_bytes());
    } else {
        hasher.update(0u64.to_le_bytes());
    }

    let mut buf = vec![0u8; SAMPLE_LEN];
    let mut read_window = |offset: u64| -> Result<()> {
        let to_read = (file_len.saturating_sub(offset)).min(SAMPLE_LEN as u64) as usize;
        if to_read == 0 {
            return Ok(());
        }
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut buf[..to_read])?;
        hasher.update(offset.to_le_bytes());
        hasher.update((to_read as u64).to_le_bytes());
        hasher.update(&buf[..to_read]);
        Ok(())
    };
    read_window(0)?;
    if file_len > (SAMPLE_LEN as u64) * 2 {
        read_window((file_len / 2).saturating_sub((SAMPLE_LEN / 2) as u64))?;
    }
    if file_len > SAMPLE_LEN as u64 {
        read_window(file_len.saturating_sub(SAMPLE_LEN as u64))?;
    }
    Ok(hex::encode(hasher.finalize()))
}

fn read_base_pbf_header_meta(pbf_path: &Path, require_https: bool) -> Result<BasePbfHeaderMeta> {
    let file = std::fs::File::open(pbf_path)?;
    read_base_pbf_header_meta_from_file(&file, pbf_path, require_https)
}

fn read_base_pbf_header_meta_from_file(
    pinned_file: &std::fs::File,
    pbf_path: &Path,
    require_https: bool,
) -> Result<BasePbfHeaderMeta> {
    let meta = pinned_file.metadata()?;
    if !meta.is_file() {
        anyhow::bail!("Local .osm.pbf path is not a regular file");
    }
    let file_len = meta.len();
    let base_mtime_unix = file_mtime_unix(&meta);
    let base_identity = PbfFileIdentity::from_metadata(&meta);
    let mut file = pinned_file.try_clone()?;
    file.seek(SeekFrom::Start(0))?;
    let mut replication_timestamp = None;
    let mut replication_sequence = None;
    let mut replication_base_url = None;
    let mut header_had_explicit_base_url = false;

    // Inspect up to the first 4 blobs (OSMHeader is virtually always blob 0) — takes <2 ms even on 90 GB!
    let mut cur_offset = 0u64;
    for _ in 0..4 {
        let Some(hdr) = read_validated_pbf_header(&mut file, cur_offset, file_len)? else {
            break;
        };
        if hdr.blob_type == "OSMHeader" {
            let blob = read_validated_blob_from_header(&mut file, &hdr)?;
            if let BlobDecode::OsmHeader(hb) = blob.decode()? {
                replication_timestamp = hb.osmosis_replication_timestamp();
                replication_sequence = hb
                    .osmosis_replication_sequence_number()
                    .and_then(|v| u64::try_from(v).ok());
                if let Some(url) = hb.osmosis_replication_base_url() {
                    replication_base_url =
                        normalize_and_validate_replication_url(url, require_https);
                    header_had_explicit_base_url = replication_base_url.is_some();
                }
            }
            break;
        }
        cur_offset = hdr.next_offset;
        file.seek(SeekFrom::Start(cur_offset))?;
    }

    if replication_base_url.is_none() && require_https {
        replication_base_url = infer_replication_url_from_filename(pbf_path);
    }

    let base_fingerprint_sha256 = compute_base_pbf_fingerprint(
        &mut file,
        file_len,
        replication_timestamp,
        replication_sequence,
        replication_base_url.as_deref(),
    )?;

    Ok(BasePbfHeaderMeta {
        base_bytes: file_len,
        base_mtime_unix,
        base_identity,
        base_fingerprint_sha256,
        replication_timestamp,
        replication_sequence,
        replication_base_url,
        header_had_explicit_base_url,
    })
}

fn read_valid_delta_meta_for_base(
    pbf_path: &Path,
    base: &BasePbfHeaderMeta,
) -> Option<(PbfDeltaMeta, PathBuf)> {
    let (_, meta_path, _) = pbf_delta_paths(pbf_path);
    if reject_reparse_if_exists(&meta_path).is_err() {
        return None;
    }
    let raw = std::fs::read_to_string(&meta_path).ok()?;
    let dm: PbfDeltaMeta = serde_json::from_str(&raw).ok()?;
    if dm.format_version != DELTA_FORMAT_VERSION
        || !is_valid_sha256_hex(&dm.base_fingerprint_sha256)
        || !is_valid_sha256_hex(&dm.delta_sha256)
        || dm.base_bytes != base.base_bytes
        || dm.base_fingerprint_sha256 != base.base_fingerprint_sha256
        || dm.base_replication_timestamp != base.replication_timestamp
        || dm.base_replication_sequence != base.replication_sequence
    {
        return None;
    }
    if let Some(ref base_url) = base.replication_base_url
        && base.header_had_explicit_base_url
        && !dm.replication_base_url.eq_ignore_ascii_case(base_url)
    {
        return None;
    }
    let bin_path = resolve_validated_delta_bin_path(pbf_path, &dm.delta_filename)?;
    if reject_reparse_if_exists(&bin_path).is_err() {
        return None;
    }
    let bin_fs = std::fs::metadata(&bin_path).ok()?;
    if !bin_fs.is_file() || dm.delta_bytes != bin_fs.len() {
        return None;
    }
    Some((dm, bin_path))
}

/// Fast local-only inspection (no network calls) used by `GET /api/app/settings` and UI cards.
pub fn inspect_pbf_local_replication_info(pbf_path: &Path) -> Result<PbfLocalReplicationInfo> {
    let base = read_base_pbf_header_meta(pbf_path, true)?;
    let dm = read_valid_delta_meta_for_base(pbf_path, &base).map(|(m, _)| m);
    let rep_url = dm
        .as_ref()
        .map(|d| d.replication_base_url.clone())
        .or(base.replication_base_url);
    let cadence = dm.as_ref().map(|d| d.cadence.clone()).unwrap_or_else(|| {
        rep_url.as_deref().map_or_else(
            || "day".to_string(),
            |u| replication_cadence_from_url(u).to_string(),
        )
    });
    let pbf_generation_key = format_pbf_generation_key(
        base.base_bytes,
        &base.base_fingerprint_sha256,
        dm.is_some(),
        dm.as_ref().map(|d| d.current_sequence),
        dm.as_ref().map(|d| d.delta_sha256.as_str()),
        dm.as_ref().map_or(0, |d| d.delta_bytes),
    );
    Ok(PbfLocalReplicationInfo {
        base_bytes: base.base_bytes,
        base_mtime_unix: base.base_mtime_unix,
        base_timestamp_unix: base.replication_timestamp,
        base_sequence: base.replication_sequence,
        replication_base_url: rep_url,
        cadence,
        delta_active: dm.is_some(),
        delta_sequence: dm.as_ref().map(|d| d.current_sequence),
        delta_timestamp_unix: dm.as_ref().map(|d| d.current_timestamp_unix),
        delta_bytes: dm.as_ref().map_or(0, |d| d.delta_bytes),
        applied_diffs: dm.as_ref().map_or(0, |d| d.applied_diffs),
        pbf_generation_key,
    })
}

/// Deletes sidecar delta overlay files for `pbf_path` (acquiring the shared `<pbf>.lock`
/// cross-process lease). Never touches `pbf_path`.
pub fn remove_pbf_delta_sidecars(pbf_path: &Path) -> Result<()> {
    let _lock = PbfExtractFileLock::try_acquire_for_pbf(pbf_path)?;
    let (legacy_bin, meta_path, _) = pbf_delta_paths(pbf_path);
    // P4-02: Remove legacy binary first so an error there does not half-deactivate the active manifest.
    remove_file_safe_no_reparse(&legacy_bin)?;
    remove_file_safe_no_reparse(&meta_path)?;
    cleanup_stale_delta_bins(pbf_path, None);
    Ok(())
}

/// Sidecar cleanup called strictly while the caller ALREADY holds `PbfExtractFileLock` (`<pbf>.lock`)
/// during base-file replacement (P0-01).
pub(crate) fn remove_pbf_delta_sidecars_while_locked(pbf_path: &Path) {
    let (legacy_bin, meta_path, _) = pbf_delta_paths(pbf_path);
    let _ = remove_file_safe_no_reparse(&meta_path);
    let _ = remove_file_safe_no_reparse(&legacy_bin);
    cleanup_stale_delta_bins(pbf_path, None);
}

async fn fetch_state_txt(
    client: &reqwest::Client,
    url: &str,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<Option<ReplicationState>> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Delta update check cancelled by user");
    }
    let resp = client.get(url).send().await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        anyhow::bail!(
            "Replication server returned HTTP {} for {url}",
            resp.status().as_u16()
        );
    }
    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_STATE_TXT_BYTES {
        anyhow::bail!("Replication state.txt exceeded safe size ceiling");
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| anyhow::anyhow!("Replication state.txt was not valid UTF-8"))?;
    let parsed = parse_replication_state_txt(text)
        .ok_or_else(|| anyhow::anyhow!("Could not parse replication state.txt from {url}"))?;
    Ok(Some(parsed))
}

/// Binary-searches `seq` across a cadence-appropriate lookback window to locate the latest sequence
/// whose timestamp is `<= target_ts` (used for Planet `planet-dump-ng` snapshots that embed
/// `osmosis_replication_timestamp` without `osmosis_replication_sequence_number`).
async fn locate_sequence_for_timestamp(
    client: &reqwest::Client,
    base_url: &str,
    cadence: &str,
    latest: ReplicationState,
    target_ts: i64,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<ReplicationState> {
    if target_ts >= latest.timestamp_unix {
        return Ok(latest);
    }
    let window = cadence_lookback_window(cadence);
    let mut lo = latest.sequence_number.saturating_sub(window);
    let mut hi = latest.sequence_number;
    let mut best: Option<ReplicationState> = None;
    let mut probes = 0u32;
    while lo <= hi && probes < 24 {
        probes += 1;
        let mid = lo + (hi - lo) / 2;
        let url = format!("{base_url}/{}.state.txt", replication_seq_subpath(mid));
        match fetch_state_txt(client, &url, cancel).await? {
            None => {
                // Sequence predates server retention window -> move lower bound forward
                lo = mid.saturating_add(1);
            }
            Some(st) => {
                if st.timestamp_unix <= target_ts {
                    best = Some(st);
                    if mid == u64::MAX {
                        break;
                    }
                    lo = mid + 1;
                } else {
                    if mid == 0 {
                        break;
                    }
                    hi = mid - 1;
                }
            }
        }
    }
    best.ok_or_else(|| {
        anyhow::anyhow!(
            "Could not match local PBF snapshot date against upstream {} replication history (snapshot may predate lookback window; use Full Redownload).",
            cadence_noun(cadence)
        )
    })
}

pub async fn check_pbf_delta_update(
    pbf_path: &Path,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<PbfDeltaCheckResult> {
    check_pbf_delta_update_inner(pbf_path, None, true, cancel).await
}

async fn check_pbf_delta_with_base(
    pbf_path: &Path,
    base: &BasePbfHeaderMeta,
    existing_meta: Option<&PbfDeltaMeta>,
    override_base_url: Option<&str>,
    require_https: bool,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<PbfDeltaCheckResult> {
    let path_str = pbf_path.to_string_lossy().to_string();
    let pbf_generation_key = format_pbf_generation_key(
        base.base_bytes,
        &base.base_fingerprint_sha256,
        existing_meta.is_some(),
        existing_meta.map(|d| d.current_sequence),
        existing_meta.map(|d| d.delta_sha256.as_str()),
        existing_meta.map_or(0, |d| d.delta_bytes),
    );
    let rep_url = if let Some(ov) = override_base_url {
        normalize_and_validate_replication_url(ov, require_https)
    } else {
        existing_meta
            .and_then(|d| {
                normalize_and_validate_replication_url(&d.replication_base_url, require_https)
            })
            .or_else(|| base.replication_base_url.clone())
    };

    let Some(base_url) = rep_url else {
        return Ok(PbfDeltaCheckResult {
            path: path_str,
            supported: false,
            reason: Some(
                "This custom .osm.pbf has no trusted Planet/Geofabrik replication URL in its header. Use Planet or Geofabrik extracts for 1-click incremental delta updates."
                    .to_string(),
            ),
            replication_base_url: None,
            cadence: "day".to_string(),
            base_bytes: base.base_bytes,
            base_timestamp_unix: base.replication_timestamp,
            local_sequence: base.replication_sequence,
            local_timestamp_unix: base.replication_timestamp,
            remote_sequence: None,
            remote_timestamp_unix: None,
            pending_diffs: 0,
            behind_hours: None,
            outdated_summary: Some(
                "Missing OSM replication URL/timestamp metadata in PBF header — cannot calculate upstream diffs."
                    .to_string(),
            ),
            est_download_mb: 0,
            delta_active: existing_meta.is_some(),
            delta_bytes: existing_meta.map_or(0, |d| d.delta_bytes),
            applied_diffs_total: existing_meta.map_or(0, |d| d.applied_diffs),
            recommend_full_refresh: false,
            pbf_generation_key,
        });
    };

    let cadence = replication_cadence_from_url(&base_url).to_string();
    let client = build_delta_http_client(require_https)?;
    let remote = fetch_state_txt(&client, &format!("{base_url}/state.txt"), cancel.as_ref())
        .await?
        .ok_or_else(|| {
            anyhow::anyhow!("Replication state.txt not found at {base_url}/state.txt")
        })?;

    // P1-02: Only trust base.replication_sequence when the header explicitly declared the SAME
    // replication feed URL; NEVER fall back to filesystem mtime for sequence resolution!
    let header_seq_authoritative = override_base_url.is_none()
        && base.header_had_explicit_base_url
        && base
            .replication_base_url
            .as_deref()
            .is_some_and(|u| u.eq_ignore_ascii_case(&base_url));

    let (local_seq, local_ts) = if let Some(dm) = existing_meta {
        if !dm.replication_base_url.eq_ignore_ascii_case(&base_url) {
            return Ok(PbfDeltaCheckResult {
                path: path_str,
                supported: false,
                reason: Some(
                    "Existing delta overlay targets a different replication feed URL. Reset Delta before checking again."
                        .to_string(),
                ),
                replication_base_url: Some(base_url),
                cadence,
                base_bytes: base.base_bytes,
                base_timestamp_unix: base.replication_timestamp,
                local_sequence: Some(dm.current_sequence),
                local_timestamp_unix: Some(dm.current_timestamp_unix),
                remote_sequence: Some(remote.sequence_number),
                remote_timestamp_unix: Some(remote.timestamp_unix),
                pending_diffs: 0,
                behind_hours: None,
                outdated_summary: Some(
                    "Delta feed mismatch — reset delta overlay first.".to_string(),
                ),
                est_download_mb: 0,
                delta_active: true,
                delta_bytes: dm.delta_bytes,
                applied_diffs_total: dm.applied_diffs,
                recommend_full_refresh: false,
                pbf_generation_key,
            });
        }
        (dm.current_sequence, dm.current_timestamp_unix)
    } else if header_seq_authoritative && let Some(seq) = base.replication_sequence {
        let ts = if let Some(t) = base.replication_timestamp {
            t
        } else {
            fetch_state_txt(
                &client,
                &format!("{base_url}/{}.state.txt", replication_seq_subpath(seq)),
                cancel.as_ref(),
            )
            .await?
            .map_or(remote.timestamp_unix, |st| st.timestamp_unix)
        };
        (seq, ts)
    } else if let Some(target_ts) = base.replication_timestamp {
        let matched = locate_sequence_for_timestamp(
            &client,
            &base_url,
            &cadence,
            remote,
            target_ts,
            cancel.as_ref(),
        )
        .await?;
        (matched.sequence_number, target_ts)
    } else {
        return Ok(PbfDeltaCheckResult {
            path: path_str,
            supported: false,
            reason: Some(
                "Base .osm.pbf header has no authoritative OSM replication timestamp or verified sequence number. Use Full Redownload for a fresh snapshot."
                    .to_string(),
            ),
            replication_base_url: Some(base_url),
            cadence,
            base_bytes: base.base_bytes,
            base_timestamp_unix: None,
            local_sequence: base.replication_sequence,
            local_timestamp_unix: None,
            remote_sequence: Some(remote.sequence_number),
            remote_timestamp_unix: Some(remote.timestamp_unix),
            pending_diffs: 0,
            behind_hours: None,
            outdated_summary: Some(
                "Missing snapshot timestamp in PBF header — cannot determine how many days behind upstream it is."
                    .to_string(),
            ),
            est_download_mb: 0,
            delta_active: false,
            delta_bytes: 0,
            applied_diffs_total: 0,
            recommend_full_refresh: false,
            pbf_generation_key,
        });
    };

    // P1-02: Explicitly reject inconsistent ahead-of-upstream sequences instead of pretending 0 pending!
    if local_seq > remote.sequence_number {
        return Ok(PbfDeltaCheckResult {
            path: path_str,
            supported: false,
            reason: Some(format!(
                "Local sequence #{local_seq} is ahead of upstream #{} on {base_url} (feed cadence mismatch or mirror lag); refusing to apply diffs.",
                remote.sequence_number
            )),
            replication_base_url: Some(base_url),
            cadence,
            base_bytes: base.base_bytes,
            base_timestamp_unix: base.replication_timestamp,
            local_sequence: Some(local_seq),
            local_timestamp_unix: Some(local_ts),
            remote_sequence: Some(remote.sequence_number),
            remote_timestamp_unix: Some(remote.timestamp_unix),
            pending_diffs: 0,
            behind_hours: None,
            outdated_summary: Some(format!(
                "Snapshot sequence #{local_seq} is ahead of mirror #{} — mirror lag or mismatched feed.",
                remote.sequence_number
            )),
            est_download_mb: 0,
            delta_active: existing_meta.is_some(),
            delta_bytes: existing_meta.map_or(0, |d| d.delta_bytes),
            applied_diffs_total: existing_meta.map_or(0, |d| d.applied_diffs),
            recommend_full_refresh: false,
            pbf_generation_key,
        });
    }

    let pending_diffs = remote.sequence_number - local_seq;
    let per_diff_mb: u64 =
        if base_url.contains("planet.openstreetmap.org") || base_url.contains("planet.osm.org") {
            match cadence.as_str() {
                "minute" => 1,
                "hour" => 4,
                _ => 95,
            }
        } else if base.base_bytes >= 10 * 1024 * 1024 * 1024 {
            22
        } else if base.base_bytes >= 1024 * 1024 * 1024 {
            6
        } else {
            1
        };
    let est_download_mb = pending_diffs.saturating_mul(per_diff_mb);
    let recommend_full_refresh = pending_diffs > MAX_DELTA_DIFFS_PER_RUN;
    let behind_secs = remote.timestamp_unix.saturating_sub(local_ts).max(0);
    let behind_hours = if pending_diffs > 0 {
        Some(((behind_secs as u64) / 3600).max(1))
    } else {
        Some(0)
    };
    let lag_human = format_lag_human(behind_secs);
    let local_ymd = format_utc_date_ymd(local_ts);
    let remote_ymd = format_utc_date_ymd(remote.timestamp_unix);
    let noun = cadence_noun(&cadence);
    let outdated_summary = if pending_diffs == 0 {
        Some(format!(
            "Up to date through {local_ymd} (#{local_seq}) — no missing {noun} OSM road, building, or place edits."
        ))
    } else if recommend_full_refresh {
        Some(format!(
            "{lag_human} ({local_ymd} → {remote_ymd}): {pending_diffs} {noun} OSM diffs accumulated (>{MAX_DELTA_DIFFS_PER_RUN}); full snapshot refresh is faster and cleaner."
        ))
    } else {
        Some(format!(
            "{lag_human} ({local_ymd} → {remote_ymd}): missing {pending_diffs} {noun} OSM update{} covering new/edited roads, junctions, speed limits, buildings & place names.",
            if pending_diffs == 1 { "" } else { "s" }
        ))
    };

    Ok(PbfDeltaCheckResult {
        path: path_str,
        supported: true,
        reason: if recommend_full_refresh {
            Some(format!(
                "Base .osm.pbf is {pending_diffs} {noun} diffs behind (>{MAX_DELTA_DIFFS_PER_RUN}). Click Full Redownload for a fresh base snapshot."
            ))
        } else {
            None
        },
        replication_base_url: Some(base_url),
        cadence,
        base_bytes: base.base_bytes,
        base_timestamp_unix: base.replication_timestamp,
        local_sequence: Some(local_seq),
        local_timestamp_unix: Some(local_ts),
        remote_sequence: Some(remote.sequence_number),
        remote_timestamp_unix: Some(remote.timestamp_unix),
        pending_diffs,
        behind_hours,
        outdated_summary,
        est_download_mb,
        delta_active: existing_meta.is_some(),
        delta_bytes: existing_meta.map_or(0, |d| d.delta_bytes),
        applied_diffs_total: existing_meta.map_or(0, |d| d.applied_diffs),
        recommend_full_refresh,
        pbf_generation_key,
    })
}

async fn check_pbf_delta_update_inner(
    pbf_path: &Path,
    override_base_url: Option<&str>,
    require_https: bool,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<PbfDeltaCheckResult> {
    let pbf_owned = pbf_path.to_path_buf();
    let (base, existing_meta) = tokio::task::spawn_blocking(move || -> Result<_> {
        let base = read_base_pbf_header_meta(&pbf_owned, require_https)?;
        let dm = read_valid_delta_meta_for_base(&pbf_owned, &base).map(|(m, _)| m);
        Ok((base, dm))
    })
    .await??;

    check_pbf_delta_with_base(
        pbf_path,
        &base,
        existing_meta.as_ref(),
        override_base_url,
        require_https,
        cancel,
    )
    .await
}

#[derive(Debug, Clone)]
pub(crate) struct DeltaNodeRecord {
    pub id: i64,
    pub deleted: bool,
    pub lat_nano: i64,
    pub lon_nano: i64,
    pub tags: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub(crate) struct DeltaWayRecord {
    pub id: u64,
    pub deleted: bool,
    pub refs: Vec<i64>,
    pub tags: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub(crate) struct DeltaRelRecord {
    pub id: u64,
    pub deleted: bool,
    pub outer_ids: Vec<u64>,
    pub tags: HashMap<String, String>,
}

#[derive(Default)]
struct DeltaStoreBuilder {
    nodes: HashMap<i64, DeltaNodeRecord>,
    ways: HashMap<u64, DeltaWayRecord>,
    rels: HashMap<u64, DeltaRelRecord>,
    total_tag_bytes: usize,
    total_way_refs: usize,
    total_rel_outers: usize,
    payload_mem_bytes: u64,
    #[cfg(test)]
    max_mem_bytes_override: Option<u64>,
}

fn tag_vec_bytes(tags: &[(String, String)]) -> usize {
    tags.iter().map(|(k, v)| k.len() + v.len()).sum()
}

fn tag_map_bytes(tags: &HashMap<String, String>) -> usize {
    tags.iter().map(|(k, v)| k.len() + v.len()).sum()
}

/// Exact `hashbrown::raw::capacity_to_buckets` calculation matching `std::collections::HashMap`.
fn hashbrown_buckets_for_capacity(cap: usize) -> usize {
    if cap == 0 {
        0
    } else if cap < 4 {
        4
    } else if cap < 8 {
        8
    } else {
        let adjusted = cap.saturating_mul(8) / 7;
        adjusted
            .checked_next_power_of_two()
            .unwrap_or((usize::MAX / 2) + 1)
    }
}

/// Allocation size of one `hashbrown` backing table: `buckets * size_of::<(K, V)>()` entries
/// plus `buckets + 16` SIMD control bytes and alignment slack.
fn hashbrown_table_alloc_bytes<K, V>(buckets: usize) -> u64 {
    if buckets == 0 {
        return 0;
    }
    let per_bucket = (std::mem::size_of::<(K, V)>() as u64).saturating_add(1);
    (buckets as u64)
        .saturating_mul(per_bucket)
        .saturating_add(16)
        .saturating_add(std::mem::align_of::<(K, V)>() as u64)
}

/// Computes `(steady_with_sort_bytes, transient_resize_bytes)` for an outer `HashMap<K, V>`.
/// When `inserting_new && len >= cap`, models BOTH old and new tables coexisting during resize (P0-01).
fn outer_map_mem_estimate<K, V>(len: usize, cap: usize, inserting_new: bool) -> (u64, u64) {
    let cur_buckets = hashbrown_buckets_for_capacity(cap);
    let cur_bytes = hashbrown_table_alloc_bytes::<K, V>(cur_buckets);
    let will_grow = inserting_new && len >= cap;
    let next_buckets = if will_grow {
        if cur_buckets == 0 {
            4
        } else {
            let min_next = hashbrown_buckets_for_capacity(cap.saturating_add(1));
            min_next.max(cur_buckets.saturating_mul(2))
        }
    } else {
        cur_buckets
    };
    let post_bytes = hashbrown_table_alloc_bytes::<K, V>(next_buckets);
    let transient_resize_bytes = if will_grow {
        cur_bytes.saturating_add(post_bytes)
    } else {
        cur_bytes
    };
    let post_len = if inserting_new {
        len.saturating_add(1)
    } else {
        len
    };
    let steady_with_sort = post_bytes
        .saturating_add((post_len as u64).saturating_mul(std::mem::size_of::<usize>() as u64));
    (steady_with_sort, transient_resize_bytes)
}

#[allow(clippy::too_many_arguments)]
fn estimate_delta_peak_mem_bytes(
    nodes_len: usize,
    nodes_cap: usize,
    add_node: bool,
    ways_len: usize,
    ways_cap: usize,
    add_way: bool,
    rels_len: usize,
    rels_cap: usize,
    add_rel: bool,
    payload_mem_bytes: u64,
) -> u64 {
    let (n_steady, n_resize) =
        outer_map_mem_estimate::<i64, DeltaNodeRecord>(nodes_len, nodes_cap, add_node);
    let (w_steady, w_resize) =
        outer_map_mem_estimate::<u64, DeltaWayRecord>(ways_len, ways_cap, add_way);
    let (r_steady, r_resize) =
        outer_map_mem_estimate::<u64, DeltaRelRecord>(rels_len, rels_cap, add_rel);
    let steady_total = payload_mem_bytes
        .saturating_add(n_steady)
        .saturating_add(w_steady)
        .saturating_add(r_steady);
    let resize_total = payload_mem_bytes
        .saturating_add(n_resize)
        .saturating_add(w_resize)
        .saturating_add(r_resize);
    steady_total.max(resize_total)
}

fn vec_push_peak_bytes<T>(len: usize, cap: usize, pushing: bool) -> u64 {
    let elem_sz = std::mem::size_of::<T>() as u64;
    let cur_bytes = (cap as u64).saturating_mul(elem_sz);
    if pushing && len >= cap {
        let next_cap = if cap == 0 { 4 } else { cap.saturating_mul(2) };
        cur_bytes.saturating_add((next_cap as u64).saturating_mul(elem_sz))
    } else {
        cur_bytes
    }
}

fn node_payload_mem_bytes(rec: &DeltaNodeRecord) -> u64 {
    let tag_vec_cap =
        (rec.tags.capacity() as u64).saturating_mul(std::mem::size_of::<(String, String)>() as u64);
    let tag_heap: u64 = rec
        .tags
        .iter()
        .map(|(k, v)| {
            (k.capacity() as u64)
                .saturating_add(v.capacity() as u64)
                .saturating_add(32)
        })
        .sum();
    tag_vec_cap.saturating_add(tag_heap)
}

fn way_payload_mem_bytes(rec: &DeltaWayRecord) -> u64 {
    let refs_cap = (rec.refs.capacity() as u64).saturating_mul(std::mem::size_of::<i64>() as u64);
    let tag_buckets = hashbrown_table_alloc_bytes::<String, String>(
        hashbrown_buckets_for_capacity(rec.tags.capacity()),
    );
    let tag_heap: u64 = rec
        .tags
        .iter()
        .map(|(k, v)| {
            (k.capacity() as u64)
                .saturating_add(v.capacity() as u64)
                .saturating_add(32)
        })
        .sum();
    refs_cap
        .saturating_add(tag_buckets)
        .saturating_add(tag_heap)
}

fn rel_payload_mem_bytes(rec: &DeltaRelRecord) -> u64 {
    let outer_cap =
        (rec.outer_ids.capacity() as u64).saturating_mul(std::mem::size_of::<u64>() as u64);
    let tag_buckets = hashbrown_table_alloc_bytes::<String, String>(
        hashbrown_buckets_for_capacity(rec.tags.capacity()),
    );
    let tag_heap: u64 = rec
        .tags
        .iter()
        .map(|(k, v)| {
            (k.capacity() as u64)
                .saturating_add(v.capacity() as u64)
                .saturating_add(32)
        })
        .sum();
    outer_cap
        .saturating_add(tag_buckets)
        .saturating_add(tag_heap)
}

impl DeltaStoreBuilder {
    fn max_mem_bytes(&self) -> u64 {
        #[cfg(test)]
        if let Some(ov) = self.max_mem_bytes_override {
            return ov;
        }
        MAX_DELTA_TOTAL_MEM_BYTES
    }

    fn upsert_node(&mut self, rec: DeltaNodeRecord) -> Result<()> {
        let new_tag_bytes = tag_vec_bytes(&rec.tags);
        let new_payload = node_payload_mem_bytes(&rec);
        let (is_new, old_tag_bytes, old_payload) = if let Some(old) = self.nodes.get(&rec.id) {
            (false, tag_vec_bytes(&old.tags), node_payload_mem_bytes(old))
        } else {
            if self.nodes.len() >= MAX_DELTA_NODES {
                anyhow::bail!(
                    "Delta overlay exceeded safe node ceiling ({MAX_DELTA_NODES} nodes). Refresh the full base .osm.pbf snapshot instead."
                );
            }
            (true, 0, 0)
        };
        let next_tag_bytes = self
            .total_tag_bytes
            .saturating_sub(old_tag_bytes)
            .saturating_add(new_tag_bytes);
        let next_payload = self
            .payload_mem_bytes
            .saturating_sub(old_payload)
            .saturating_add(new_payload);
        let peak_mem = estimate_delta_peak_mem_bytes(
            self.nodes.len(),
            self.nodes.capacity(),
            is_new,
            self.ways.len(),
            self.ways.capacity(),
            false,
            self.rels.len(),
            self.rels.capacity(),
            false,
            next_payload,
        );
        let max_mem = self.max_mem_bytes();
        if next_tag_bytes > MAX_DELTA_TAG_BYTES || peak_mem > max_mem {
            anyhow::bail!(
                "Delta overlay exceeded safe node memory ceiling (tags={next_tag_bytes}/{MAX_DELTA_TAG_BYTES}, peak_mem={peak_mem}/{max_mem} bytes). Refresh the full base .osm.pbf snapshot instead."
            );
        }
        self.total_tag_bytes = next_tag_bytes;
        self.payload_mem_bytes = next_payload;
        // P0-01: Replace existing entries in place via get_mut() so hashbrown::HashMap::insert()
        // NEVER reserves an extra slot or triggers a resize on an already-full table!
        if is_new {
            self.nodes.insert(rec.id, rec);
        } else if let Some(slot) = self.nodes.get_mut(&rec.id) {
            *slot = rec;
        }
        Ok(())
    }

    fn upsert_way(&mut self, rec: DeltaWayRecord) -> Result<()> {
        let new_tag_bytes = tag_map_bytes(&rec.tags);
        let new_refs = rec.refs.len();
        let new_payload = way_payload_mem_bytes(&rec);
        let (is_new, old_tag_bytes, old_refs, old_payload) = if let Some(old) =
            self.ways.get(&rec.id)
        {
            (
                false,
                tag_map_bytes(&old.tags),
                old.refs.len(),
                way_payload_mem_bytes(old),
            )
        } else {
            if self.ways.len() >= MAX_DELTA_WAYS {
                anyhow::bail!(
                    "Delta overlay exceeded safe way ceiling ({MAX_DELTA_WAYS} ways). Refresh the full base .osm.pbf snapshot instead."
                );
            }
            (true, 0, 0, 0)
        };
        let next_tag_bytes = self
            .total_tag_bytes
            .saturating_sub(old_tag_bytes)
            .saturating_add(new_tag_bytes);
        let next_refs = self
            .total_way_refs
            .saturating_sub(old_refs)
            .saturating_add(new_refs);
        let next_payload = self
            .payload_mem_bytes
            .saturating_sub(old_payload)
            .saturating_add(new_payload);
        let peak_mem = estimate_delta_peak_mem_bytes(
            self.nodes.len(),
            self.nodes.capacity(),
            false,
            self.ways.len(),
            self.ways.capacity(),
            is_new,
            self.rels.len(),
            self.rels.capacity(),
            false,
            next_payload,
        );
        let max_mem = self.max_mem_bytes();
        if next_tag_bytes > MAX_DELTA_TAG_BYTES
            || next_refs > MAX_DELTA_TOTAL_WAY_REFS
            || peak_mem > max_mem
        {
            anyhow::bail!(
                "Delta overlay exceeded safe way/reference memory ceiling (tags={next_tag_bytes}/{MAX_DELTA_TAG_BYTES}, refs={next_refs}/{MAX_DELTA_TOTAL_WAY_REFS}, peak_mem={peak_mem}/{max_mem} bytes). Refresh the full base .osm.pbf snapshot instead."
            );
        }
        self.total_tag_bytes = next_tag_bytes;
        self.total_way_refs = next_refs;
        self.payload_mem_bytes = next_payload;
        if is_new {
            self.ways.insert(rec.id, rec);
        } else if let Some(slot) = self.ways.get_mut(&rec.id) {
            *slot = rec;
        }
        Ok(())
    }

    fn upsert_rel(&mut self, rec: DeltaRelRecord) -> Result<()> {
        let new_tag_bytes = tag_map_bytes(&rec.tags);
        let new_outers = rec.outer_ids.len();
        let new_payload = rel_payload_mem_bytes(&rec);
        let (is_new, old_tag_bytes, old_outers, old_payload) = if let Some(old) =
            self.rels.get(&rec.id)
        {
            (
                false,
                tag_map_bytes(&old.tags),
                old.outer_ids.len(),
                rel_payload_mem_bytes(old),
            )
        } else {
            if self.rels.len() >= MAX_DELTA_RELS {
                anyhow::bail!(
                    "Delta overlay exceeded safe relation ceiling ({MAX_DELTA_RELS} relations). Refresh the full base .osm.pbf snapshot instead."
                );
            }
            (true, 0, 0, 0)
        };
        let next_tag_bytes = self
            .total_tag_bytes
            .saturating_sub(old_tag_bytes)
            .saturating_add(new_tag_bytes);
        let next_outers = self
            .total_rel_outers
            .saturating_sub(old_outers)
            .saturating_add(new_outers);
        let next_payload = self
            .payload_mem_bytes
            .saturating_sub(old_payload)
            .saturating_add(new_payload);
        let peak_mem = estimate_delta_peak_mem_bytes(
            self.nodes.len(),
            self.nodes.capacity(),
            false,
            self.ways.len(),
            self.ways.capacity(),
            false,
            self.rels.len(),
            self.rels.capacity(),
            is_new,
            next_payload,
        );
        let max_mem = self.max_mem_bytes();
        if next_tag_bytes > MAX_DELTA_TAG_BYTES
            || next_outers > MAX_DELTA_TOTAL_REL_OUTERS
            || peak_mem > max_mem
        {
            anyhow::bail!(
                "Delta overlay exceeded safe relation memory ceiling (tags={next_tag_bytes}/{MAX_DELTA_TAG_BYTES}, outers={next_outers}/{MAX_DELTA_TOTAL_REL_OUTERS}, peak_mem={peak_mem}/{max_mem} bytes). Refresh the full base .osm.pbf snapshot instead."
            );
        }
        self.total_tag_bytes = next_tag_bytes;
        self.total_rel_outers = next_outers;
        self.payload_mem_bytes = next_payload;
        if is_new {
            self.rels.insert(rec.id, rec);
        } else if let Some(slot) = self.rels.get_mut(&rec.id) {
            *slot = rec;
        }
        Ok(())
    }

    fn count_deleted(&self) -> u64 {
        let dn = self.nodes.values().filter(|n| n.deleted).count() as u64;
        let dw = self.ways.values().filter(|w| w.deleted).count() as u64;
        let dr = self.rels.values().filter(|r| r.deleted).count() as u64;
        dn + dw + dr
    }
}

struct BoundedCancelReader<'a, R: Read> {
    inner: R,
    read_bytes: u64,
    max_bytes: u64,
    /// Shared byte counter reset strictly by the XML parser ONLY after `read_event_into` yields a
    /// complete XML event (never on raw `<` or `>` inside comments/attributes/CDATA — P1-03).
    event_bytes: Arc<AtomicUsize>,
    max_event_bytes: usize,
    cancel: Option<&'a AtomicBool>,
}

impl<'a, R: Read> Read for BoundedCancelReader<'a, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            // P3-02: NEVER return ErrorKind::Interrupted here — quick-xml 0.42 buffered_reader
            // retries EINTR in a loop! ErrorKind::Other aborts parsing immediately.
            return Err(std::io::Error::other("Delta update cancelled by user"));
        }
        let n = self.inner.read(buf)?;
        self.read_bytes = self.read_bytes.saturating_add(n as u64);
        if self.read_bytes > self.max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Uncompressed OsmChange XML exceeded safe ceiling ({} bytes)",
                    self.max_bytes
                ),
            ));
        }
        let prev = self.event_bytes.load(Ordering::Relaxed);
        let next = prev.saturating_add(n);
        self.event_bytes.store(next, Ordering::Relaxed);
        if next > self.max_event_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Single OsmChange XML event exceeded safe memory ceiling ({} bytes)",
                    self.max_event_bytes
                ),
            ));
        }
        Ok(n)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OscAction {
    None,
    Create,
    Modify,
    Delete,
}

enum ActiveOscElem {
    Node {
        id: i64,
        deleted: bool,
        lat_nano: i64,
        lon_nano: i64,
        valid_coords: bool,
        tags: Vec<(String, String)>,
    },
    Way {
        id: u64,
        deleted: bool,
        refs: Vec<i64>,
        oversized: bool,
        tags: HashMap<String, String>,
    },
    Rel {
        id: u64,
        created: bool,
        deleted: bool,
        outer_ids: Vec<u64>,
        seen_outer: HashSet<u64>,
        members_seen: usize,
        overflow: bool,
        tags: HashMap<String, String>,
    },
}

/// Exhausts and validates EVERY attribute on `e` (syntax, XML entity normalization, and duplicate
/// attribute names) in bounded O(1) time per element (at most `MAX_XML_ATTRS_PER_ELEM` attributes,
/// backed by `quick-xml`'s built-in duplicate-attribute checks — P3-06 / P4-04).
fn collect_validated_attrs(e: &BytesStart<'_>) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for attr in e.attributes().with_checks(true) {
        if out.len() >= MAX_XML_ATTRS_PER_ELEM {
            anyhow::bail!(
                "Malformed OsmChange XML: element exceeded safe attribute ceiling ({MAX_XML_ATTRS_PER_ELEM})"
            );
        }
        let attr =
            attr.map_err(|err| anyhow::anyhow!("Malformed XML attribute in OsmChange: {err}"))?;
        let key = attr.key.as_ref().to_string();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
            .map_err(|err| {
                anyhow::anyhow!("Invalid XML entity in OsmChange attribute '{key}': {err}")
            })?;
        out.push((key, val.into_owned()));
    }
    Ok(out)
}

fn find_attr<'a>(attrs: &'a [(String, String)], target: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == target)
        .map(|(_, v)| v.as_str())
}

fn commit_osc_elem(store: &mut DeltaStoreBuilder, elem: ActiveOscElem) -> Result<()> {
    match elem {
        ActiveOscElem::Node {
            id,
            deleted,
            lat_nano,
            lon_nano,
            valid_coords,
            tags,
        } => {
            if !deleted && !valid_coords {
                anyhow::bail!(
                    "Malformed OsmChange <node id=\"{id}\">: missing or out-of-range lat/lon"
                );
            }
            store.upsert_node(DeltaNodeRecord {
                id,
                deleted,
                lat_nano: if deleted { 0 } else { lat_nano },
                lon_nano: if deleted { 0 } else { lon_nano },
                tags: if deleted { Vec::new() } else { tags },
            })
        }
        ActiveOscElem::Way {
            id,
            deleted,
            refs,
            oversized,
            tags,
        } => {
            let treat_deleted = deleted || oversized || refs.len() < 2;
            store.upsert_way(DeltaWayRecord {
                id,
                deleted: treat_deleted,
                refs: if treat_deleted { Vec::new() } else { refs },
                tags: if treat_deleted { HashMap::new() } else { tags },
            })
        }
        ActiveOscElem::Rel {
            id,
            created,
            deleted,
            outer_ids,
            overflow,
            tags,
            ..
        } => {
            let interesting = !tags.is_empty()
                && is_regional_rel_interesting(
                    tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                    false,
                );
            let treat_deleted = deleted || overflow || outer_ids.is_empty() || !interesting;
            // Skip tombstones for brand-new <create> route/boundary/restriction relations that never
            // existed in the base PBF (eliminates >95% of non-multipolygon relation bloat on Planet diffs!).
            if treat_deleted && created && !store.rels.contains_key(&id) {
                return Ok(());
            }
            store.upsert_rel(DeltaRelRecord {
                id,
                deleted: treat_deleted,
                outer_ids: if treat_deleted { Vec::new() } else { outer_ids },
                tags: if treat_deleted { HashMap::new() } else { tags },
            })
        }
    }
}

fn start_osc_elem(
    name: &str,
    attrs: &[(String, String)],
    action: OscAction,
) -> Result<ActiveOscElem> {
    let deleted = action == OscAction::Delete;
    match name {
        "node" => {
            let id_raw = find_attr(attrs, "id").ok_or_else(|| {
                anyhow::anyhow!("Malformed OsmChange <node>: missing id attribute")
            })?;
            let id = id_raw.parse::<i64>().map_err(|_| {
                anyhow::anyhow!("Malformed OsmChange <node>: invalid id '{id_raw}'")
            })?;
            let lat_opt = find_attr(attrs, "lat");
            let lon_opt = find_attr(attrs, "lon");
            let (lat_nano, lon_nano, valid_coords) = if deleted {
                (0, 0, false)
            } else {
                let lat_s = lat_opt.ok_or_else(|| {
                    anyhow::anyhow!("Malformed OsmChange <node id=\"{id}\">: missing lat")
                })?;
                let lon_s = lon_opt.ok_or_else(|| {
                    anyhow::anyhow!("Malformed OsmChange <node id=\"{id}\">: missing lon")
                })?;
                let lat = lat_s.parse::<f64>().map_err(|_| {
                    anyhow::anyhow!("Malformed OsmChange <node id=\"{id}\">: invalid lat '{lat_s}'")
                })?;
                let lon = lon_s.parse::<f64>().map_err(|_| {
                    anyhow::anyhow!("Malformed OsmChange <node id=\"{id}\">: invalid lon '{lon_s}'")
                })?;
                if !lat.is_finite()
                    || !lon.is_finite()
                    || !(-90.0..=90.0).contains(&lat)
                    || !(-180.0..=180.0).contains(&lon)
                {
                    anyhow::bail!(
                        "Malformed OsmChange <node id=\"{id}\">: out-of-range coordinates ({lat}, {lon})"
                    );
                }
                ((lat * 1e9).round() as i64, (lon * 1e9).round() as i64, true)
            };
            Ok(ActiveOscElem::Node {
                id,
                deleted,
                lat_nano,
                lon_nano,
                valid_coords,
                tags: Vec::new(),
            })
        }
        "way" => {
            let id_raw = find_attr(attrs, "id").ok_or_else(|| {
                anyhow::anyhow!("Malformed OsmChange <way>: missing id attribute")
            })?;
            let id = id_raw
                .parse::<u64>()
                .map_err(|_| anyhow::anyhow!("Malformed OsmChange <way>: invalid id '{id_raw}'"))?;
            Ok(ActiveOscElem::Way {
                id,
                deleted,
                refs: Vec::new(),
                oversized: false,
                tags: HashMap::new(),
            })
        }
        "relation" => {
            let id_raw = find_attr(attrs, "id").ok_or_else(|| {
                anyhow::anyhow!("Malformed OsmChange <relation>: missing id attribute")
            })?;
            let id = id_raw.parse::<u64>().map_err(|_| {
                anyhow::anyhow!("Malformed OsmChange <relation>: invalid id '{id_raw}'")
            })?;
            Ok(ActiveOscElem::Rel {
                id,
                created: action == OscAction::Create,
                deleted,
                outer_ids: Vec::new(),
                seen_outer: HashSet::new(),
                members_seen: 0,
                overflow: false,
                tags: HashMap::new(),
            })
        }
        _ => anyhow::bail!("Unexpected OsmChange element <{name}>"),
    }
}

fn apply_child_tag_or_member(
    active: &mut ActiveOscElem,
    name: &str,
    attrs: &[(String, String)],
) -> Result<()> {
    match active {
        ActiveOscElem::Node { deleted, tags, .. } => {
            if name != "tag" {
                anyhow::bail!("Unexpected child <{name}> inside OsmChange <node>");
            }
            let k = find_attr(attrs, "k")
                .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing k"))?;
            let v = find_attr(attrs, "v")
                .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing v"))?;
            if !*deleted
                && is_relevant_pbf_node_tag_key(k)
                && v.len() <= MAX_TAG_VALUE_BYTES
                && tags.len() < 32
            {
                tags.push((k.to_string(), v.to_string()));
            }
            Ok(())
        }
        ActiveOscElem::Way {
            deleted,
            refs,
            oversized,
            tags,
            ..
        } => {
            if name == "nd" {
                let ref_raw = find_attr(attrs, "ref")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <nd>: missing ref"))?;
                let r = ref_raw.parse::<i64>().map_err(|_| {
                    anyhow::anyhow!("Malformed OsmChange <nd>: invalid ref '{ref_raw}'")
                })?;
                if !*deleted && !*oversized {
                    if refs.len() >= MAX_STREAMING_RAW_WAY_REFS {
                        *oversized = true;
                        refs.clear();
                    } else {
                        refs.push(r);
                    }
                }
                Ok(())
            } else if name == "tag" {
                let k = find_attr(attrs, "k")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing k"))?;
                let v = find_attr(attrs, "v")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing v"))?;
                if !*deleted
                    && !*oversized
                    && is_relevant_regional_tag_key(k)
                    && v.len() <= MAX_TAG_VALUE_BYTES
                {
                    tags.insert(k.to_string(), v.to_string());
                }
                Ok(())
            } else {
                anyhow::bail!("Unexpected child <{name}> inside OsmChange <way>");
            }
        }
        ActiveOscElem::Rel {
            deleted,
            outer_ids,
            seen_outer,
            members_seen,
            overflow,
            tags,
            ..
        } => {
            if name == "member" {
                let mtype = find_attr(attrs, "type")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <member>: missing type"))?;
                let ref_raw = find_attr(attrs, "ref")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <member>: missing ref"))?;
                let wid = ref_raw.parse::<u64>().map_err(|_| {
                    anyhow::anyhow!("Malformed OsmChange <member>: invalid ref '{ref_raw}'")
                })?;
                let role = find_attr(attrs, "role").unwrap_or("");
                if *deleted || *overflow {
                    return Ok(());
                }
                *members_seen += 1;
                if *members_seen > MAX_REL_MEMBERS_INSPECTED {
                    *overflow = true;
                    outer_ids.clear();
                    return Ok(());
                }
                if mtype == "way" && matches!(role, "outer" | "") && seen_outer.insert(wid) {
                    if outer_ids.len() >= MAX_REL_OUTER_WAYS {
                        *overflow = true;
                        outer_ids.clear();
                    } else {
                        outer_ids.push(wid);
                    }
                }
                Ok(())
            } else if name == "tag" {
                let k = find_attr(attrs, "k")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing k"))?;
                let v = find_attr(attrs, "v")
                    .ok_or_else(|| anyhow::anyhow!("Malformed OsmChange <tag>: missing v"))?;
                if !*deleted
                    && !*overflow
                    && is_relevant_regional_tag_key(k)
                    && v.len() <= MAX_TAG_VALUE_BYTES
                {
                    tags.insert(k.to_string(), v.to_string());
                }
                Ok(())
            } else {
                anyhow::bail!("Unexpected child <{name}> inside OsmChange <relation>");
            }
        }
    }
}

fn active_elem_tag(elem: &ActiveOscElem) -> &'static str {
    match elem {
        ActiveOscElem::Node { .. } => "node",
        ActiveOscElem::Way { .. } => "way",
        ActiveOscElem::Rel { .. } => "relation",
    }
}

fn action_tag(action: OscAction) -> Option<&'static str> {
    match action {
        OscAction::None => None,
        OscAction::Create => Some("create"),
        OscAction::Modify => Some("modify"),
        OscAction::Delete => Some("delete"),
    }
}

fn ingest_osc_gz_stream<R: Read>(
    gz_reader: R,
    store: &mut DeltaStoreBuilder,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    let gz = MultiGzDecoder::new(gz_reader);
    let event_bytes = Arc::new(AtomicUsize::new(0));
    let bounded = BoundedCancelReader {
        inner: gz,
        read_bytes: 0,
        max_bytes: MAX_SINGLE_OSC_XML_BYTES,
        event_bytes: event_bytes.clone(),
        max_event_bytes: MAX_SINGLE_XML_EVENT_BYTES,
        cancel,
    };
    let mut xml = XmlReader::from_reader(BufReader::with_capacity(64 * 1024, bounded));
    xml.config_mut().trim_text(false);

    let mut buf = Vec::with_capacity(8192);
    let mut saw_root = false;
    let mut closed_root = false;
    let mut action = OscAction::None;
    let mut active: Option<ActiveOscElem> = None;
    let mut in_leaf_child: Option<&'static str> = None;

    loop {
        buf.clear();
        let ev = xml.read_event_into(&mut buf);
        if event_bytes.swap(0, Ordering::Relaxed) > MAX_SINGLE_XML_EVENT_BYTES {
            anyhow::bail!(
                "Single OsmChange XML event exceeded safe memory ceiling ({MAX_SINGLE_XML_EVENT_BYTES} bytes)"
            );
        }
        match ev {
            Ok(Event::Start(ref e)) => {
                if closed_root || in_leaf_child.is_some() {
                    anyhow::bail!(
                        "Malformed OsmChange XML: unexpected nested element or content after </osmChange>"
                    );
                }
                let attrs = collect_validated_attrs(e)?;
                let name = e.name();
                let nb = name.as_ref();
                match nb {
                    "osmChange" => {
                        if saw_root {
                            anyhow::bail!("Malformed OsmChange XML: nested <osmChange> root");
                        }
                        saw_root = true;
                    }
                    "create" | "modify" | "delete" => {
                        if !saw_root || action != OscAction::None || active.is_some() {
                            anyhow::bail!(
                                "Malformed OsmChange XML: unexpected <{nb}> outside <osmChange> root or nested action"
                            );
                        }
                        action = match nb {
                            "create" => OscAction::Create,
                            "modify" => OscAction::Modify,
                            _ => OscAction::Delete,
                        };
                    }
                    "node" | "way" | "relation" => {
                        if !saw_root || action == OscAction::None || active.is_some() {
                            anyhow::bail!(
                                "Malformed OsmChange XML: unexpected <{nb}> outside action block or nested element"
                            );
                        }
                        active = Some(start_osc_elem(nb, &attrs, action)?);
                    }
                    "tag" | "nd" | "member" => {
                        let Some(ref mut cur) = active else {
                            anyhow::bail!("Malformed OsmChange XML: <{nb}> outside parent element");
                        };
                        apply_child_tag_or_member(cur, nb, &attrs)?;
                        in_leaf_child = Some(match nb {
                            "tag" => "tag",
                            "nd" => "nd",
                            _ => "member",
                        });
                    }
                    _ => {
                        anyhow::bail!("Malformed OsmChange XML: unsupported element <{nb}>");
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                if closed_root || in_leaf_child.is_some() {
                    anyhow::bail!(
                        "Malformed OsmChange XML: unexpected element inside leaf child or after </osmChange>"
                    );
                }
                let attrs = collect_validated_attrs(e)?;
                let name = e.name();
                let nb = name.as_ref();
                match nb {
                    "osmChange" => {
                        if saw_root {
                            anyhow::bail!("Malformed OsmChange XML: duplicate <osmChange>");
                        }
                        saw_root = true;
                        closed_root = true;
                    }
                    "create" | "modify" | "delete" => {
                        if !saw_root || action != OscAction::None || active.is_some() {
                            anyhow::bail!("Malformed OsmChange XML: unexpected empty <{nb}/>");
                        }
                    }
                    "node" | "way" | "relation" => {
                        if !saw_root || action == OscAction::None || active.is_some() {
                            anyhow::bail!(
                                "Malformed OsmChange XML: unexpected <{nb}/> outside action block"
                            );
                        }
                        let elem = start_osc_elem(nb, &attrs, action)?;
                        commit_osc_elem(store, elem)?;
                    }
                    "tag" | "nd" | "member" => {
                        let Some(ref mut cur) = active else {
                            anyhow::bail!(
                                "Malformed OsmChange XML: <{nb}/> outside parent element"
                            );
                        };
                        apply_child_tag_or_member(cur, nb, &attrs)?;
                    }
                    _ => {
                        anyhow::bail!("Malformed OsmChange XML: unsupported empty element <{nb}/>");
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let nb = name.as_ref();
                if let Some(leaf) = in_leaf_child {
                    if nb != leaf {
                        anyhow::bail!(
                            "Malformed OsmChange XML: mismatched closing </{nb}> for <{leaf}>"
                        );
                    }
                    in_leaf_child = None;
                    continue;
                }
                match nb {
                    "osmChange" => {
                        if !saw_root || action != OscAction::None || active.is_some() {
                            anyhow::bail!(
                                "Malformed OsmChange XML: </osmChange> closed with unclosed action or element"
                            );
                        }
                        closed_root = true;
                    }
                    "create" | "modify" | "delete" => {
                        if active.is_some() || action_tag(action) != Some(nb) {
                            anyhow::bail!("Malformed OsmChange XML: mismatched closing </{nb}>");
                        }
                        action = OscAction::None;
                    }
                    "node" | "way" | "relation" => {
                        let Some(elem) = active.take() else {
                            anyhow::bail!("Malformed OsmChange XML: unexpected closing </{nb}>");
                        };
                        if active_elem_tag(&elem) != nb {
                            anyhow::bail!(
                                "Malformed OsmChange XML: closing </{nb}> does not match <{}>",
                                active_elem_tag(&elem)
                            );
                        }
                        commit_osc_elem(store, elem)?;
                    }
                    _ => {
                        anyhow::bail!("Malformed OsmChange XML: unexpected closing tag </{nb}>");
                    }
                }
            }
            Ok(Event::Text(ref t)) => {
                if !t.as_ref().bytes().all(|b| b.is_ascii_whitespace()) {
                    anyhow::bail!("Malformed OsmChange XML: unexpected character data");
                }
            }
            Ok(Event::Decl(_)) => {
                if saw_root {
                    anyhow::bail!("Malformed OsmChange XML: XML declaration after root element");
                }
            }
            Ok(Event::Comment(_)) => {}
            Ok(Event::CData(_))
            | Ok(Event::PI(_))
            | Ok(Event::DocType(_))
            | Ok(Event::GeneralRef(_)) => {
                anyhow::bail!("Malformed OsmChange XML: unsupported XML construct or entity");
            }
            Ok(Event::Eof) => break,
            Err(e) => anyhow::bail!("Failed parsing OsmChange .osc.gz XML: {e}"),
        }
        if buf.len() > MAX_SINGLE_XML_EVENT_BYTES {
            anyhow::bail!(
                "Single OsmChange XML event exceeded safe memory ceiling ({MAX_SINGLE_XML_EVENT_BYTES} bytes)"
            );
        }
    }
    if !saw_root
        || !closed_root
        || action != OscAction::None
        || active.is_some()
        || in_leaf_child.is_some()
    {
        anyhow::bail!("Truncated or incomplete OsmChange XML document (missing </osmChange>)");
    }
    Ok(())
}

struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
    written: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

struct HashingReader<R: Read> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

fn write_tags_bin<W: Write>(w: &mut W, tags: &[(String, String)]) -> std::io::Result<()> {
    let cnt = u16::try_from(tags.len()).unwrap_or(u16::MAX);
    w.write_all(&cnt.to_le_bytes())?;
    for (k, v) in tags.iter().take(usize::from(cnt)) {
        let kb = k.as_bytes();
        let vb = v.as_bytes();
        let kl = u16::try_from(kb.len()).unwrap_or(u16::MAX);
        let vl = u16::try_from(vb.len()).unwrap_or(u16::MAX);
        w.write_all(&kl.to_le_bytes())?;
        w.write_all(&kb[..usize::from(kl)])?;
        w.write_all(&vl.to_le_bytes())?;
        w.write_all(&vb[..usize::from(vl)])?;
    }
    Ok(())
}

fn read_tags_bin<R: Read>(r: &mut R) -> Result<Vec<(String, String)>> {
    let mut cbuf = [0u8; 2];
    r.read_exact(&mut cbuf)?;
    let cnt = usize::from(u16::from_le_bytes(cbuf));
    if cnt > 256 {
        anyhow::bail!("Corrupted delta tag count {cnt}");
    }
    let mut out = Vec::with_capacity(cnt);
    for _ in 0..cnt {
        let mut lbuf = [0u8; 2];
        r.read_exact(&mut lbuf)?;
        let kl = usize::from(u16::from_le_bytes(lbuf));
        if kl > MAX_TAG_VALUE_BYTES {
            anyhow::bail!("Corrupted delta tag key length {kl}");
        }
        let mut kb = vec![0u8; kl];
        r.read_exact(&mut kb)?;
        r.read_exact(&mut lbuf)?;
        let vl = usize::from(u16::from_le_bytes(lbuf));
        if vl > MAX_TAG_VALUE_BYTES {
            anyhow::bail!("Corrupted delta tag value length {vl}");
        }
        let mut vb = vec![0u8; vl];
        r.read_exact(&mut vb)?;
        let k = String::from_utf8(kb).map_err(|_| anyhow::anyhow!("Invalid UTF-8 delta key"))?;
        let v = String::from_utf8(vb).map_err(|_| anyhow::anyhow!("Invalid UTF-8 delta value"))?;
        out.push((k, v));
    }
    Ok(out)
}

fn write_delta_bin_file_into(
    file: std::fs::File,
    store: &DeltaStoreBuilder,
    cancel: Option<&AtomicBool>,
) -> Result<(String, u64)> {
    let mut hw = HashingWriter {
        inner: BufWriter::with_capacity(256 * 1024, file),
        hasher: Sha256::new(),
        written: 0,
    };

    let mut nodes: Vec<&DeltaNodeRecord> = store.nodes.values().collect();
    nodes.sort_unstable_by_key(|n| n.id);
    let mut ways: Vec<&DeltaWayRecord> = store.ways.values().collect();
    ways.sort_unstable_by_key(|w| w.id);
    let mut rels: Vec<&DeltaRelRecord> = store.rels.values().collect();
    rels.sort_unstable_by_key(|r| r.id);

    hw.write_all(DELTA_MAGIC)?;
    hw.write_all(&(nodes.len() as u64).to_le_bytes())?;
    hw.write_all(&(ways.len() as u64).to_le_bytes())?;
    hw.write_all(&(rels.len() as u64).to_le_bytes())?;

    for (idx, n) in nodes.iter().enumerate() {
        if idx.is_multiple_of(8192) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while saving overlay");
        }
        let mut hdr = [0u8; 25];
        hdr[0..8].copy_from_slice(&n.id.to_le_bytes());
        hdr[8] = u8::from(n.deleted);
        hdr[9..17].copy_from_slice(&n.lat_nano.to_le_bytes());
        hdr[17..25].copy_from_slice(&n.lon_nano.to_le_bytes());
        hw.write_all(&hdr)?;
        write_tags_bin(&mut hw, &n.tags)?;
    }

    for (idx, w) in ways.iter().enumerate() {
        if idx.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while saving overlay");
        }
        let mut hdr = [0u8; 13];
        hdr[0..8].copy_from_slice(&w.id.to_le_bytes());
        hdr[8] = u8::from(w.deleted);
        hdr[9..13].copy_from_slice(&(w.refs.len() as u32).to_le_bytes());
        hw.write_all(&hdr)?;
        for &nid in &w.refs {
            hw.write_all(&nid.to_le_bytes())?;
        }
        let mut tvec: Vec<(String, String)> =
            w.tags.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        tvec.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        write_tags_bin(&mut hw, &tvec)?;
    }

    for (idx, r) in rels.iter().enumerate() {
        if idx.is_multiple_of(1024) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while saving overlay");
        }
        let mut hdr = [0u8; 13];
        hdr[0..8].copy_from_slice(&r.id.to_le_bytes());
        hdr[8] = u8::from(r.deleted);
        hdr[9..13].copy_from_slice(&(r.outer_ids.len() as u32).to_le_bytes());
        hw.write_all(&hdr)?;
        for &wid in &r.outer_ids {
            hw.write_all(&wid.to_le_bytes())?;
        }
        let mut tvec: Vec<(String, String)> =
            r.tags.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        tvec.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        write_tags_bin(&mut hw, &tvec)?;
    }

    hw.flush()?;
    let inner_file = hw.inner.into_inner().map_err(|e| e.into_error())?;
    inner_file.sync_all()?;
    let sha = hex::encode(hw.hasher.finalize());
    Ok((sha, hw.written))
}

fn load_delta_bin_into_builder(
    bin_path: &Path,
    expected_sha256: &str,
    store: &mut DeltaStoreBuilder,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    reject_reparse_if_exists(bin_path)?;
    let f = std::fs::File::open(bin_path)?;
    let mut hr = HashingReader {
        inner: BufReader::with_capacity(256 * 1024, f),
        hasher: Sha256::new(),
    };
    let mut hdr = [0u8; 32];
    hr.read_exact(&mut hdr)?;
    if &hdr[0..8] != DELTA_MAGIC {
        anyhow::bail!("Corrupted delta overlay header magic");
    }
    let node_count = u64::from_le_bytes(hdr[8..16].try_into().unwrap()) as usize;
    let way_count = u64::from_le_bytes(hdr[16..24].try_into().unwrap()) as usize;
    let rel_count = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;
    if node_count > MAX_DELTA_NODES || way_count > MAX_DELTA_WAYS || rel_count > MAX_DELTA_RELS {
        anyhow::bail!("Delta overlay header exceeds safe record ceilings");
    }

    for idx in 0..node_count {
        if idx.is_multiple_of(8192) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while reading existing overlay");
        }
        let mut nb = [0u8; 25];
        hr.read_exact(&mut nb)?;
        let id = i64::from_le_bytes(nb[0..8].try_into().unwrap());
        let deleted = nb[8] != 0;
        let lat_nano = i64::from_le_bytes(nb[9..17].try_into().unwrap());
        let lon_nano = i64::from_le_bytes(nb[17..25].try_into().unwrap());
        let tags = read_tags_bin(&mut hr)?;
        store.upsert_node(DeltaNodeRecord {
            id,
            deleted,
            lat_nano,
            lon_nano,
            tags,
        })?;
    }

    for idx in 0..way_count {
        if idx.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while reading existing overlay");
        }
        let mut wb = [0u8; 13];
        hr.read_exact(&mut wb)?;
        let id = u64::from_le_bytes(wb[0..8].try_into().unwrap());
        let deleted = wb[8] != 0;
        let ref_count = u32::from_le_bytes(wb[9..13].try_into().unwrap()) as usize;
        if ref_count > MAX_STREAMING_RAW_WAY_REFS {
            anyhow::bail!("Corrupted delta way ref count {ref_count}");
        }
        let mut raw_refs = vec![0u8; ref_count * 8];
        hr.read_exact(&mut raw_refs)?;
        let mut refs = Vec::with_capacity(ref_count);
        for ch in raw_refs.as_chunks::<8>().0 {
            refs.push(i64::from_le_bytes(*ch));
        }
        let tags: HashMap<String, String> = read_tags_bin(&mut hr)?.into_iter().collect();
        store.upsert_way(DeltaWayRecord {
            id,
            deleted,
            refs,
            tags,
        })?;
    }

    for idx in 0..rel_count {
        if idx.is_multiple_of(1024) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled while reading existing overlay");
        }
        let mut rb = [0u8; 13];
        hr.read_exact(&mut rb)?;
        let id = u64::from_le_bytes(rb[0..8].try_into().unwrap());
        let deleted = rb[8] != 0;
        let outer_count = u32::from_le_bytes(rb[9..13].try_into().unwrap()) as usize;
        if outer_count > MAX_REL_OUTER_WAYS {
            anyhow::bail!("Corrupted delta relation outer count {outer_count}");
        }
        let mut raw_out = vec![0u8; outer_count * 8];
        hr.read_exact(&mut raw_out)?;
        let mut outer_ids = Vec::with_capacity(outer_count);
        for ch in raw_out.as_chunks::<8>().0 {
            outer_ids.push(u64::from_le_bytes(*ch));
        }
        let tags: HashMap<String, String> = read_tags_bin(&mut hr)?.into_iter().collect();
        store.upsert_rel(DeltaRelRecord {
            id,
            deleted,
            outer_ids,
            tags,
        })?;
    }

    let mut trailing = [0u8; 1];
    if hr.read(&mut trailing)? != 0 {
        anyhow::bail!("Unexpected trailing bytes in delta overlay file");
    }
    let actual_sha = hex::encode(hr.hasher.finalize());
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        anyhow::bail!(
            "Delta overlay SHA-256 mismatch (expected {expected_sha256}, actual {actual_sha})"
        );
    }
    Ok(())
}

enum AtomicReplaceOutcome {
    /// Replacement succeeded AND directory metadata durability was verified; safe to GC older generations.
    Durable,
    /// Replacement succeeded on disk, but parent-directory durability verification failed; preserve
    /// both old and new generation binaries for crash safety.
    #[cfg_attr(windows, allow(dead_code))]
    ReplacedDurabilityUncertain(std::io::Error),
}

fn create_unique_delta_gen_file(pbf_path: &Path) -> Result<(String, PathBuf, std::fs::File)> {
    for _ in 0..16 {
        let mut rb = [0u8; 8];
        getrandom::fill(&mut rb).map_err(|e| {
            anyhow::anyhow!("OS CSPRNG unavailable while generating delta generation ID: {e}")
        })?;
        let gen_hex = hex::encode(rb);
        let gen_filename = pbf_delta_gen_filename(pbf_path, &gen_hex);
        let gen_bin_path = pbf_path.with_file_name(&gen_filename);
        match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&gen_bin_path)
        {
            Ok(f) => return Ok((gen_filename, gen_bin_path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("Failed to allocate unique immutable delta generation filename after 16 attempts")
}

fn create_unique_tmp_meta_file(meta_path: &Path) -> Result<(PathBuf, std::fs::File)> {
    for _ in 0..16 {
        let mut rb = [0u8; 8];
        getrandom::fill(&mut rb).map_err(|e| {
            anyhow::anyhow!("OS CSPRNG unavailable while allocating temp delta manifest: {e}")
        })?;
        let mut tmp_meta = meta_path.as_os_str().to_os_string();
        tmp_meta.push(format!(".tmp.{}", hex::encode(rb)));
        let tmp_meta_path = PathBuf::from(tmp_meta);
        match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_meta_path)
        {
            Ok(f) => return Ok((tmp_meta_path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("Failed to allocate unique temp delta manifest filename after 16 attempts")
}

fn atomic_replace_file(tmp_path: &Path, dst_path: &Path) -> std::io::Result<AtomicReplaceOutcome> {
    reject_reparse_if_exists(dst_path)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        unsafe extern "system" {
            fn MoveFileExW(
                lpExistingFileName: *const u16,
                lpNewFileName: *const u16,
                dwFlags: u32,
            ) -> i32;
        }
        fn encode_wide_nul(p: &Path) -> std::io::Result<Vec<u16>> {
            let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
            if w.contains(&0) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Path contains interior NUL byte",
                ));
            }
            w.push(0);
            Ok(w)
        }
        let src_w = encode_wide_nul(tmp_path)?;
        let dst_w = encode_wide_nul(dst_path)?;
        // SAFETY: Both pointers are valid NUL-terminated UTF-16 slices live for the Win32 call.
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            let _ = remove_file_safe_no_reparse(tmp_path);
            return Err(err);
        }
        Ok(AtomicReplaceOutcome::Durable)
    }
    #[cfg(not(windows))]
    {
        if let Err(e) = std::fs::rename(tmp_path, dst_path) {
            let _ = remove_file_safe_no_reparse(tmp_path);
            return Err(e);
        }
        let parent_dir = parent_dir_or_dot(dst_path);
        match std::fs::File::open(parent_dir).and_then(|dir_f| dir_f.sync_all()) {
            Ok(()) => Ok(AtomicReplaceOutcome::Durable),
            Err(sync_err) => Ok(AtomicReplaceOutcome::ReplacedDurabilityUncertain(sync_err)),
        }
    }
}

fn finalize_manifest_swap(
    pbf_path: &Path,
    gen_filename: &str,
    gen_bin_path: &Path,
    tmp_meta_path: &Path,
    outcome: std::io::Result<AtomicReplaceOutcome>,
) -> Result<()> {
    match outcome {
        Ok(AtomicReplaceOutcome::Durable) => {
            cleanup_stale_delta_bins(pbf_path, Some(gen_filename));
            Ok(())
        }
        Ok(AtomicReplaceOutcome::ReplacedDurabilityUncertain(sync_err)) => {
            // Manifest replacement already succeeded so `gen_bin_path` is live; keep BOTH old and
            // new generation binaries intact and surface the durability error cleanly (P0-02).
            Err(anyhow::anyhow!(
                "Delta manifest replaced, but parent directory fsync failed ({sync_err}); preserved both old and new delta generations for crash safety."
            ))
        }
        Err(e) => {
            let _ = remove_file_safe_no_reparse(tmp_meta_path);
            let _ = remove_file_safe_no_reparse(gen_bin_path);
            Err(e.into())
        }
    }
}

/// Applies all pending `.osc.gz` replication diffs onto an immutable generation-specific binary
/// sidecar (`<pbf>.wfdelta.g<gen>.bin`) published via one single atomic manifest swap
/// (`<pbf>.wfdelta.meta.json`) without ever touching `pbf_path`. Holds the shared cross-process
/// `<pbf>.lock` lease for the entire operation (P0-01, P0-02, P0-03).
pub async fn apply_pbf_delta_updates<F>(
    pbf_path: &Path,
    cancel: Option<Arc<AtomicBool>>,
    on_progress: F,
) -> Result<PbfDeltaApplyResult>
where
    F: Fn(PbfDeltaApplyProgress) + Send + Sync + 'static,
{
    apply_pbf_delta_updates_inner(pbf_path, None, true, cancel, Arc::new(on_progress)).await
}

async fn apply_pbf_delta_updates_inner(
    pbf_path: &Path,
    override_base_url: Option<&str>,
    require_https: bool,
    cancel: Option<Arc<AtomicBool>>,
    on_progress: Arc<dyn Fn(PbfDeltaApplyProgress) + Send + Sync>,
) -> Result<PbfDeltaApplyResult> {
    let lock_pbf = pbf_path.to_path_buf();
    let _delta_lock = Arc::new(
        tokio::task::spawn_blocking(move || PbfExtractFileLock::try_acquire_for_pbf(&lock_pbf))
            .await??,
    );

    // P0-02: Read base metadata + fingerprint ONCE under the exclusive lock and reuse it for both
    // check & apply, then re-verify identical base fingerprint immediately prior to promotion!
    let pbf_owned = pbf_path.to_path_buf();
    let cancel_load = cancel.clone();
    let (base_hdr, existing_meta, existing_bin_path) =
        tokio::task::spawn_blocking(move || -> Result<_> {
            let base = read_base_pbf_header_meta(&pbf_owned, require_https)?;
            let existing = read_valid_delta_meta_for_base(&pbf_owned, &base);
            let (dm, bp) = match existing {
                Some((m, p)) => (Some(m), Some(p)),
                None => (None, None),
            };
            Ok((base, dm, bp))
        })
        .await??;

    let check = check_pbf_delta_with_base(
        pbf_path,
        &base_hdr,
        existing_meta.as_ref(),
        override_base_url,
        require_https,
        cancel.clone(),
    )
    .await?;

    if !check.supported {
        anyhow::bail!(
            "{}",
            check
                .reason
                .unwrap_or_else(|| "Delta updates are not supported for this .osm.pbf".to_string())
        );
    }
    if check.recommend_full_refresh {
        anyhow::bail!(
            "{}",
            check.reason.unwrap_or_else(|| format!(
                "Base .osm.pbf is {} diffs behind (>{MAX_DELTA_DIFFS_PER_RUN}); run Full Redownload instead.",
                check.pending_diffs
            ))
        );
    }
    if check.pending_diffs == 0 {
        return Ok(PbfDeltaApplyResult {
            path: check.path.clone(),
            applied_now: 0,
            downloaded_bytes: 0,
            updated_nodes: existing_meta.as_ref().map_or(0, |m| m.node_count),
            updated_ways: existing_meta.as_ref().map_or(0, |m| m.way_count),
            updated_rels: existing_meta.as_ref().map_or(0, |m| m.rel_count),
            deleted_elements: existing_meta.as_ref().map_or(0, |m| m.deleted_count),
            status: check,
        });
    }

    let base_url = check
        .replication_base_url
        .clone()
        .ok_or_else(|| anyhow::anyhow!("Missing replication_base_url"))?;
    let cadence = check.cadence.clone();
    let local_seq = check
        .local_sequence
        .ok_or_else(|| anyhow::anyhow!("Missing local_sequence"))?;
    let remote_seq = check
        .remote_sequence
        .ok_or_else(|| anyhow::anyhow!("Missing remote_sequence"))?;
    let total_diffs = remote_seq.saturating_sub(local_seq);

    let mut store = tokio::task::spawn_blocking(move || -> Result<DeltaStoreBuilder> {
        let mut store = DeltaStoreBuilder::default();
        if let (Some(existing), Some(bin_path)) = (existing_meta.as_ref(), existing_bin_path) {
            load_delta_bin_into_builder(
                &bin_path,
                &existing.delta_sha256,
                &mut store,
                cancel_load.as_deref(),
            )?;
        }
        Ok(store)
    })
    .await??;

    let client = build_delta_http_client(require_https)?;
    let mut downloaded_total = 0u64;
    let mut applied_now = 0u64;
    let mut last_seq = local_seq;
    let mut last_ts = check
        .local_timestamp_unix
        .unwrap_or(base_hdr.base_mtime_unix as i64);

    let tmp_dir = tempfile::tempdir()?;

    for idx in 1..=total_diffs {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Delta update cancelled by user");
        }
        let seq = local_seq + idx;
        let sub = replication_seq_subpath(seq);
        let osc_url = format!("{base_url}/{sub}.osc.gz");
        let st_url = format!("{base_url}/{sub}.state.txt");

        on_progress(PbfDeltaApplyProgress {
            current_diff: idx,
            total_diffs,
            sequence: seq,
            downloaded_bytes: downloaded_total,
            stage: format!("Downloading OSM diff {idx}/{total_diffs} (#{seq})..."),
        });

        let mut resp = client.get(&osc_url).send().await?;
        if !resp.status().is_success() {
            anyhow::bail!(
                "Replication server returned HTTP {} downloading diff #{seq} ({osc_url})",
                resp.status().as_u16()
            );
        }
        if let Some(cl) = resp.content_length()
            && cl > MAX_SINGLE_OSC_GZ_BYTES
        {
            anyhow::bail!(
                "OSM diff #{seq} compressed size ({cl} bytes) exceeds safety ceiling ({MAX_SINGLE_OSC_GZ_BYTES} bytes)"
            );
        }

        let osc_file_path = tmp_dir.path().join(format!("diff_{seq}.osc.gz"));
        {
            let mut out_f = tokio::fs::File::create(&osc_file_path).await?;
            let mut diff_bytes = 0u64;
            while let Some(chunk) = resp.chunk().await? {
                if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                    anyhow::bail!("Delta update cancelled by user");
                }
                diff_bytes = diff_bytes.saturating_add(chunk.len() as u64);
                if diff_bytes > MAX_SINGLE_OSC_GZ_BYTES {
                    anyhow::bail!(
                        "OSM diff #{seq} exceeded safe compressed byte ceiling ({MAX_SINGLE_OSC_GZ_BYTES} bytes)"
                    );
                }
                tokio::io::AsyncWriteExt::write_all(&mut out_f, &chunk).await?;
                downloaded_total = downloaded_total.saturating_add(chunk.len() as u64);
            }
            tokio::io::AsyncWriteExt::flush(&mut out_f).await?;
        }

        if let Ok(Some(st)) = fetch_state_txt(&client, &st_url, cancel.as_ref()).await {
            last_ts = st.timestamp_unix;
        } else if let Some(rts) = check.remote_timestamp_unix {
            last_ts = rts;
        }

        on_progress(PbfDeltaApplyProgress {
            current_diff: idx,
            total_diffs,
            sequence: seq,
            downloaded_bytes: downloaded_total,
            stage: format!("Merging OSM diff {idx}/{total_diffs} (#{seq}) into delta index..."),
        });

        let cancel_parse = cancel.clone();
        let osc_path_clone = osc_file_path.clone();
        store = tokio::task::spawn_blocking(move || -> Result<DeltaStoreBuilder> {
            let f = std::fs::File::open(&osc_path_clone)?;
            ingest_osc_gz_stream(f, &mut store, cancel_parse.as_deref())?;
            Ok(store)
        })
        .await??;
        let _ = std::fs::remove_file(&osc_file_path);

        last_seq = seq;
        applied_now += 1;
    }

    on_progress(PbfDeltaApplyProgress {
        current_diff: total_diffs,
        total_diffs,
        sequence: last_seq,
        downloaded_bytes: downloaded_total,
        stage: "Saving verified immutable delta overlay (.wfdelta)...".to_string(),
    });

    let pbf_save = pbf_path.to_path_buf();
    let expected_fp = base_hdr.base_fingerprint_sha256.clone();
    let expected_len = base_hdr.base_bytes;
    let base_url_save = base_url.clone();
    let cadence_save = cadence.clone();
    let cancel_save = cancel.clone();
    let lock_hold = _delta_lock.clone();
    let saved_meta = tokio::task::spawn_blocking(move || -> Result<PbfDeltaMeta> {
        let _hold = lock_hold;
        // P0-02: Verify base .osm.pbf snapshot identity did NOT change while diffs were downloading!
        let cur_base = read_base_pbf_header_meta(&pbf_save, require_https)?;
        if cur_base.base_bytes != expected_len || cur_base.base_fingerprint_sha256 != expected_fp {
            anyhow::bail!(
                "Base .osm.pbf changed on disk while applying delta updates; aborting commit to preserve snapshot consistency."
            );
        }
        let prev_meta = read_valid_delta_meta_for_base(&pbf_save, &cur_base).map(|(m, _)| m);
        let start_seq = prev_meta.as_ref().map_or(local_seq, |d| d.start_sequence);
        let prev_applied = prev_meta.as_ref().map_or(0, |d| d.applied_diffs);

        let (_, meta_path, _) = pbf_delta_paths(&pbf_save);
        // P0-03: Propagate CSPRNG errors, retry filename collisions on AlreadyExists without ever
        // touching existing active generations, and ONLY delete files created by THIS operation!
        let (gen_filename, gen_bin_path, gen_file) = create_unique_delta_gen_file(&pbf_save)?;

        // P0-03: Write brand-new IMMUTABLE generation binary file first (sync_all inside)!
        let (sha, delta_bytes) =
            match write_delta_bin_file_into(gen_file, &store, cancel_save.as_deref()) {
                Ok(v) => v,
                Err(e) => {
                    let _ = remove_file_safe_no_reparse(&gen_bin_path);
                    return Err(e);
                }
            };

        if cancel_save
            .as_deref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            let _ = remove_file_safe_no_reparse(&gen_bin_path);
            anyhow::bail!("Delta update cancelled by user prior to commit");
        }

        let deleted_count = store.count_deleted();
        let meta = PbfDeltaMeta {
            format_version: DELTA_FORMAT_VERSION,
            base_bytes: cur_base.base_bytes,
            base_fingerprint_sha256: cur_base.base_fingerprint_sha256,
            base_replication_timestamp: cur_base.replication_timestamp,
            base_replication_sequence: cur_base.replication_sequence,
            base_mtime_unix: cur_base.base_mtime_unix,
            replication_base_url: base_url_save,
            cadence: cadence_save,
            start_sequence: start_seq,
            current_sequence: last_seq,
            current_timestamp_unix: last_ts,
            applied_diffs: prev_applied.saturating_add(applied_now),
            delta_filename: gen_filename.clone(),
            delta_sha256: sha,
            delta_bytes,
            node_count: store.nodes.len() as u64,
            way_count: store.ways.len() as u64,
            rel_count: store.rels.len() as u64,
            deleted_count,
        };
        let meta_bytes = serde_json::to_vec_pretty(&meta)?;
        let (tmp_meta_path, mut mf) = match create_unique_tmp_meta_file(&meta_path) {
            Ok(v) => v,
            Err(e) => {
                let _ = remove_file_safe_no_reparse(&gen_bin_path);
                return Err(e);
            }
        };
        if let Err(e) = mf.write_all(&meta_bytes).and_then(|_| mf.sync_all()) {
            drop(mf);
            let _ = remove_file_safe_no_reparse(&tmp_meta_path);
            let _ = remove_file_safe_no_reparse(&gen_bin_path);
            return Err(e.into());
        }
        drop(mf);

        // P1-01 & P1-06: Re-verify base snapshot identity AND cancellation IMMEDIATELY BEFORE the
        // single atomic manifest swap (after binary/manifest writes & sync_all have completed)!
        let pre_swap_base = match read_base_pbf_header_meta(&pbf_save, require_https) {
            Ok(b) => b,
            Err(e) => {
                let _ = remove_file_safe_no_reparse(&tmp_meta_path);
                let _ = remove_file_safe_no_reparse(&gen_bin_path);
                return Err(e);
            }
        };
        if pre_swap_base.base_bytes != expected_len
            || pre_swap_base.base_fingerprint_sha256 != expected_fp
        {
            let _ = remove_file_safe_no_reparse(&tmp_meta_path);
            let _ = remove_file_safe_no_reparse(&gen_bin_path);
            anyhow::bail!(
                "Base .osm.pbf changed on disk immediately prior to commit; aborting manifest swap."
            );
        }
        if cancel_save
            .as_deref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            let _ = remove_file_safe_no_reparse(&tmp_meta_path);
            let _ = remove_file_safe_no_reparse(&gen_bin_path);
            anyhow::bail!("Delta update cancelled by user prior to commit");
        }

        // P0-01 & P0-02: Crash-atomic manifest swap; ONLY GC superseded generations when durable!
        let outcome = atomic_replace_file(&tmp_meta_path, &meta_path);
        finalize_manifest_swap(&pbf_save, &gen_filename, &gen_bin_path, &tmp_meta_path, outcome)?;
        Ok(meta)
    })
    .await??;

    let synced_ymd = format_utc_date_ymd(saved_meta.current_timestamp_unix);
    let final_gen_key = format_pbf_generation_key(
        saved_meta.base_bytes,
        &saved_meta.base_fingerprint_sha256,
        true,
        Some(saved_meta.current_sequence),
        Some(saved_meta.delta_sha256.as_str()),
        saved_meta.delta_bytes,
    );
    let final_status = PbfDeltaCheckResult {
        path: check.path.clone(),
        supported: true,
        reason: None,
        replication_base_url: Some(saved_meta.replication_base_url.clone()),
        cadence: saved_meta.cadence.clone(),
        base_bytes: saved_meta.base_bytes,
        base_timestamp_unix: saved_meta.base_replication_timestamp,
        local_sequence: Some(saved_meta.current_sequence),
        local_timestamp_unix: Some(saved_meta.current_timestamp_unix),
        remote_sequence: Some(remote_seq),
        remote_timestamp_unix: Some(last_ts),
        pending_diffs: remote_seq.saturating_sub(saved_meta.current_sequence),
        behind_hours: Some(0),
        outdated_summary: Some(format!(
            "Up to date through {synced_ymd} (#{}) — +{} {} diff{} synced.",
            saved_meta.current_sequence,
            saved_meta.applied_diffs,
            cadence_noun(&saved_meta.cadence),
            if saved_meta.applied_diffs == 1 {
                ""
            } else {
                "s"
            }
        )),
        est_download_mb: 0,
        delta_active: true,
        delta_bytes: saved_meta.delta_bytes,
        applied_diffs_total: saved_meta.applied_diffs,
        recommend_full_refresh: false,
        pbf_generation_key: final_gen_key,
    };

    Ok(PbfDeltaApplyResult {
        path: check.path,
        applied_now,
        downloaded_bytes: downloaded_total,
        updated_nodes: saved_meta.node_count,
        updated_ways: saved_meta.way_count,
        updated_rels: saved_meta.rel_count,
        deleted_elements: saved_meta.deleted_count,
        status: final_status,
    })
}

/// Read-only in-memory view of a validated `.wfdelta.bin` overlay filtered to the current build's
/// `padded_boxes` (nodes) while preserving ALL overridden node/way/relation IDs as compact sorted
/// vectors so stale base PBF items are suppressed accurately even when moved out of bbox.
pub(crate) struct PbfDeltaOverlay {
    pub overridden_node_ids: Vec<i64>,
    pub in_bbox_nodes: Vec<DeltaNodeRecord>,
    pub overridden_way_ids: Vec<u64>,
    pub upsert_ways: Vec<DeltaWayRecord>,
    pub overridden_rel_ids: Vec<u64>,
    pub upsert_rels: Vec<DeltaRelRecord>,
}

pub(crate) struct PbfDeltaSnapshot {
    pub overlay: Option<PbfDeltaOverlay>,
    pub base_bytes: u64,
    pub base_identity: PbfFileIdentity,
    pub base_fingerprint_sha256: String,
    pub pbf_generation_key: String,
}

impl PbfDeltaOverlay {
    /// Atomically binds the build's `pbf_generation_key`, OS file identity, and loaded immutable
    /// delta overlay from ONE pinned open file handle so streaming passes and generation identity
    /// can never diverge across file versions (P3-03 / P4-01).
    pub(crate) fn load_snapshot_from_file(
        pinned_file: &std::fs::File,
        pbf_path: &Path,
        padded_boxes: &[[f64; 4]],
        cancel: Option<&AtomicBool>,
    ) -> Result<PbfDeltaSnapshot> {
        let base = read_base_pbf_header_meta_from_file(pinned_file, pbf_path, true)?;
        let Some((dm, bin_path)) = read_valid_delta_meta_for_base(pbf_path, &base) else {
            let gen_key = format_pbf_generation_key(
                base.base_bytes,
                &base.base_fingerprint_sha256,
                false,
                None,
                None,
                0,
            );
            return Ok(PbfDeltaSnapshot {
                overlay: None,
                base_bytes: base.base_bytes,
                base_identity: base.base_identity,
                base_fingerprint_sha256: base.base_fingerprint_sha256,
                pbf_generation_key: gen_key,
            });
        };
        let gen_key = format_pbf_generation_key(
            base.base_bytes,
            &base.base_fingerprint_sha256,
            true,
            Some(dm.current_sequence),
            Some(dm.delta_sha256.as_str()),
            dm.delta_bytes,
        );
        reject_reparse_if_exists(&bin_path)?;

        let padded_nano: Vec<[i64; 4]> = padded_boxes
            .iter()
            .map(|&[s, w, n, e]| {
                [
                    (s * 1e9).floor() as i64,
                    (w * 1e9).floor() as i64,
                    (n * 1e9).ceil() as i64,
                    (e * 1e9).ceil() as i64,
                ]
            })
            .collect();
        let in_any = |nlat: i64, nlon: i64| -> bool {
            padded_nano
                .iter()
                .any(|&[s, w, n, e]| nlat >= s && nlat <= n && nlon >= w && nlon <= e)
        };

        let f = std::fs::File::open(&bin_path)?;
        let mut hr = HashingReader {
            inner: BufReader::with_capacity(256 * 1024, f),
            hasher: Sha256::new(),
        };
        let mut hdr = [0u8; 32];
        hr.read_exact(&mut hdr)?;
        if &hdr[0..8] != DELTA_MAGIC {
            anyhow::bail!(
                "Corrupted delta overlay header magic in {}",
                bin_path.display()
            );
        }
        let node_count = u64::from_le_bytes(hdr[8..16].try_into().unwrap()) as usize;
        let way_count = u64::from_le_bytes(hdr[16..24].try_into().unwrap()) as usize;
        let rel_count = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;
        if node_count > MAX_DELTA_NODES || way_count > MAX_DELTA_WAYS || rel_count > MAX_DELTA_RELS
        {
            anyhow::bail!("Delta overlay header exceeds safe ceilings");
        }

        let mut payload_and_index_mem: u64 = (node_count as u64)
            .saturating_mul(8)
            .saturating_add((way_count as u64).saturating_mul(8))
            .saturating_add((rel_count as u64).saturating_mul(8));
        let mut total_refs = 0usize;
        let mut total_outers = 0usize;
        if payload_and_index_mem > MAX_DELTA_TOTAL_MEM_BYTES {
            anyhow::bail!("Delta overlay index exceeds safe memory ceiling");
        }

        let mut overridden_node_ids = Vec::with_capacity(node_count);
        let mut in_bbox_nodes: Vec<DeltaNodeRecord> = Vec::new();
        for idx in 0..node_count {
            if idx.is_multiple_of(8192) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user while loading PBF delta overlay");
            }
            let mut nb = [0u8; 25];
            hr.read_exact(&mut nb)?;
            let id = i64::from_le_bytes(nb[0..8].try_into().unwrap());
            let deleted = nb[8] != 0;
            let lat_nano = i64::from_le_bytes(nb[9..17].try_into().unwrap());
            let lon_nano = i64::from_le_bytes(nb[17..25].try_into().unwrap());
            let tags = read_tags_bin(&mut hr)?;
            overridden_node_ids.push(id);
            if !deleted && in_any(lat_nano, lon_nano) {
                let rec = DeltaNodeRecord {
                    id,
                    deleted: false,
                    lat_nano,
                    lon_nano,
                    tags,
                };
                let next_payload =
                    payload_and_index_mem.saturating_add(node_payload_mem_bytes(&rec));
                let peak = next_payload.saturating_add(vec_push_peak_bytes::<DeltaNodeRecord>(
                    in_bbox_nodes.len(),
                    in_bbox_nodes.capacity(),
                    true,
                ));
                if peak > MAX_DELTA_TOTAL_MEM_BYTES {
                    anyhow::bail!("Delta overlay exceeded safe memory ceiling while loading nodes");
                }
                payload_and_index_mem = next_payload;
                in_bbox_nodes.push(rec);
            }
        }
        overridden_node_ids.sort_unstable();

        let mut overridden_way_ids = Vec::with_capacity(way_count);
        let mut upsert_ways: Vec<DeltaWayRecord> = Vec::new();
        for idx in 0..way_count {
            if idx.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user while loading PBF delta overlay");
            }
            let mut wb = [0u8; 13];
            hr.read_exact(&mut wb)?;
            let id = u64::from_le_bytes(wb[0..8].try_into().unwrap());
            let deleted = wb[8] != 0;
            let ref_count = u32::from_le_bytes(wb[9..13].try_into().unwrap()) as usize;
            if ref_count > MAX_STREAMING_RAW_WAY_REFS {
                anyhow::bail!("Corrupted delta way ref count {ref_count}");
            }
            let mut raw_refs = vec![0u8; ref_count * 8];
            hr.read_exact(&mut raw_refs)?;
            let tags = read_tags_bin(&mut hr)?;
            overridden_way_ids.push(id);
            if !deleted && ref_count >= 2 {
                total_refs = total_refs.saturating_add(ref_count);
                if total_refs > MAX_DELTA_TOTAL_WAY_REFS {
                    anyhow::bail!(
                        "Delta overlay exceeded safe way reference ceiling while loading"
                    );
                }
                let mut refs = Vec::with_capacity(ref_count);
                for ch in raw_refs.as_chunks::<8>().0 {
                    refs.push(i64::from_le_bytes(*ch));
                }
                let rec = DeltaWayRecord {
                    id,
                    deleted: false,
                    refs,
                    tags: tags.into_iter().collect(),
                };
                let next_payload =
                    payload_and_index_mem.saturating_add(way_payload_mem_bytes(&rec));
                let peak = next_payload
                    .saturating_add(vec_push_peak_bytes::<DeltaNodeRecord>(
                        in_bbox_nodes.len(),
                        in_bbox_nodes.capacity(),
                        false,
                    ))
                    .saturating_add(vec_push_peak_bytes::<DeltaWayRecord>(
                        upsert_ways.len(),
                        upsert_ways.capacity(),
                        true,
                    ));
                if peak > MAX_DELTA_TOTAL_MEM_BYTES {
                    anyhow::bail!("Delta overlay exceeded safe memory ceiling while loading ways");
                }
                payload_and_index_mem = next_payload;
                upsert_ways.push(rec);
            }
        }
        overridden_way_ids.sort_unstable();

        let mut overridden_rel_ids = Vec::with_capacity(rel_count);
        let mut upsert_rels: Vec<DeltaRelRecord> = Vec::new();
        for idx in 0..rel_count {
            if idx.is_multiple_of(1024) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user while loading PBF delta overlay");
            }
            let mut rb = [0u8; 13];
            hr.read_exact(&mut rb)?;
            let id = u64::from_le_bytes(rb[0..8].try_into().unwrap());
            let deleted = rb[8] != 0;
            let outer_count = u32::from_le_bytes(rb[9..13].try_into().unwrap()) as usize;
            if outer_count > MAX_REL_OUTER_WAYS {
                anyhow::bail!("Corrupted delta relation outer count {outer_count}");
            }
            let mut raw_out = vec![0u8; outer_count * 8];
            hr.read_exact(&mut raw_out)?;
            let tags = read_tags_bin(&mut hr)?;
            overridden_rel_ids.push(id);
            if !deleted && outer_count > 0 && !tags.is_empty() {
                total_outers = total_outers.saturating_add(outer_count);
                if total_outers > MAX_DELTA_TOTAL_REL_OUTERS {
                    anyhow::bail!(
                        "Delta overlay exceeded safe relation member ceiling while loading"
                    );
                }
                let mut outer_ids = Vec::with_capacity(outer_count);
                for ch in raw_out.as_chunks::<8>().0 {
                    outer_ids.push(u64::from_le_bytes(*ch));
                }
                let rec = DeltaRelRecord {
                    id,
                    deleted: false,
                    outer_ids,
                    tags: tags.into_iter().collect(),
                };
                let next_payload =
                    payload_and_index_mem.saturating_add(rel_payload_mem_bytes(&rec));
                let peak = next_payload
                    .saturating_add(vec_push_peak_bytes::<DeltaNodeRecord>(
                        in_bbox_nodes.len(),
                        in_bbox_nodes.capacity(),
                        false,
                    ))
                    .saturating_add(vec_push_peak_bytes::<DeltaWayRecord>(
                        upsert_ways.len(),
                        upsert_ways.capacity(),
                        false,
                    ))
                    .saturating_add(vec_push_peak_bytes::<DeltaRelRecord>(
                        upsert_rels.len(),
                        upsert_rels.capacity(),
                        true,
                    ));
                if peak > MAX_DELTA_TOTAL_MEM_BYTES {
                    anyhow::bail!(
                        "Delta overlay exceeded safe memory ceiling while loading relations"
                    );
                }
                payload_and_index_mem = next_payload;
                upsert_rels.push(rec);
            }
        }
        overridden_rel_ids.sort_unstable();

        let mut trailing = [0u8; 1];
        if hr.read(&mut trailing)? != 0 {
            anyhow::bail!("Corrupted delta overlay: unexpected trailing bytes");
        }
        let actual_sha = hex::encode(hr.hasher.finalize());
        if !actual_sha.eq_ignore_ascii_case(&dm.delta_sha256) {
            anyhow::bail!(
                "Delta overlay integrity check failed (SHA-256 mismatch); reset or re-apply delta update."
            );
        }

        Ok(PbfDeltaSnapshot {
            overlay: Some(Self {
                overridden_node_ids,
                in_bbox_nodes,
                overridden_way_ids,
                upsert_ways,
                overridden_rel_ids,
                upsert_rels,
            }),
            base_bytes: base.base_bytes,
            base_identity: base.base_identity,
            base_fingerprint_sha256: base.base_fingerprint_sha256,
            pbf_generation_key: gen_key,
        })
    }

    /// Re-verifies OS file identity (inode/dev/ctime/mtime/len on the open handle AND at `pbf_path`)
    /// plus cryptographic base fingerprint after streaming completes so neither in-place writes
    /// anywhere in the file nor atomic rename replacements can slip past verification (P3-03 / P4-01).
    pub(crate) fn verify_file_snapshot_unchanged(
        pinned_file: &std::fs::File,
        pbf_path: &Path,
        snap: &PbfDeltaSnapshot,
    ) -> Result<()> {
        let handle_id = PbfFileIdentity::from_metadata(&pinned_file.metadata()?);
        if handle_id != snap.base_identity {
            anyhow::bail!(
                "Base .osm.pbf was modified in place while streaming; retry the build so geometry matches the current snapshot."
            );
        }
        let path_id = PbfFileIdentity::from_metadata(&std::fs::metadata(pbf_path)?);
        if path_id != snap.base_identity {
            anyhow::bail!(
                "Base .osm.pbf was replaced on disk while streaming; retry the build so geometry matches the current snapshot."
            );
        }
        let after = read_base_pbf_header_meta_from_file(pinned_file, pbf_path, true)?;
        if after.base_bytes != snap.base_bytes
            || after.base_fingerprint_sha256 != snap.base_fingerprint_sha256
        {
            anyhow::bail!(
                "Base .osm.pbf fingerprint changed while streaming; retry the build so geometry matches the current snapshot."
            );
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn is_node_overridden(&self, id: i64) -> bool {
        self.overridden_node_ids.binary_search(&id).is_ok()
    }

    #[inline]
    pub(crate) fn is_way_overridden(&self, id: u64) -> bool {
        self.overridden_way_ids.binary_search(&id).is_ok()
    }

    #[inline]
    pub(crate) fn is_rel_overridden(&self, id: u64) -> bool {
        self.overridden_rel_ids.binary_search(&id).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osm::{PbfStreamOptions, read_osm_pbf_streaming};
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use wf_ir::projection::LocalProjector;

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn push_sint64(out: &mut Vec<u8>, v: i64) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        push_varint(out, zz);
    }

    fn make_blob_frame(blob_type: &str, raw_payload: &[u8]) -> Vec<u8> {
        let mut blob_msg = Vec::new();
        blob_msg.push((1 << 3) | 2);
        push_varint(&mut blob_msg, raw_payload.len() as u64);
        blob_msg.extend_from_slice(raw_payload);
        blob_msg.push(2 << 3);
        push_varint(&mut blob_msg, raw_payload.len() as u64);

        let mut hdr = Vec::new();
        hdr.push((1 << 3) | 2);
        push_varint(&mut hdr, blob_type.len() as u64);
        hdr.extend_from_slice(blob_type.as_bytes());
        hdr.push(3 << 3);
        push_varint(&mut hdr, blob_msg.len() as u64);

        let mut out = Vec::new();
        out.extend_from_slice(&(hdr.len() as u32).to_be_bytes());
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&blob_msg);
        out
    }

    fn make_osm_header_frame(ts: i64, seq: Option<u64>, base_url: Option<&str>) -> Vec<u8> {
        let mut hb = Vec::new();
        for feat in ["OsmSchema-V0.6", "DenseNodes"] {
            hb.push((4 << 3) | 2);
            push_varint(&mut hb, feat.len() as u64);
            hb.extend_from_slice(feat.as_bytes());
        }
        // field 32: osmosis_replication_timestamp (int64)
        push_varint(&mut hb, 32 << 3);
        push_varint(&mut hb, ts as u64);
        if let Some(s) = seq {
            // field 33: osmosis_replication_sequence_number (int64)
            push_varint(&mut hb, 33 << 3);
            push_varint(&mut hb, s);
        }
        if let Some(u) = base_url {
            // field 34: osmosis_replication_base_url (string)
            push_varint(&mut hb, (34 << 3) | 2);
            push_varint(&mut hb, u.len() as u64);
            hb.extend_from_slice(u.as_bytes());
        }
        make_blob_frame("OSMHeader", &hb)
    }

    fn make_dense_nodes_group(nodes: &[(i64, f64, f64)]) -> Vec<u8> {
        let mut ids = Vec::new();
        let mut lats = Vec::new();
        let mut lons = Vec::new();
        let (mut pi, mut pla, mut plo) = (0i64, 0i64, 0i64);
        for &(id, lat, lon) in nodes {
            let la = (lat * 1e7).round() as i64;
            let lo = (lon * 1e7).round() as i64;
            push_sint64(&mut ids, id - pi);
            push_sint64(&mut lats, la - pla);
            push_sint64(&mut lons, lo - plo);
            pi = id;
            pla = la;
            plo = lo;
        }
        let mut dn = Vec::new();
        for (fnum, buf) in [(1u8, ids), (8u8, lats), (9u8, lons)] {
            dn.push((fnum << 3) | 2);
            push_varint(&mut dn, buf.len() as u64);
            dn.extend_from_slice(&buf);
        }
        let mut g = Vec::new();
        g.push((2 << 3) | 2);
        push_varint(&mut g, dn.len() as u64);
        g.extend_from_slice(&dn);
        g
    }

    fn make_way_msg(id: u64, tags: &[(u32, u32)], refs: &[i64]) -> Vec<u8> {
        let mut w = Vec::new();
        w.push(1 << 3);
        push_varint(&mut w, id);
        let mut ks = Vec::new();
        let mut vs = Vec::new();
        for &(k, v) in tags {
            push_varint(&mut ks, u64::from(k));
            push_varint(&mut vs, u64::from(v));
        }
        if !ks.is_empty() {
            w.push((2 << 3) | 2);
            push_varint(&mut w, ks.len() as u64);
            w.extend_from_slice(&ks);
            w.push((3 << 3) | 2);
            push_varint(&mut w, vs.len() as u64);
            w.extend_from_slice(&vs);
        }
        let mut rb = Vec::new();
        let mut prev = 0i64;
        for &r in refs {
            push_sint64(&mut rb, r - prev);
            prev = r;
        }
        w.push((8 << 3) | 2);
        push_varint(&mut w, rb.len() as u64);
        w.extend_from_slice(&rb);
        w
    }

    fn make_pb_frame(strings: &[&str], groups: &[Vec<u8>]) -> Vec<u8> {
        let mut st = Vec::new();
        for s in strings {
            st.push((1 << 3) | 2);
            push_varint(&mut st, s.len() as u64);
            st.extend_from_slice(s.as_bytes());
        }
        let mut pb = Vec::new();
        pb.push((1 << 3) | 2);
        push_varint(&mut pb, st.len() as u64);
        pb.extend_from_slice(&st);
        for g in groups {
            pb.push((2 << 3) | 2);
            push_varint(&mut pb, g.len() as u64);
            pb.extend_from_slice(g);
        }
        make_blob_frame("OSMData", &pb)
    }

    fn gzip_bytes(s: &str) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(s.as_bytes()).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn replication_state_and_url_allowlist_validation_work() {
        let st = parse_replication_state_txt(
            "#Sun Dec 27 00:18:12 UTC 2026\nsequenceNumber=5219\ntimestamp=2026-12-27T00\\:00\\:00Z\n",
        )
        .unwrap();
        assert_eq!(st.sequence_number, 5219);
        assert_eq!(st.timestamp_unix, 1798329600);
        assert_eq!(replication_seq_subpath(5219), "000/005/219");
        assert!(parse_osm_replication_timestamp("2026-02-29T00:00:00Z").is_none());
        assert!(parse_osm_replication_timestamp("2024-02-29T12:34:56Z").is_some());

        // Trusted HTTPS + legacy HTTP upgrade
        assert_eq!(
            normalize_and_validate_replication_url(
                "http://download.geofabrik.de/europe/germany-updates/",
                true
            )
            .as_deref(),
            Some("https://download.geofabrik.de/europe/germany-updates")
        );
        assert_eq!(
            normalize_and_validate_replication_url(
                "https://planet.openstreetmap.org/replication/day/",
                true
            )
            .as_deref(),
            Some("https://planet.openstreetmap.org/replication/day")
        );
        // Untrusted hosts / path traversal rejected
        assert!(
            normalize_and_validate_replication_url(
                "https://evil.example.com/replication/day",
                true
            )
            .is_none()
        );
        assert!(
            normalize_and_validate_replication_url(
                "https://download.geofabrik.de/europe/../etc-updates",
                true
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn incremental_osc_gz_delta_overlay_merges_create_modify_delete_and_verifies_sha256() {
        let tmp = tempfile::tempdir().unwrap();
        // Base PBF stamped at 2026-12-24T00:00:00Z (NO sequenceNumber -> exercises binary search!)
        let base_ts = parse_osm_replication_timestamp("2026-12-24T00:00:00Z").unwrap();

        let strs = ["", "highway", "motorway", "name", "Old Highway", "primary"];
        let gn = make_dense_nodes_group(&[
            (1, 52.500, 13.400),
            (2, 52.510, 13.410),
            (3, 52.520, 13.420),
            (4, 52.530, 13.430),
        ]);
        let mut gw = Vec::new();
        for wm in [
            // Way 100: will be MODIFIED in diff #5217 (renamed to "Updated Autobahn")
            make_way_msg(100, &[(1, 2), (3, 4)], &[1, 2]),
            // Way 101: will be DELETED in diff #5218
            make_way_msg(101, &[(1, 5)], &[3, 4]),
        ] {
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm.len() as u64);
            gw.extend_from_slice(&wm);
        }
        let mut pbf_bytes = make_osm_header_frame(base_ts, None, None);
        pbf_bytes.extend_from_slice(&make_pb_frame(&strs, &[gn, gw]));
        let pbf_path = tmp.path().join("test-base-latest.osm.pbf");
        std::fs::write(&pbf_path, &pbf_bytes).unwrap();

        let diff_5217_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<osmChange version="0.6">
  <create>
    <node id="10" lat="52.505" lon="13.405"><tag k="place" v="town"/><tag k="name" v="Delta Town"/></node>
    <node id="11" lat="52.506" lon="13.406"/>
    <way id="200">
      <nd ref="10"/><nd ref="11"/>
      <tag k="highway" v="motorway"/>
      <tag k="name" v="Brand New Expressway"/>
    </way>
  </create>
  <modify>
    <way id="100">
      <nd ref="1"/><nd ref="2"/>
      <tag k="highway" v="motorway"/>
      <tag k="name" v="Updated Autobahn"/>
    </way>
  </modify>
</osmChange>"#;

        let diff_5218_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<osmChange version="0.6">
  <delete>
    <way id="101"/>
  </delete>
  <create>
    <node id="20" lat="52.500" lon="13.400"/>
    <node id="21" lat="52.500" lon="13.402"/>
    <node id="22" lat="52.502" lon="13.402"/>
    <node id="23" lat="52.502" lon="13.400"/>
    <way id="201"><nd ref="20"/><nd ref="21"/><nd ref="22"/><nd ref="23"/><nd ref="20"/></way>
    <relation id="300">
      <member type="way" ref="201" role="outer"/>
      <tag k="natural" v="water"/>
    </relation>
  </create>
</osmChange>"#;

        let routes: Arc<HashMap<String, Vec<u8>>> = Arc::new(HashMap::from([
            (
                "/rep/state.txt".to_string(),
                b"sequenceNumber=5218\ntimestamp=2026-12-26T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/005/216.state.txt".to_string(),
                b"sequenceNumber=5216\ntimestamp=2026-12-24T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/005/217.state.txt".to_string(),
                b"sequenceNumber=5217\ntimestamp=2026-12-25T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/005/218.state.txt".to_string(),
                b"sequenceNumber=5218\ntimestamp=2026-12-26T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/005/217.osc.gz".to_string(),
                gzip_bytes(diff_5217_xml),
            ),
            (
                "/rep/000/005/218.osc.gz".to_string(),
                gzip_bytes(diff_5218_xml),
            ),
        ]));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes_srv = routes.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let rmap = routes_srv.clone();
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 2048];
                    let n = sock.read(&mut req_buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    if let Some(body) = rmap.get(path) {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    } else {
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                    }
                });
            }
        });

        let base_url = format!("http://{addr}/rep");
        let check = check_pbf_delta_update_inner(&pbf_path, Some(&base_url), false, None)
            .await
            .unwrap();
        assert!(check.supported);
        assert_eq!(check.local_sequence, Some(5216));
        assert_eq!(check.remote_sequence, Some(5218));
        assert_eq!(check.pending_diffs, 2);

        let applied = apply_pbf_delta_updates_inner(
            &pbf_path,
            Some(&base_url),
            false,
            None,
            Arc::new(|_| {}),
        )
        .await
        .unwrap();
        assert_eq!(applied.applied_now, 2);
        assert_eq!(applied.status.pending_diffs, 0);
        assert!(applied.status.delta_active);

        // Stream-read the base PBF WITH the delta overlay applied (Regional + Macro!)
        let proj = LocalProjector::new(52.51, 13.41);
        let reg = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 19.0,
                ..Default::default()
            },
        )
        .unwrap();
        let names: HashSet<&str> = reg.vectors.roads.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            reg.vectors.roads.len(),
            2,
            "Deleted way 101 must be gone; modified way 100 + created way 200 present: {names:?}"
        );
        assert!(names.contains("Updated Autobahn"));
        assert!(names.contains("Brand New Expressway"));
        assert!(!names.contains("Old Highway"));
        assert!(
            reg.vectors
                .economy_admin
                .iter()
                .any(|a| a.name == "Delta Town"),
            "Created delta town node must appear in economy_admin"
        );
        assert_eq!(
            reg.vectors.water.len(),
            1,
            "Created delta multipolygon water relation must assemble cleanly"
        );

        // Macro two-pass must also pick up modified + created highways and drop deleted way 101!
        let mac = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 250.0,
                force_macro_two_pass: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mac_ids: HashSet<u64> = mac.vectors.roads.iter().map(|r| r.id).collect();
        assert!(mac_ids.contains(&100));
        assert!(mac_ids.contains(&200));
        assert!(!mac_ids.contains(&101));

        // Tampering with the active immutable `.wfdelta.g<hex>.bin` MUST trigger SHA-256 verification error!
        let base_meta = read_base_pbf_header_meta(&pbf_path, false).unwrap();
        let (_, bin_path) = read_valid_delta_meta_for_base(&pbf_path, &base_meta).unwrap();
        let mut tampered = std::fs::read(&bin_path).unwrap();
        tampered[0] ^= 0xFF;
        std::fs::write(&bin_path, tampered).unwrap();
        let err = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 19.0,
                ..Default::default()
            },
        )
        .expect_err("Corrupted/tampered delta overlay must fail explicitly");
        assert!(
            err.to_string().contains("magic") || err.to_string().contains("SHA-256"),
            "Unexpected error: {err}"
        );

        // Removing sidecars restores base PBF cleanly
        remove_pbf_delta_sidecars(&pbf_path).unwrap();
        let base_only = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 19.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            base_only
                .vectors
                .roads
                .iter()
                .any(|r| r.name == "Old Highway")
        );

        srv.abort();
    }

    #[tokio::test]
    async fn v0170_pass1_regressions_base_fingerprint_xml_strictness_cancel_and_crossing_parity() {
        // 1. Cadence detection & lookback scaling (P2-05)
        assert_eq!(
            replication_cadence_from_url("https://planet.openstreetmap.org/replication/minute"),
            "minute"
        );
        assert_eq!(
            replication_cadence_from_url("https://planet.openstreetmap.org/replication/hour"),
            "hour"
        );
        assert_eq!(
            replication_cadence_from_url("https://download.geofabrik.de/europe/germany-updates"),
            "day"
        );

        // 2. Malformed OsmChange XML (truncated, invalid coords, missing root) MUST fail (P1-01)
        for bad_xml in [
            "<osmChange><create><node id=\"1\" lat=\"52.5\" lon=\"13.4\"/></create>",
            "<osmChange><create><node id=\"1\" lat=\"999.0\" lon=\"13.4\"/></create></osmChange>",
            "<osmChange><create><node id=\"1\"/></create></osmChange>",
            "<notOsmChange><create/></notOsmChange>",
            "<osmChange><create><way id=\"1\"></node></create></osmChange>",
        ] {
            let mut sb = DeltaStoreBuilder::default();
            let res = ingest_osc_gz_stream(gzip_bytes(bad_xml).as_slice(), &mut sb, None);
            assert!(
                res.is_err(),
                "Malformed OsmChange XML must be rejected: {bad_xml}"
            );
        }

        // 3. Same-size base PBF replacement invalidates previous overlay (P0-02),
        //    unchanged base way reflects moved/deleted nodes, AND delta crossing subtype preserved (P2-02)!
        let tmp = tempfile::tempdir().unwrap();
        let base_ts = parse_osm_replication_timestamp("2026-12-24T00:00:00Z").unwrap();
        let strs = ["", "highway", "primary", "name", "RoadA", "RoadB"];
        let gn = make_dense_nodes_group(&[
            (1, 52.500, 13.400),
            (2, 52.510, 13.410),
            (3, 52.520, 13.420),
            (4, 52.530, 13.430),
        ]);
        let mut gw = Vec::new();
        for wm in [
            make_way_msg(500, &[(1, 2), (3, 4)], &[1, 2]),
            make_way_msg(501, &[(1, 2), (3, 5)], &[3, 4]),
        ] {
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm.len() as u64);
            gw.extend_from_slice(&wm);
        }
        let mut pbf_a = make_osm_header_frame(base_ts, None, None);
        pbf_a.extend_from_slice(&make_pb_frame(&strs, &[gn, gw]));
        let pbf_path = tmp.path().join("same-size-test.osm.pbf");
        std::fs::write(&pbf_path, &pbf_a).unwrap();

        let diff_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<osmChange version="0.6">
  <modify>
    <node id="2" lat="52.550" lon="13.450"/>
  </modify>
  <delete>
    <node id="4"/>
  </delete>
  <create>
    <node id="99" lat="52.505" lon="13.405">
      <tag k="highway" v="crossing"/>
      <tag k="crossing" v="traffic_signals"/>
    </node>
  </create>
</osmChange>"#;

        let routes: Arc<HashMap<String, Vec<u8>>> = Arc::new(HashMap::from([
            (
                "/rep/state.txt".to_string(),
                b"sequenceNumber=101\ntimestamp=2026-12-25T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/000/100.state.txt".to_string(),
                b"sequenceNumber=100\ntimestamp=2026-12-24T00\\:00\\:00Z\n".to_vec(),
            ),
            (
                "/rep/000/000/101.state.txt".to_string(),
                b"sequenceNumber=101\ntimestamp=2026-12-25T00\\:00\\:00Z\n".to_vec(),
            ),
            ("/rep/000/000/101.osc.gz".to_string(), gzip_bytes(diff_xml)),
        ]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let r_srv = routes.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let rm = r_srv.clone();
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 2048];
                    let n = sock.read(&mut req_buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    if let Some(body) = rm.get(path) {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    } else {
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                    }
                });
            }
        });

        let base_url = format!("http://{addr}/rep");
        let applied = apply_pbf_delta_updates_inner(
            &pbf_path,
            Some(&base_url),
            false,
            None,
            Arc::new(|_| {}),
        )
        .await
        .unwrap();
        assert_eq!(applied.applied_now, 1);

        let proj = LocalProjector::new(52.51, 13.41);
        let ext = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 19.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ext.vectors.roads.len(), 1);
        assert_eq!(ext.vectors.roads[0].name, "RoadA");
        let (exp_x, exp_y) = proj.project(52.550, 13.450);
        let last_pt = ext.vectors.roads[0].points_xyz.last().unwrap();
        assert!((last_pt[0] - exp_x).abs() < 1.0 && (last_pt[2] - exp_y).abs() < 1.0);
        assert!(
            ext.vectors
                .props
                .iter()
                .any(|p| p.kind == "crosswalk" && p.subkind == "traffic_signals"),
            "Delta crossing node must preserve crossing=traffic_signals subkind"
        );

        // 4. Same-length base replacement with SAME timestamp -> different content -> overlay MUST be ignored (P0-02)!
        let strs_b = ["", "highway", "primary", "name", "RoadX", "RoadY"];
        let gn_b = make_dense_nodes_group(&[
            (1, 52.500, 13.400),
            (2, 52.510, 13.410),
            (3, 52.520, 13.420),
            (4, 52.530, 13.430),
        ]);
        let mut gw_b = Vec::new();
        for wm in [
            make_way_msg(500, &[(1, 2), (3, 4)], &[1, 2]),
            make_way_msg(501, &[(1, 2), (3, 5)], &[3, 4]),
        ] {
            gw_b.push((3 << 3) | 2);
            push_varint(&mut gw_b, wm.len() as u64);
            gw_b.extend_from_slice(&wm);
        }
        let mut pbf_b = make_osm_header_frame(base_ts, None, None);
        pbf_b.extend_from_slice(&make_pb_frame(&strs_b, &[gn_b, gw_b]));
        assert_eq!(
            pbf_a.len(),
            pbf_b.len(),
            "Test requires exact same-length replacement"
        );
        std::fs::write(&pbf_path, &pbf_b).unwrap();
        let ext_b = read_osm_pbf_streaming(
            &pbf_path,
            &proj,
            &[[52.45, 13.35, 52.60, 13.50]],
            &PbfStreamOptions {
                scale_divisor: 19.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            ext_b.vectors.roads.len(),
            2,
            "Same-size replacement base PBF must NOT inherit previous overlay"
        );

        // 5. Ahead-of-upstream sequence is rejected cleanly instead of reporting 0 pending (P1-02)
        let pbf_ahead_path = tmp.path().join("ahead-test.osm.pbf");
        let pbf_ahead = make_osm_header_frame(base_ts, Some(999), Some(&base_url));
        std::fs::write(&pbf_ahead_path, &pbf_ahead).unwrap();
        let ahead_chk = check_pbf_delta_update_inner(&pbf_ahead_path, None, false, None)
            .await
            .unwrap();
        assert!(!ahead_chk.supported);
        assert!(
            ahead_chk
                .reason
                .unwrap_or_default()
                .contains("ahead of upstream")
        );

        // 6. Cancel before apply commits nothing (P1-06)
        let cancel_flag = Arc::new(AtomicBool::new(true));
        let cancel_err = apply_pbf_delta_updates_inner(
            &pbf_path,
            Some(&base_url),
            false,
            Some(cancel_flag),
            Arc::new(|_| {}),
        )
        .await;
        assert!(cancel_err.is_err());

        // 7. Pass-2 regressions: strict unknown XML elements/text/CDATA rejection (P1-02),
        //    un-bypassable 4 MiB event ceiling on comments with `<`/`>` (P1-03),
        //    atomic replace + uncertain-durability generation preservation (P0-01/P0-02),
        //    and canonical pbf_generation_key stability across check vs cache (P2-03)!
        let mut s_bad = DeltaStoreBuilder::default();
        assert!(
            ingest_osc_gz_stream(
                gzip_bytes("<osmChange><modify><nod id=\"1\"/></modify></osmChange>").as_slice(),
                &mut s_bad,
                None,
            )
            .is_err(),
            "Unknown element <nod/> MUST fail parsing instead of silently advancing sequence"
        );
        assert!(
            ingest_osc_gz_stream(
                gzip_bytes("<osmChange><modify>stray text</modify></osmChange>").as_slice(),
                &mut s_bad,
                None,
            )
            .is_err(),
            "Non-whitespace stray character data MUST fail parsing"
        );
        assert!(
            ingest_osc_gz_stream(
                gzip_bytes("<osmChange><modify><![CDATA[bad]]></modify></osmChange>").as_slice(),
                &mut s_bad,
                None,
            )
            .is_err(),
            "CDATA construct MUST be rejected"
        );
        // Oversized XML comment filled with `<` and `>` (>4 MiB) MUST be rejected!
        let mut huge_comment = String::with_capacity(MAX_SINGLE_XML_EVENT_BYTES + 262_144);
        huge_comment.push_str("<osmChange><!--");
        for _ in 0..((MAX_SINGLE_XML_EVENT_BYTES / 2) + 65_536) {
            huge_comment.push_str("<>");
        }
        huge_comment.push_str("--></osmChange>");
        assert!(
            ingest_osc_gz_stream(gzip_bytes(&huge_comment).as_slice(), &mut s_bad, None).is_err(),
            "Oversized XML comment containing < and > MUST NOT bypass 4 MiB event ceiling"
        );

        // Uncertain post-rename durability preserves BOTH old and new generation binaries (P0-02)
        let dur_pbf = tmp.path().join("durability-test.osm.pbf");
        std::fs::write(&dur_pbf, b"dummy").unwrap();
        let old_gen = dur_pbf.with_file_name(pbf_delta_gen_filename(&dur_pbf, "0000000000000001"));
        let new_gen_name = pbf_delta_gen_filename(&dur_pbf, "0000000000000002");
        let new_gen = dur_pbf.with_file_name(&new_gen_name);
        let dummy_tmp = tmp
            .path()
            .join("durability-test.osm.pbf.wfdelta.meta.json.tmp.1");
        std::fs::write(&old_gen, b"old").unwrap();
        std::fs::write(&new_gen, b"new").unwrap();
        let res_uncertain = finalize_manifest_swap(
            &dur_pbf,
            &new_gen_name,
            &new_gen,
            &dummy_tmp,
            Ok(AtomicReplaceOutcome::ReplacedDurabilityUncertain(
                std::io::Error::other("simulated parent dir fsync failure"),
            )),
        );
        assert!(res_uncertain.is_err());
        assert!(
            old_gen.exists(),
            "Old generation MUST be preserved when durability is uncertain"
        );
        assert!(
            new_gen.exists(),
            "New generation MUST be preserved when durability is uncertain"
        );
        let res_durable = finalize_manifest_swap(
            &dur_pbf,
            &new_gen_name,
            &new_gen,
            &dummy_tmp,
            Ok(AtomicReplaceOutcome::Durable),
        );
        assert!(res_durable.is_ok());
        assert!(
            !old_gen.exists(),
            "Old generation MUST be GC'd once durability is confirmed"
        );
        assert!(new_gen.exists(), "Active generation MUST remain intact");

        // Canonical pbf_generation_key matches identically between local info and delta check!
        let local_info_b = inspect_pbf_local_replication_info(&pbf_path).unwrap();
        let check_b = check_pbf_delta_update_inner(&pbf_path, Some(&base_url), false, None)
            .await
            .unwrap();
        assert_eq!(local_info_b.pbf_generation_key, check_b.pbf_generation_key);

        // 8. Pass-3 regressions (P3-01, P3-02, P3-06, P3-07, P3-08):
        // P3-01: Unrelated files sharing prefix (e.g. `.wfdelta.backup.bin`) MUST NEVER be deleted!
        let unrelated_bin = dur_pbf.with_file_name("durability-test.osm.pbf.wfdelta.backup.bin");
        let unrelated_tmp = dur_pbf.with_file_name("durability-test.osm.pbf.wfdelta.notes.tmp.txt");
        std::fs::write(&unrelated_bin, b"keep-me").unwrap();
        std::fs::write(&unrelated_tmp, b"keep-me-too").unwrap();
        cleanup_stale_delta_bins(&dur_pbf, Some(&new_gen_name));
        assert!(
            unrelated_bin.exists(),
            "cleanup_stale_delta_bins MUST NOT delete unrecognized .bin files (P3-01)"
        );
        assert!(
            unrelated_tmp.exists(),
            "cleanup_stale_delta_bins MUST NOT delete unrecognized .tmp files (P3-01)"
        );

        // P3-02: Cancellation during XML parsing returns non-retryable error immediately (no spin!)
        let cancel_xml = AtomicBool::new(true);
        let cancel_xml_res = ingest_osc_gz_stream(
            gzip_bytes("<osmChange><modify><node id=\"1\" lat=\"52.5\" lon=\"13.4\"/></modify></osmChange>")
                .as_slice(),
            &mut s_bad,
            Some(&cancel_xml),
        );
        assert!(
            cancel_xml_res.is_err(),
            "Cancellation during XML parsing MUST abort immediately instead of retrying EINTR (P3-02)"
        );

        // P3-06: Duplicate trailing XML attributes MUST be rejected instead of early-returning!
        assert!(
            ingest_osc_gz_stream(
                gzip_bytes(
                    "<osmChange><modify><node id=\"1\" lat=\"52.5\" lon=\"13.4\" id=\"3\"/></modify></osmChange>"
                )
                .as_slice(),
                &mut s_bad,
                None,
            )
            .is_err(),
            "Duplicate trailing XML attribute MUST fail parsing (P3-06)"
        );

        // P3-07: Malformed non-ASCII / invalid digest in manifest is rejected & formatter never panics!
        let non_ascii_key = format_pbf_generation_key(
            123,
            "éééééééééééééééééé",
            true,
            Some(5),
            Some("éééééééééééééééééé"),
            42,
        );
        assert!(non_ascii_key.starts_with("v2:123:"));
        assert!(!is_valid_sha256_hex("éééééééééééééééé"));
        assert!(!is_valid_sha256_hex("not-hex"));
        assert!(is_valid_sha256_hex(&"a".repeat(64)));

        // P3-08: Relative basename-only path normalizes parent to "." instead of ""
        assert_eq!(parent_dir_or_dot(Path::new("map.osm.pbf")), Path::new("."));

        // 9. Pass-4 regressions (P4-04 & P4-05):
        // P4-04: Attribute-heavy element exceeding MAX_XML_ATTRS_PER_ELEM is rejected in O(1)
        let mut many_attrs =
            String::from("<osmChange><modify><node id=\"1\" lat=\"52.5\" lon=\"13.4\"");
        for i in 0..=MAX_XML_ATTRS_PER_ELEM {
            many_attrs.push_str(&format!(" a{i}=\"1\""));
        }
        many_attrs.push_str("/></modify></osmChange>");
        assert!(
            ingest_osc_gz_stream(gzip_bytes(&many_attrs).as_slice(), &mut s_bad, None).is_err(),
            "Element exceeding MAX_XML_ATTRS_PER_ELEM MUST be rejected (P4-04)"
        );

        // P4-05: Valid PBF basename with consecutive dots (`region..2026.osm.pbf`) resolves cleanly!
        let dot_pbf = tmp.path().join("region..2026.osm.pbf");
        let dot_gen = pbf_delta_gen_filename(&dot_pbf, "deadbeef01234567");
        assert!(
            resolve_validated_delta_bin_path(&dot_pbf, &dot_gen).is_some(),
            "Valid basename containing consecutive dots MUST resolve its generation binary (P4-05)"
        );
        assert!(
            resolve_validated_delta_bin_path(&dot_pbf, "../escape.bin").is_none(),
            "Path traversal MUST still be rejected"
        );

        // 10. v0.18.0 Planet-scale relation filtering: non-multipolygon route/boundary relations
        //     must be skipped during <create>/<modify> so global 12-day diffs never exhaust RAM,
        //     while real building/water/park multipolygons are preserved!
        let mut s_rel = DeltaStoreBuilder::default();
        let rel_osc = r#"<osmChange version="0.6">
          <create>
            <relation id="9001">
              <member type="way" ref="101" role=""/>
              <member type="way" ref="102" role="forward"/>
              <tag k="type" v="route"/>
              <tag k="route" v="bus"/>
              <tag k="name" v="Bus M48"/>
            </relation>
            <relation id="9002">
              <member type="way" ref="201" role="outer"/>
              <tag k="type" v="multipolygon"/>
              <tag k="building" v="yes"/>
              <tag k="name" v="Altes Museum"/>
            </relation>
          </create>
        </osmChange>"#;
        ingest_osc_gz_stream(gzip_bytes(rel_osc).as_slice(), &mut s_rel, None).unwrap();
        assert!(
            !s_rel.rels.contains_key(&9001),
            "Non-multipolygon bus route relation must be filtered out without storing tombstones on <create>"
        );
        let kept_rel = s_rel
            .rels
            .get(&9002)
            .expect("Valid building multipolygon relation must be kept");
        assert!(!kept_rel.deleted);
        assert_eq!(kept_rel.outer_ids, vec![201]);

        srv.abort();
    }

    #[test]
    fn test_delta_memory_accounting_blocks_hash_table_growth_over_ceiling() {
        // P0-01 regression: model 64-bit node HashMap growth from 2^26 (67,108,864) to 2^27
        // (134,217,728) buckets at node 58,720,257 without allocating gigabytes!
        assert_eq!(hashbrown_buckets_for_capacity(0), 0);
        assert_eq!(hashbrown_buckets_for_capacity(3), 4);
        assert_eq!(hashbrown_buckets_for_capacity(7), 8);
        assert_eq!(hashbrown_buckets_for_capacity(14), 16);
        assert_eq!(hashbrown_buckets_for_capacity(58_720_256), 67_108_864);
        assert_eq!(hashbrown_buckets_for_capacity(58_720_257), 134_217_728);

        let before_growth = estimate_delta_peak_mem_bytes(
            58_720_255, 58_720_256, true, 0, 0, false, 0, 0, false, 0,
        );
        let at_growth_boundary = estimate_delta_peak_mem_bytes(
            58_720_256, 58_720_256, true, 0, 0, false, 0, 0, false, 0,
        );
        // Transient resize overlap (2^26 + 2^27 buckets * (64+1) bytes ≈ 12.19 GiB) MUST exceed 8 GiB ceiling!
        #[cfg(target_pointer_width = "64")]
        {
            assert!(
                before_growth <= MAX_DELTA_TOTAL_MEM_BYTES,
                "Before growth peak ({before_growth}) should fit within 8 GiB"
            );
            assert!(
                at_growth_boundary > 12 * 1024 * 1024 * 1024,
                "Transient resize overlap must account for >12 GiB (got {at_growth_boundary})"
            );
            assert!(
                at_growth_boundary > MAX_DELTA_TOTAL_MEM_BYTES,
                "Growth past 58,720,256 nodes must be rejected BEFORE allocation"
            );
        }

        // Updating an existing key at full capacity does NOT trigger resize!
        let update_in_place = estimate_delta_peak_mem_bytes(
            58_720_256, 58_720_256, false, 0, 0, false, 0, 0, false, 0,
        );
        assert!(update_in_place < at_growth_boundary);

        // Live DeltaStoreBuilder enforcement with tiny synthetic ceiling rejects BEFORE HashMap grows!
        let mut store = DeltaStoreBuilder::default();
        let cap_16_steady =
            estimate_delta_peak_mem_bytes(14, 14, false, 0, 0, false, 0, 0, false, 0);
        let cap_16_to_32_resize =
            estimate_delta_peak_mem_bytes(14, 14, true, 0, 0, false, 0, 0, false, 0);
        assert!(cap_16_to_32_resize > cap_16_steady);
        store.max_mem_bytes_override = Some(cap_16_steady + 64);

        let mut inserted = 0i64;
        let mut hit_err = false;
        for id in 1..=64 {
            let cap_before = store.nodes.capacity();
            let res = store.upsert_node(DeltaNodeRecord {
                id,
                deleted: false,
                lat_nano: 0,
                lon_nano: 0,
                tags: Vec::new(),
            });
            if res.is_err() {
                assert_eq!(
                    store.nodes.capacity(),
                    cap_before,
                    "Rejected insert MUST NOT have grown outer HashMap capacity"
                );
                hit_err = true;
                break;
            }
            inserted += 1;
        }
        assert!(hit_err, "Expected growth-boundary rejection");
        assert!(
            inserted >= 1,
            "Expected at least initial entries before cap"
        );

        // P0-01 Pass 3 regression: fill map to exact capacity, tighten ceiling below resize peak,
        // replace an EXISTING key via upsert_node/upsert_way/upsert_rel, and assert capacity stays
        // UNCHANGED (proving get_mut() avoids hashbrown 0.17 insert() pre-reservation resize!).
        let full_cap = store.nodes.capacity();
        assert_eq!(
            store.nodes.len(),
            full_cap,
            "Builder should have filled node map to exact capacity ({full_cap}) right before growth rejection"
        );
        store
            .upsert_node(DeltaNodeRecord {
                id: 1,
                deleted: false,
                lat_nano: 525_200_000,
                lon_nano: 134_050_000,
                tags: Vec::new(),
            })
            .expect("Replacing an existing key in a full node map must succeed without resizing");
        assert_eq!(
            store.nodes.capacity(),
            full_cap,
            "Existing-key node replacement MUST NOT grow HashMap capacity"
        );
        assert_eq!(store.nodes.get(&1).unwrap().lat_nano, 525_200_000);

        // Same live full-capacity existing-key replacement check for ways and relations!
        let mut way_store = DeltaStoreBuilder::default();
        way_store.ways.reserve(14);
        let way_cap = way_store.ways.capacity();
        for wid in 1..=(way_cap as u64) {
            way_store
                .upsert_way(DeltaWayRecord {
                    id: wid,
                    deleted: false,
                    refs: Vec::new(),
                    tags: HashMap::new(),
                })
                .unwrap();
        }
        assert_eq!(way_store.ways.len(), way_cap);
        let way_steady =
            estimate_delta_peak_mem_bytes(0, 0, false, way_cap, way_cap, false, 0, 0, false, 0);
        way_store.max_mem_bytes_override = Some(way_steady + 64);
        way_store
            .upsert_way(DeltaWayRecord {
                id: 1,
                deleted: true,
                refs: Vec::new(),
                tags: HashMap::new(),
            })
            .expect("Existing-key way replacement at full capacity must succeed");
        assert_eq!(way_store.ways.capacity(), way_cap);
        assert!(way_store.ways.get(&1).unwrap().deleted);
        assert!(
            way_store
                .upsert_way(DeltaWayRecord {
                    id: (way_cap as u64) + 1,
                    deleted: false,
                    refs: Vec::new(),
                    tags: HashMap::new(),
                })
                .is_err(),
            "New way past full capacity must be rejected before resize"
        );
        assert_eq!(way_store.ways.capacity(), way_cap);

        let mut rel_store = DeltaStoreBuilder::default();
        rel_store.rels.reserve(14);
        let rel_cap = rel_store.rels.capacity();
        for rid in 1..=(rel_cap as u64) {
            rel_store
                .upsert_rel(DeltaRelRecord {
                    id: rid,
                    deleted: false,
                    outer_ids: Vec::new(),
                    tags: HashMap::new(),
                })
                .unwrap();
        }
        assert_eq!(rel_store.rels.len(), rel_cap);
        let rel_steady =
            estimate_delta_peak_mem_bytes(0, 0, false, 0, 0, false, rel_cap, rel_cap, false, 0);
        rel_store.max_mem_bytes_override = Some(rel_steady + 64);
        rel_store
            .upsert_rel(DeltaRelRecord {
                id: 1,
                deleted: true,
                outer_ids: Vec::new(),
                tags: HashMap::new(),
            })
            .expect("Existing-key relation replacement at full capacity must succeed");
        assert_eq!(rel_store.rels.capacity(), rel_cap);
        assert!(rel_store.rels.get(&1).unwrap().deleted);
        assert!(
            rel_store
                .upsert_rel(DeltaRelRecord {
                    id: (rel_cap as u64) + 1,
                    deleted: false,
                    outer_ids: Vec::new(),
                    tags: HashMap::new(),
                })
                .is_err(),
            "New relation past full capacity must be rejected before resize"
        );
        assert_eq!(rel_store.rels.capacity(), rel_cap);
    }
}
