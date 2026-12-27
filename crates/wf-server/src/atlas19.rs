use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use wf_ir::projection::{compute_bbox_projected_grid, parse_tile_id};

pub const DEFAULT_ATLAS_WORLD: &str = "wf_earth19";
pub const ATLAS_WORLD_SCALE: &str = "OneToNineteen";
pub const SKIRT_PAD_SECTORS: i32 = 1;
pub const OCEAN_MARGIN_SECTORS: i32 = 2;

#[derive(Debug, Clone, Serialize)]
pub struct Atlas19CatalogRegion {
    pub part_tag: &'static str,
    pub slug: &'static str,
    pub name: &'static str,
    pub continent: &'static str,
    /// [south, west, north, east]
    pub bbox: [f64; 4],
    /// [lat, lon]
    pub center: [f64; 2],
    /// Recommended Geofabrik PBF extract key from `wf_sources::osm::pbf_extract_catalog()`
    pub pbf_key: &'static str,
    pub country_codes: &'static [&'static str],
    /// Approximate true 1:19 land sector count (never scaled down!)
    pub est_sectors_19: u32,
    /// Approximate full-quality exported `.scs` archive size in MB
    pub est_archive_mb: u32,
    /// Preferred ocean-compressed sector anchor (X east+, Z south+)
    pub preferred_sector_x: i32,
    pub preferred_sector_z: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Atlas19PartRecord {
    pub part_tag: String,
    pub project_id: String,
    pub slug: String,
    pub label: String,
    pub continent: String,
    pub catalog_slug: Option<String>,
    /// Durable v0.15 legacy split-slug provenance (e.g. `na_canada_east_gl`, `na_us_west`) so
    /// repeat implicit re-exports of migrated projects keep their union-bbox validation (Pass-5 P2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_catalog_slug: Option<String>,
    pub game_target: String,
    pub archive_name: String,
    pub archive_path: String,
    pub archive_sha256: String,
    pub archive_bytes: u64,
    pub package_version: String,
    pub sector_offset_x: i32,
    pub sector_offset_z: i32,
    /// Inclusive local tile grid bounds `[min_tx, max_tx, min_ty, max_ty]`
    pub local_tile_bounds: [i32; 4],
    /// Inclusive shifted padded sector box `[min_sx, max_sx, min_sz, max_sz]` (includes ±1 skirt)
    pub padded_sector_box: [i32; 4],
    /// Actual emitted `[sx, sz]` sectors reported by `exporter-scs`
    pub emitted_sectors: Vec<[i32; 2]>,
    pub gateway_ferry_token: String,
    pub gateway_ferry_name: String,
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub bounds_min_x: f32,
    pub bounds_max_x: f32,
    pub bounds_min_z: f32,
    pub bounds_max_z: f32,
    pub spawn_position: [f32; 3],
    pub spawn_rotation: [f32; 4],
    pub road_count: u32,
    pub building_count: u32,
    pub enabled: bool,
    pub updated_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Atlas19CoreRecord {
    pub game_target: String,
    pub archive_name: String,
    pub archive_path: String,
    pub archive_sha256: String,
    pub archive_bytes: u64,
    pub package_version: String,
    pub part_count: usize,
    pub ferry_connection_count: usize,
    pub included_part_tags: Vec<String>,
    #[serde(default)]
    pub input_fingerprint: String,
    pub updated_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Atlas19Registry {
    pub version: String,
    pub atlas_world: String,
    pub scale: String,
    pub parts: Vec<Atlas19PartRecord>,
    #[serde(default)]
    pub cores: HashMap<String, Atlas19CoreRecord>,
}

impl Default for Atlas19Registry {
    fn default() -> Self {
        Self {
            version: "0.17.0".to_string(),
            atlas_world: DEFAULT_ATLAS_WORLD.to_string(),
            scale: ATLAS_WORLD_SCALE.to_string(),
            parts: Vec::new(),
            cores: HashMap::new(),
        }
    }
}

/// 36 curated Full-1:19 Earth Regional Packs covering all 6 inhabited continents (including Alaska,
/// Hawaii & Greenland) at 100% native 1:19 scale with zero landmass shrinking, zero quality reduction,
/// and every single pack strictly covering 100% of its projected Web Mercator/TM bounding box within
/// the 4,096-sector ceiling (`compute_full_rect_sectors_19 <= 4096`).
pub const ATLAS19_CURATED_REGIONS: &[Atlas19CatalogRegion] = &[
    // ── Europe (8 full-1:19 regional packs) ────────────────────────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "01",
        slug: "eu_central",
        name: "Central Europe & Alps",
        continent: "Europe",
        bbox: [45.8, 5.8, 55.1, 24.2],
        center: [50.45, 15.0],
        pbf_key: "EUROPE",
        country_codes: &["DE", "AT", "CH", "LI", "CZ", "PL", "SK"],
        est_sectors_19: 168,
        est_archive_mb: 840,
        preferred_sector_x: 0,
        preferred_sector_z: -10,
    },
    Atlas19CatalogRegion {
        part_tag: "02",
        slug: "eu_west",
        name: "Western Europe & British Isles",
        continent: "Europe",
        bbox: [41.3, -10.6, 60.9, 9.6],
        center: [51.1, -0.5],
        pbf_key: "EUROPE",
        country_codes: &["GB", "IE", "FR", "BE", "NL", "LU"],
        est_sectors_19: 210,
        est_archive_mb: 1050,
        preferred_sector_x: -26,
        preferred_sector_z: -12,
    },
    Atlas19CatalogRegion {
        part_tag: "03",
        slug: "eu_iberia",
        name: "Iberian Peninsula",
        continent: "Europe",
        bbox: [36.0, -9.6, 43.8, 3.4],
        center: [39.9, -3.1],
        pbf_key: "EUROPE",
        country_codes: &["ES", "PT", "AD"],
        est_sectors_19: 112,
        est_archive_mb: 520,
        preferred_sector_x: -24,
        preferred_sector_z: 18,
    },
    Atlas19CatalogRegion {
        part_tag: "04",
        slug: "eu_italy_adriatic",
        name: "Italy & Adriatic Coast",
        continent: "Europe",
        bbox: [35.8, 6.6, 47.1, 19.5],
        center: [41.45, 13.05],
        pbf_key: "EUROPE",
        country_codes: &["IT", "SI", "HR", "MT", "MC"],
        est_sectors_19: 96,
        est_archive_mb: 490,
        preferred_sector_x: 0,
        preferred_sector_z: 16,
    },
    Atlas19CatalogRegion {
        part_tag: "05",
        slug: "eu_nordics",
        name: "Nordics & Iceland",
        continent: "Europe",
        bbox: [54.5, -24.5, 71.2, 31.6],
        center: [62.85, 14.0],
        pbf_key: "EUROPE",
        country_codes: &["NO", "SE", "FI", "DK", "IS"],
        est_sectors_19: 260,
        est_archive_mb: 980,
        preferred_sector_x: 0,
        preferred_sector_z: -42,
    },
    Atlas19CatalogRegion {
        part_tag: "06",
        slug: "eu_balkans_greece",
        name: "Balkans, Danube & Greece",
        continent: "Europe",
        bbox: [34.8, 16.0, 48.6, 34.6],
        center: [41.7, 23.0],
        pbf_key: "EUROPE",
        country_codes: &["HU", "RO", "BG", "RS", "GR", "CY"],
        est_sectors_19: 148,
        est_archive_mb: 640,
        preferred_sector_x: 24,
        preferred_sector_z: 16,
    },
    Atlas19CatalogRegion {
        part_tag: "07",
        slug: "eu_east_baltics",
        name: "Eastern Europe & Baltics",
        continent: "Europe",
        bbox: [44.3, 20.9, 59.7, 40.3],
        center: [52.0, 30.6],
        pbf_key: "EUROPE",
        country_codes: &["UA", "LT", "LV", "EE"],
        est_sectors_19: 175,
        est_archive_mb: 720,
        preferred_sector_x: 26,
        preferred_sector_z: -12,
    },
    Atlas19CatalogRegion {
        part_tag: "08",
        slug: "eu_russia_west",
        name: "European Russia",
        continent: "Europe",
        bbox: [43.5, 28.0, 69.9, 60.0],
        center: [56.7, 44.0],
        pbf_key: "RU",
        country_codes: &["RU"],
        est_sectors_19: 520,
        est_archive_mb: 1650,
        preferred_sector_x: 52,
        preferred_sector_z: -24,
    },
    // ── Asia (10 full-1:19 regional packs) ─────────────────────────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "09",
        slug: "as_turkey_middle_east",
        name: "Turkey, Levant & Arabian Peninsula",
        continent: "Asia",
        bbox: [12.5, 26.0, 42.1, 60.0],
        center: [27.3, 43.0],
        pbf_key: "ASIA",
        country_codes: &["TR", "IL"],
        est_sectors_19: 480,
        est_archive_mb: 1420,
        preferred_sector_x: 54,
        preferred_sector_z: 24,
    },
    Atlas19CatalogRegion {
        part_tag: "0a",
        slug: "as_central_steppe",
        name: "Central Asia & Steppe",
        continent: "Asia",
        bbox: [35.1, 46.5, 55.4, 87.3],
        center: [45.25, 66.9],
        pbf_key: "ASIA",
        country_codes: &["KZ"],
        est_sectors_19: 460,
        est_archive_mb: 1180,
        preferred_sector_x: 92,
        preferred_sector_z: -12,
    },
    Atlas19CatalogRegion {
        part_tag: "0b",
        slug: "as_siberia_west",
        name: "Western & Central Siberia",
        continent: "Asia",
        bbox: [50.0, 60.0, 73.5, 120.0],
        center: [61.75, 90.0],
        pbf_key: "RU",
        country_codes: &["RU"],
        est_sectors_19: 640,
        est_archive_mb: 1250,
        preferred_sector_x: 98,
        preferred_sector_z: -56,
    },
    Atlas19CatalogRegion {
        part_tag: "0c",
        slug: "as_siberia_far_east",
        name: "Russian Far East & Kamchatka",
        continent: "Asia",
        bbox: [42.3, 120.0, 71.5, 179.5],
        center: [56.9, 149.75],
        pbf_key: "RU",
        country_codes: &["RU"],
        est_sectors_19: 580,
        est_archive_mb: 1120,
        preferred_sector_x: 156,
        preferred_sector_z: -56,
    },
    Atlas19CatalogRegion {
        part_tag: "0d",
        slug: "as_india_south",
        name: "India & South Asia",
        continent: "Asia",
        bbox: [5.9, 60.9, 35.6, 97.4],
        center: [20.75, 79.15],
        pbf_key: "ASIA",
        country_codes: &["IN"],
        est_sectors_19: 540,
        est_archive_mb: 1850,
        preferred_sector_x: 98,
        preferred_sector_z: 34,
    },
    Atlas19CatalogRegion {
        part_tag: "0e",
        slug: "as_china_west",
        name: "Western China & Mongolia",
        continent: "Asia",
        bbox: [21.1, 73.5, 52.1, 108.0],
        center: [36.6, 90.75],
        pbf_key: "ASIA",
        country_codes: &["CN"],
        est_sectors_19: 620,
        est_archive_mb: 1580,
        preferred_sector_x: 146,
        preferred_sector_z: -8,
    },
    Atlas19CatalogRegion {
        part_tag: "0f",
        slug: "as_china_east",
        name: "Eastern China, Hong Kong & Taiwan",
        continent: "Asia",
        bbox: [18.2, 108.0, 53.6, 134.8],
        center: [35.9, 121.4],
        pbf_key: "ASIA",
        country_codes: &["CN", "TW"],
        est_sectors_19: 510,
        est_archive_mb: 2100,
        preferred_sector_x: 192,
        preferred_sector_z: -6,
    },
    Atlas19CatalogRegion {
        part_tag: "0g",
        slug: "as_korea_japan",
        name: "Japan & Korean Peninsula",
        continent: "Asia",
        bbox: [30.2, 124.2, 45.6, 145.9],
        center: [37.9, 135.05],
        pbf_key: "ASIA",
        country_codes: &["JP", "KR", "KP"],
        est_sectors_19: 145,
        est_archive_mb: 980,
        preferred_sector_x: 230,
        preferred_sector_z: -14,
    },
    Atlas19CatalogRegion {
        part_tag: "0h",
        slug: "as_se_mainland",
        name: "Mainland Southeast Asia & Singapore",
        continent: "Asia",
        bbox: [1.1, 92.2, 28.5, 109.5],
        center: [14.8, 100.85],
        pbf_key: "ASIA",
        country_codes: &["SG", "MY", "TH", "VN"],
        est_sectors_19: 260,
        est_archive_mb: 1140,
        preferred_sector_x: 150,
        preferred_sector_z: 42,
    },
    Atlas19CatalogRegion {
        part_tag: "0i",
        slug: "as_maritime_se",
        name: "Indonesia & Philippines Archipelago",
        continent: "Asia",
        bbox: [-11.0, 95.0, 21.1, 141.0],
        center: [5.05, 118.0],
        pbf_key: "ASIA",
        country_codes: &["ID", "PH"],
        est_sectors_19: 340,
        est_archive_mb: 1320,
        preferred_sector_x: 194,
        preferred_sector_z: 52,
    },
    // ── Africa (4 full-1:19 regional packs) ────────────────────────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "0j",
        slug: "af_north",
        name: "North Africa & Maghreb",
        continent: "Africa",
        bbox: [18.9, -17.1, 37.5, 36.9],
        center: [28.2, 9.9],
        pbf_key: "AFRICA",
        country_codes: &["MA", "EG"],
        est_sectors_19: 590,
        est_archive_mb: 1280,
        preferred_sector_x: -10,
        preferred_sector_z: 48,
    },
    Atlas19CatalogRegion {
        part_tag: "0k",
        slug: "af_west",
        name: "West & Central Africa",
        continent: "Africa",
        bbox: [-9.0, -17.6, 20.0, 31.3],
        center: [5.5, 6.85],
        pbf_key: "AFRICA",
        country_codes: &["NG"],
        est_sectors_19: 620,
        est_archive_mb: 1360,
        preferred_sector_x: -14,
        preferred_sector_z: 86,
    },
    Atlas19CatalogRegion {
        part_tag: "0l",
        slug: "af_east",
        name: "East Africa & Madagascar",
        continent: "Africa",
        bbox: [-25.6, 28.8, 18.0, 51.4],
        center: [-3.8, 40.1],
        pbf_key: "AFRICA",
        country_codes: &["KE"],
        est_sectors_19: 490,
        est_archive_mb: 1120,
        preferred_sector_x: 42,
        preferred_sector_z: 86,
    },
    Atlas19CatalogRegion {
        part_tag: "0m",
        slug: "af_south",
        name: "Southern Africa",
        continent: "Africa",
        bbox: [-34.9, 11.7, -8.2, 40.9],
        center: [-21.55, 26.3],
        pbf_key: "AFRICA",
        country_codes: &["ZA"],
        est_sectors_19: 420,
        est_archive_mb: 1080,
        preferred_sector_x: 10,
        preferred_sector_z: 130,
    },
    // ── North & Central America (9 full-1:19 regional packs) ───────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "0n",
        slug: "na_us_west",
        name: "Western United States",
        continent: "North America",
        bbox: [31.3, -125.0, 49.1, -102.0],
        center: [40.2, -113.5],
        pbf_key: "US",
        country_codes: &["US"],
        est_sectors_19: 520,
        est_archive_mb: 1680,
        preferred_sector_x: -146,
        preferred_sector_z: -16,
    },
    Atlas19CatalogRegion {
        part_tag: "0y",
        slug: "na_alaska",
        name: "Alaska & Yukon Coast",
        continent: "North America",
        bbox: [51.2, -171.8, 71.4, -129.9],
        center: [61.3, -150.85],
        pbf_key: "US",
        country_codes: &["US"],
        est_sectors_19: 340,
        est_archive_mb: 980,
        preferred_sector_x: -188,
        preferred_sector_z: -48,
    },
    Atlas19CatalogRegion {
        part_tag: "0z",
        slug: "na_hawaii",
        name: "Hawaii Islands",
        continent: "North America",
        bbox: [18.9, -160.5, 22.3, -154.7],
        center: [20.6, -157.6],
        pbf_key: "US",
        country_codes: &["US"],
        est_sectors_19: 40,
        est_archive_mb: 240,
        preferred_sector_x: -188,
        preferred_sector_z: 16,
    },
    Atlas19CatalogRegion {
        part_tag: "0o",
        slug: "na_us_central",
        name: "Central United States",
        continent: "North America",
        bbox: [25.8, -104.0, 49.4, -84.0],
        center: [37.6, -94.0],
        pbf_key: "US",
        country_codes: &["US"],
        est_sectors_19: 390,
        est_archive_mb: 1480,
        preferred_sector_x: -102,
        preferred_sector_z: -4,
    },
    Atlas19CatalogRegion {
        part_tag: "0p",
        slug: "na_us_east",
        name: "Eastern United States",
        continent: "North America",
        bbox: [24.5, -84.0, 47.5, -66.9],
        center: [36.0, -75.45],
        pbf_key: "US",
        country_codes: &["US"],
        est_sectors_19: 310,
        est_archive_mb: 1620,
        preferred_sector_x: -68,
        preferred_sector_z: -4,
    },
    Atlas19CatalogRegion {
        part_tag: "0q",
        slug: "na_canada_west",
        name: "Western & Northern Canada",
        continent: "North America",
        bbox: [48.3, -141.0, 74.5, -85.0],
        center: [61.4, -113.0],
        pbf_key: "CA",
        country_codes: &["CA"],
        est_sectors_19: 560,
        est_archive_mb: 1240,
        preferred_sector_x: -136,
        preferred_sector_z: -74,
    },
    Atlas19CatalogRegion {
        part_tag: "0r",
        slug: "na_canada_east",
        name: "Eastern Canada & Maritimes",
        continent: "North America",
        bbox: [41.7, -95.0, 63.0, -52.0],
        center: [52.35, -73.5],
        pbf_key: "CA",
        country_codes: &["CA"],
        est_sectors_19: 420,
        est_archive_mb: 1120,
        preferred_sector_x: -72,
        preferred_sector_z: -56,
    },
    Atlas19CatalogRegion {
        part_tag: "00",
        slug: "na_greenland",
        name: "Greenland & High Arctic",
        continent: "North America",
        bbox: [59.5, -86.0, 83.6, -12.2],
        center: [71.55, -49.1],
        pbf_key: "NORTH_AMERICA",
        country_codes: &["GL", "CA"],
        est_sectors_19: 480,
        est_archive_mb: 880,
        preferred_sector_x: -72,
        preferred_sector_z: -116,
    },
    Atlas19CatalogRegion {
        part_tag: "0s",
        slug: "na_mexico_central",
        name: "Mexico, Central America & Caribbean",
        continent: "North America",
        bbox: [7.2, -118.4, 32.7, -59.4],
        center: [19.95, -88.9],
        pbf_key: "NORTH_AMERICA",
        country_codes: &["MX"],
        est_sectors_19: 380,
        est_archive_mb: 1240,
        preferred_sector_x: -104,
        preferred_sector_z: 36,
    },
    // ── South America (3 full-1:19 regional packs) ─────────────────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "0t",
        slug: "sa_andes_north",
        name: "Northern Andes (Colombia, Peru & Bolivia)",
        continent: "South America",
        bbox: [-22.9, -81.4, 12.6, -57.5],
        center: [-5.15, -69.45],
        pbf_key: "SOUTH_AMERICA",
        country_codes: &["CO", "PE"],
        est_sectors_19: 520,
        est_archive_mb: 1340,
        preferred_sector_x: -102,
        preferred_sector_z: 84,
    },
    Atlas19CatalogRegion {
        part_tag: "0u",
        slug: "sa_brazil",
        name: "Brazil & Guianas",
        continent: "South America",
        bbox: [-33.8, -74.0, 5.3, -34.8],
        center: [-14.25, -54.4],
        pbf_key: "SOUTH_AMERICA",
        country_codes: &["BR"],
        est_sectors_19: 680,
        est_archive_mb: 1890,
        preferred_sector_x: -60,
        preferred_sector_z: 92,
    },
    Atlas19CatalogRegion {
        part_tag: "0v",
        slug: "sa_southern_cone",
        name: "Argentina, Chile & Uruguay",
        continent: "South America",
        bbox: [-55.9, -75.7, -17.5, -53.1],
        center: [-36.7, -64.4],
        pbf_key: "SOUTH_AMERICA",
        country_codes: &["AR", "CL"],
        est_sectors_19: 460,
        est_archive_mb: 1260,
        preferred_sector_x: -88,
        preferred_sector_z: 142,
    },
    // ── Oceania (2 full-1:19 regional packs) ───────────────────────────────────────────────────
    Atlas19CatalogRegion {
        part_tag: "0w",
        slug: "oc_australia",
        name: "Australia & Tasmania",
        continent: "Oceania",
        bbox: [-43.7, 112.9, -9.2, 154.0],
        center: [-26.45, 133.45],
        pbf_key: "AU",
        country_codes: &["AU"],
        est_sectors_19: 640,
        est_archive_mb: 1540,
        preferred_sector_x: 184,
        preferred_sector_z: 102,
    },
    Atlas19CatalogRegion {
        part_tag: "0x",
        slug: "oc_new_zealand",
        name: "New Zealand & South Pacific",
        continent: "Oceania",
        bbox: [-47.3, 166.4, -16.0, 179.9],
        center: [-31.65, 173.15],
        pbf_key: "OCEANIA",
        country_codes: &["NZ"],
        est_sectors_19: 110,
        est_archive_mb: 460,
        preferred_sector_x: 236,
        preferred_sector_z: 118,
    },
];

/// Exact projection-aware rectangular 1:19 sector count sharing `compute_bbox_projected_grid`
/// with `build_project` (`api.rs`). Guaranteed `<= 4096` AND 100% projected geographic coverage
/// for every curated pack in `ATLAS19_CURATED_REGIONS` (P1-01).
pub fn compute_full_rect_sectors_19(bbox: [f64; 4]) -> u32 {
    let (cols, rows, _) = compute_bbox_projected_grid(bbox, 19.0);
    (cols.saturating_mul(rows)) as u32
}

pub type LegacySlugMigration = ([f64; 4], &'static str);

/// Resolves a curated 1:19 Atlas region by slug, part tag, OR v0.15 legacy split/narrowed slug
/// (`na_canada_east_gl` -> `na_canada_east` / `na_greenland`; `na_alaska_hawaii` -> `na_alaska` /
/// `na_hawaii`; and — ONLY when `allow_historical_bounds == true` for already-registered legacy
/// records — historical v0.15 `na_us_west` `0n` `[18.9, -171.8, 71.4, -102.0]`,
/// `as_siberia_far_east` `0c` `[42.3, 115.0, 71.5, 179.5]`, and `af_west` `0k`
/// `[-13.5, -17.6, 25.0, 31.3]`), returning `(region, Option<(legacy_bbox, migration_advisory)>)`
/// (Pass-6 P2-01 & P2-02).
pub fn resolve_curated_region_for_origin(
    slug_or_tag: &str,
    origin_lat: Option<f64>,
    origin_lon: Option<f64>,
    allow_historical_bounds: bool,
) -> Option<(&'static Atlas19CatalogRegion, Option<LegacySlugMigration>)> {
    let needle = slug_or_tag.trim().to_ascii_lowercase();
    let in_bbox_tol = |lat: f64, lon: f64, [s, w, n, e]: [f64; 4]| -> bool {
        lat >= s - 1.0 && lat <= n + 1.0 && lon >= w - 1.0 && lon <= e + 1.0
    };
    if allow_historical_bounds && let (Some(lat), Some(lon)) = (origin_lat, origin_lon) {
        // Historical v0.15 `na_us_west` (`0n`, HEAD 2a2bc73 bbox `[18.9, -171.8, 71.4, -102.0]`)
        if matches!(needle.as_str(), "na_us_west" | "0n") {
            let modern_bb = [31.3, -125.0, 49.1, -102.0];
            let v015_bb = [18.9, -171.8, 71.4, -102.0];
            if !in_bbox_tol(lat, lon, modern_bb) && in_bbox_tol(lat, lon, v015_bb) {
                let target_slug = if lat >= 50.0 {
                    "na_alaska"
                } else if lat <= 30.0 && lon <= -150.0 {
                    "na_hawaii"
                } else {
                    "na_us_west"
                };
                return ATLAS19_CURATED_REGIONS
                    .iter()
                    .find(|r| r.slug == target_slug)
                    .map(|r| {
                        (
                            r,
                            Some((
                                v015_bb,
                                "Migrated v0.15 'na_us_west' (0n) origin: Alaska (p0y / na_alaska) and Hawaii (p0z / na_hawaii) are now dedicated full-1:19 packs.",
                            )),
                        )
                    });
            }
        }
        // Historical v0.15 `as_siberia_far_east` (`0c`, HEAD 2a2bc73 bbox `[42.3, 115.0, 71.5, 179.5]`)
        if matches!(needle.as_str(), "as_siberia_far_east" | "0c") {
            let modern_bb = [42.3, 120.0, 71.5, 179.5];
            let v015_bb = [42.3, 115.0, 71.5, 179.5];
            if !in_bbox_tol(lat, lon, modern_bb) && in_bbox_tol(lat, lon, v015_bb) {
                return ATLAS19_CURATED_REGIONS
                    .iter()
                    .find(|r| r.slug == "as_siberia_far_east")
                    .map(|r| {
                        (
                            r,
                            Some((
                                v015_bb,
                                "Preserved v0.15 'as_siberia_far_east' historical western boundary (115.0°E).",
                            )),
                        )
                    });
            }
        }
        // Historical v0.15 `af_west` (`0k`, HEAD 2a2bc73 bbox `[-13.5, -17.6, 25.0, 31.3]`)
        if matches!(needle.as_str(), "af_west" | "0k") {
            let modern_bb = [-9.0, -17.6, 20.0, 31.3];
            let v015_bb = [-13.5, -17.6, 25.0, 31.3];
            if !in_bbox_tol(lat, lon, modern_bb) && in_bbox_tol(lat, lon, v015_bb) {
                return ATLAS19_CURATED_REGIONS
                    .iter()
                    .find(|r| r.slug == "af_west")
                    .map(|r| {
                        (
                            r,
                            Some((
                                v015_bb,
                                "Preserved v0.15 'af_west' historical bounds (-13.5°S..25.0°N).",
                            )),
                        )
                    });
            }
        }
    }
    if let Some(exact) = ATLAS19_CURATED_REGIONS
        .iter()
        .find(|r| r.slug == needle || r.part_tag == needle)
    {
        return Some((exact, None));
    }
    match needle.as_str() {
        "na_canada_east_gl" => {
            // Only map to `na_greenland` when origin actually lies in Greenland's longitude span
            // (`lon >= -86` north of 63°N, or east of Eastern Canada `-52°W`); Canadian Arctic
            // projects like `(65, -90)` stay mapped to `na_canada_east` (`0r`) (Pass-4 P2-06)!
            // Pass-7 P2-01: Return historical union bounds ONLY when `allow_historical_bounds`
            // authorizes established legacy provenance; fresh explicit alias requests validate
            // strictly against the resolved modern region's bbox!
            let target_slug = if (origin_lat.is_some_and(|lat| lat > 63.0)
                && origin_lon.is_some_and(|lon| lon >= -86.0))
                || origin_lon.is_some_and(|lon| lon > -52.0)
            {
                "na_greenland"
            } else {
                "na_canada_east"
            };
            let leg = if allow_historical_bounds {
                Some((
                    [41.7, -95.0, 83.6, -12.2],
                    "Migrated v0.15 slug 'na_canada_east_gl': Greenland & High Arctic is now a dedicated full-1:19 pack (p00 / na_greenland).",
                ))
            } else {
                None
            };
            ATLAS19_CURATED_REGIONS
                .iter()
                .find(|r| r.slug == target_slug)
                .map(|r| (r, leg))
        }
        "na_alaska_hawaii" => {
            let target_slug = if origin_lat.is_some_and(|lat| lat < 35.0) {
                "na_hawaii"
            } else {
                "na_alaska"
            };
            let leg = if allow_historical_bounds {
                Some((
                    [18.9, -171.8, 71.4, -129.9],
                    "Migrated v0.15 slug 'na_alaska_hawaii': Hawaiian Islands is now a dedicated full-1:19 pack (p0z / na_hawaii).",
                ))
            } else {
                None
            };
            ATLAS19_CURATED_REGIONS
                .iter()
                .find(|r| r.slug == target_slug)
                .map(|r| (r, leg))
        }
        _ => None,
    }
}

/// Resolves an already-registered `Atlas19PartRecord` to its single logical curated catalog region
/// (applying historical v0.15 split/narrowed bounds using its persisted slug and origin).
pub fn resolve_registered_part_region(
    part: &Atlas19PartRecord,
) -> Option<(&'static Atlas19CatalogRegion, Option<LegacySlugMigration>)> {
    part.legacy_catalog_slug
        .as_deref()
        .or(part.catalog_slug.as_deref())
        .and_then(|s| {
            resolve_curated_region_for_origin(s, Some(part.origin_lat), Some(part.origin_lon), true)
        })
        .or_else(|| {
            resolve_curated_region_for_origin(
                &part.part_tag,
                Some(part.origin_lat),
                Some(part.origin_lon),
                true,
            )
        })
}

pub fn find_curated_region(slug_or_tag: &str) -> Option<&'static Atlas19CatalogRegion> {
    resolve_curated_region_for_origin(slug_or_tag, None, None, false).map(|(r, _)| r)
}

pub fn is_valid_part_tag(tag: &str) -> bool {
    tag.len() == 2
        && tag
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
}

/// Validates that a gateway ferry token strictly matches `p<part_tag>_<alnum_underscore>`
/// (owned by `part_tag`, safe for SCS unit tokens and filenames on Windows & Linux).
pub fn is_valid_gateway_ferry_token(token: &str, part_tag: &str) -> bool {
    if !is_valid_part_tag(part_tag) || token.len() < 5 || token.len() > 16 {
        return false;
    }
    let prefix = format!("p{part_tag}_");
    token.starts_with(&prefix)
        && token
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn is_safe_atlas_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 24
        && !slug.starts_with('_')
        && !slug.ends_with('_')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Reconstructs the exact canonical part archive stem `wf_earth19_p<tag>_<slug>` from validated
/// `part_tag` and normalized `slug` (never trusting raw deserialized filenames).
pub fn canonical_part_archive_base(part_tag: &str, slug: &str) -> Option<String> {
    if !is_valid_part_tag(part_tag) || !is_safe_atlas_slug(slug) {
        return None;
    }
    Some(format!("{DEFAULT_ATLAS_WORLD}_p{part_tag}_{slug}"))
}

pub fn canonical_part_archive_name(part_tag: &str, slug: &str, game: &str) -> Option<String> {
    if game != "ets2" && game != "ats" {
        return None;
    }
    let base = canonical_part_archive_base(part_tag, slug)?;
    Some(format!("{base}_{game}.scs"))
}

pub fn canonical_core_archive_base() -> String {
    format!("{DEFAULT_ATLAS_WORLD}_core")
}

pub fn canonical_core_archive_name(game: &str) -> Option<String> {
    if game != "ets2" && game != "ats" {
        return None;
    }
    Some(format!("{DEFAULT_ATLAS_WORLD}_core_{game}.scs"))
}

/// Deterministic SHA-256 fingerprint over the exact active part set that went into Core.
/// Any change to enabled parts, hashes, tags, ferry tokens, offsets, bounds, or spawn alters it.
pub fn compute_core_input_fingerprint(parts: &[&Atlas19PartRecord], game: &str) -> String {
    let mut sorted: Vec<&Atlas19PartRecord> = parts.to_vec();
    sorted.sort_by(|a, b| a.part_tag.cmp(&b.part_tag));
    let mut hasher = Sha256::new();
    hasher.update(DEFAULT_ATLAS_WORLD.as_bytes());
    hasher.update(b"|");
    hasher.update(game.as_bytes());
    for p in sorted {
        hasher.update(b"\n");
        hasher.update(p.part_tag.as_bytes());
        hasher.update(b"|");
        hasher.update(p.slug.as_bytes());
        hasher.update(b"|");
        hasher.update(p.label.as_bytes());
        hasher.update(b"|");
        hasher.update(p.archive_name.as_bytes());
        hasher.update(b"|");
        hasher.update(p.archive_sha256.to_ascii_lowercase().as_bytes());
        hasher.update(b"|");
        hasher.update(p.package_version.as_bytes());
        hasher.update(b"|");
        hasher.update(p.gateway_ferry_token.as_bytes());
        hasher.update(b"|");
        hasher.update(p.gateway_ferry_name.as_bytes());
        hasher.update(b"|");
        hasher.update(p.origin_lat.to_bits().to_le_bytes());
        hasher.update(p.origin_lon.to_bits().to_le_bytes());
        hasher.update(b"|");
        hasher.update(p.sector_offset_x.to_le_bytes());
        hasher.update(p.sector_offset_z.to_le_bytes());
        hasher.update(p.bounds_min_x.to_bits().to_le_bytes());
        hasher.update(p.bounds_max_x.to_bits().to_le_bytes());
        hasher.update(p.bounds_min_z.to_bits().to_le_bytes());
        hasher.update(p.bounds_max_z.to_bits().to_le_bytes());
        for c in p.spawn_position {
            hasher.update(c.to_bits().to_le_bytes());
        }
        for c in p.spawn_rotation {
            hasher.update(c.to_bits().to_le_bytes());
        }
    }
    hex::encode(hasher.finalize())
}

pub fn is_core_fresh_for_parts(
    core: &Atlas19CoreRecord,
    active_parts: &[&Atlas19PartRecord],
    game: &str,
) -> bool {
    if active_parts.is_empty()
        || core.game_target != game
        || core.part_count != active_parts.len()
        || core.input_fingerprint.is_empty()
    {
        return false;
    }
    core.input_fingerprint == compute_core_input_fingerprint(active_parts, game)
}

pub fn normalize_atlas_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "region".to_string()
    } else {
        trimmed
    }
}

pub fn infer_continent_from_lat_lon(lat: f64, lon: f64) -> &'static str {
    if lat < -60.0 {
        "Antarctica"
    } else if lon < -30.0 {
        if lat >= 12.5 {
            "North America"
        } else {
            "South America"
        }
    } else if lon < 60.0 {
        if lat >= 35.0 {
            "Europe"
        } else if lat >= 12.0 && lon >= 34.0 {
            "Asia"
        } else {
            "Africa"
        }
    } else if lat < -10.0 && lon >= 110.0 {
        "Oceania"
    } else {
        "Asia"
    }
}

/// Ocean-compressed preferred `(sector_x, sector_z)` anchor for custom user `1:19` projects
/// so every custom country/city lands naturally near its real-world continent while staying
/// inside ETS2's safe single-precision float zone!
pub fn preferred_anchor_for_lat_lon(lat: f64, lon: f64) -> (i32, i32) {
    // Map longitude (-180..+180) onto compressed X (-150..+240) and latitude (+80..-55) onto Z (-65..+145)
    let sx = ((lon - 10.0) * 1.15).round() as i32;
    let sz = ((45.0 - lat) * 1.45).round() as i32;
    (sx.clamp(-160, 245), sz.clamp(-75, 155))
}

/// Compute local tile bounds `[min_tx, max_tx, min_ty, max_ty]` from compiled `t+XXXX+YYYY` tile IDs.
pub fn compute_local_tile_bounds(tile_ids: &[String]) -> [i32; 4] {
    let mut min_tx = i32::MAX;
    let mut max_tx = i32::MIN;
    let mut min_ty = i32::MAX;
    let mut max_ty = i32::MIN;
    for tid in tile_ids {
        if let Some((tx, ty)) = parse_tile_id(tid) {
            min_tx = min_tx.min(tx);
            max_tx = max_tx.max(tx);
            min_ty = min_ty.min(ty);
            max_ty = max_ty.max(ty);
        }
    }
    if min_tx > max_tx {
        [0, 0, 0, 0]
    } else {
        [min_tx, max_tx, min_ty, max_ty]
    }
}

/// Exact padded ETS2 sector box `[min_sx, max_sx, min_sz, max_sz]` produced when a project with
/// `local_tile_bounds = [min_tx, max_tx, min_ty, max_ty]` is exported with `(offset_x, offset_z)`.
/// Note: in `ScsMapBuilder.cs`, `OffX = tx * 4000`, `OffZ = -ty * 4000`, and `BuildHorizonSkirtPatches`
/// extends `1500m` (`SKIRT_PAD_SECTORS = 1`) beyond the outer tile boundary on all 4 sides.
pub fn compute_padded_sector_box(local_bounds: [i32; 4], offset_x: i32, offset_z: i32) -> [i32; 4] {
    let [min_tx, max_tx, min_ty, max_ty] = local_bounds;
    [
        offset_x + min_tx - SKIRT_PAD_SECTORS,
        offset_x + max_tx + SKIRT_PAD_SECTORS,
        offset_z - max_ty - SKIRT_PAD_SECTORS,
        offset_z - min_ty + SKIRT_PAD_SECTORS,
    ]
}

fn boxes_conflict(a: [i32; 4], b: [i32; 4], margin: i32) -> bool {
    a[0] <= b[1] + margin && a[1] + margin >= b[0] && a[2] <= b[3] + margin && a[3] + margin >= b[2]
}

fn point_conflicts_box(pt: [i32; 2], b: [i32; 4], margin: i32) -> bool {
    pt[0] >= b[0] - margin
        && pt[0] <= b[1] + margin
        && pt[1] >= b[2] - margin
        && pt[1] <= b[3] + margin
}

/// Allocate the next available 2-char base-36 `[0-9a-z]{2}` part tag (`10`..`zz` for custom
/// regions, reserving `01`..`0x` for the 33 curated global regions).
pub fn allocate_next_custom_part_tag(used_tags: &HashSet<String>) -> Option<String> {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    // Start custom tags at `10` (index 36) so `01`..`0z` stay reserved for curated catalog slots
    for &d1 in DIGITS.iter().skip(1) {
        for &d2 in DIGITS {
            let tag = format!("{}{}", d1 as char, d2 as char);
            if !used_tags.contains(&tag) {
                return Some(tag);
            }
        }
    }
    None
}

/// Deterministically finds the closest non-overlapping ocean-compressed `(sector_offset_x, sector_offset_z)`
/// to `(pref_x, pref_z)` guaranteeing zero sector overlaps AND a `>= OCEAN_MARGIN_SECTORS` empty ocean
/// buffer against all other installed parts' padded boxes and emitted sectors.
pub fn allocate_atlas19_slot(
    existing_parts: &[Atlas19PartRecord],
    ignore_part_tag: Option<&str>,
    local_bounds: [i32; 4],
    pref_x: i32,
    pref_z: i32,
) -> (i32, i32, [i32; 4]) {
    let active_others: Vec<&Atlas19PartRecord> = existing_parts
        .iter()
        .filter(|p| ignore_part_tag.is_none_or(|t| !p.part_tag.eq_ignore_ascii_case(t)))
        .collect();

    let fits = |ox: i32, oz: i32| -> Option<[i32; 4]> {
        let cand = compute_padded_sector_box(local_bounds, ox, oz);
        for other in &active_others {
            if boxes_conflict(cand, other.padded_sector_box, OCEAN_MARGIN_SECTORS) {
                return None;
            }
            for &sec in &other.emitted_sectors {
                if point_conflicts_box(sec, cand, OCEAN_MARGIN_SECTORS) {
                    return None;
                }
            }
        }
        Some(cand)
    };

    if let Some(b) = fits(pref_x, pref_z) {
        return (pref_x, pref_z, b);
    }

    // Expanding square-ring spiral search in step increments of 2 sectors (fast & deterministic)
    for radius in (2..=400).step_by(2) {
        // Top & bottom edges of ring
        for dx in (-radius..=radius).step_by(2) {
            for dz in [-radius, radius] {
                if let Some(b) = fits(pref_x + dx, pref_z + dz) {
                    return (pref_x + dx, pref_z + dz, b);
                }
            }
        }
        // Left & right edges of ring
        for dz in ((-radius + 2)..=(radius - 2)).step_by(2) {
            for dx in [-radius, radius] {
                if let Some(b) = fits(pref_x + dx, pref_z + dz) {
                    return (pref_x + dx, pref_z + dz, b);
                }
            }
        }
    }

    // Fallback well beyond the rightmost existing part
    let max_x = active_others
        .iter()
        .map(|p| p.padded_sector_box[1])
        .max()
        .unwrap_or(0);
    let ox = max_x + OCEAN_MARGIN_SECTORS + SKIRT_PAD_SECTORS + 4 - local_bounds[0];
    let b = compute_padded_sector_box(local_bounds, ox, pref_z);
    (ox, pref_z, b)
}

pub fn atlas19_root(workspace_root: &Path) -> PathBuf {
    workspace_root.join("atlas19")
}

pub fn atlas19_registry_path(workspace_root: &Path) -> PathBuf {
    atlas19_root(workspace_root).join("registry.json")
}

fn check_no_reparse_io(path: &Path, expect_dir: bool) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("Refusing to traverse symlink at '{}'", path.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to traverse Windows reparse point at '{}'",
                    path.display()
                ),
            ));
        }
    }
    if expect_dir && !meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Expected directory at '{}'", path.display()),
        ));
    }
    if !expect_dir && !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Expected regular file at '{}'", path.display()),
        ));
    }
    Ok(())
}

pub fn load_registry_checked(workspace_root: &Path) -> std::io::Result<Atlas19Registry> {
    let root = atlas19_root(workspace_root);
    match std::fs::symlink_metadata(&root) {
        Ok(_) => check_no_reparse_io(&root, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Atlas19Registry::default()),
        Err(e) => return Err(e),
    }
    let path = atlas19_registry_path(workspace_root);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => check_no_reparse_io(&path, false)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Atlas19Registry::default()),
        Err(e) => return Err(e),
    }
    // Pass-4 P2-06: Preserve original `part.catalog_slug` provenance on load so implicit re-export
    // sees the legacy slug, validates against the v0.15 union bbox, emits the migration advisory,
    // and transactionally replaces the old tag if migrating (e.g. `0r` -> `00`).
    let text = std::fs::read_to_string(&path)?;
    serde_json::from_str::<Atlas19Registry>(&text).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("Corrupt 1:19 Global Atlas registry: {e}"),
        )
    })
}

pub fn load_registry(workspace_root: &Path) -> Atlas19Registry {
    load_registry_checked(workspace_root).unwrap_or_default()
}

pub fn save_registry_atomic(
    workspace_root: &Path,
    reg: &Atlas19Registry,
) -> std::io::Result<PathBuf> {
    check_no_reparse_io(workspace_root, true)?;
    let root = atlas19_root(workspace_root);
    match std::fs::symlink_metadata(&root) {
        Ok(_) => check_no_reparse_io(&root, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&root)?;
            check_no_reparse_io(&root, true)?;
        }
        Err(e) => return Err(e),
    }
    let dest = atlas19_registry_path(workspace_root);
    if dest.symlink_metadata().is_ok() {
        check_no_reparse_io(&dest, false)?;
    }
    let mut nonce = [0u8; 6];
    let _ = getrandom::fill(&mut nonce);
    let tmp = root.join(format!("registry.{}.tmp", hex::encode(nonce)));
    let json = serde_json::to_string_pretty(reg).map_err(std::io::Error::other)?;
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(json.as_bytes())?;
    }
    if let Err(err) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(dest)
}

/// Estimates true 1:19 tile bounding dimensions `(cols, rows)` from a `[south, west, north, east]` bbox.
pub fn estimate_19_grid_dims(bbox: [f64; 4]) -> (i32, i32) {
    let [s, w, n, e] = bbox;
    let mid_lat = ((s + n) * 0.5).clamp(-80.0, 80.0);
    let km_h = ((n - s).abs() * 111.32).max(1.0);
    let km_w = ((e - w).abs() * 111.32 * mid_lat.to_radians().cos().abs().max(0.15)).max(1.0);
    // 1 ETS2 sector at 1:19 scale = 4000m * 19 = 76 km
    let cols = ((km_w / 76.0).ceil() as i32).max(1);
    let rows = ((km_h / 76.0).ceil() as i32).max(1);
    (cols, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_sources::osm::geofabrik_spec_for_key;

    #[test]
    fn all_36_curated_regions_have_unique_tags_slugs_valid_pbf_keys_and_zero_overlaps() {
        assert_eq!(ATLAS19_CURATED_REGIONS.len(), 36);
        let mut seen_tags = HashSet::new();
        let mut seen_slugs = HashSet::new();
        let mut placed: Vec<Atlas19PartRecord> = Vec::new();

        for reg in ATLAS19_CURATED_REGIONS {
            assert!(is_valid_part_tag(reg.part_tag), "bad tag {}", reg.part_tag);
            assert!(seen_tags.insert(reg.part_tag), "dup tag {}", reg.part_tag);
            assert!(seen_slugs.insert(reg.slug), "dup slug {}", reg.slug);
            assert!(
                geofabrik_spec_for_key(reg.pbf_key).is_some(),
                "invalid pbf_key {} for {}",
                reg.pbf_key,
                reg.slug
            );
            assert!(reg.est_sectors_19 > 0);
            let (cols, rows) = estimate_19_grid_dims(reg.bbox);
            // Cap test simulation footprint to realistic ocean-trimmed region spans
            let sim_cols = cols.min(48);
            let sim_rows = rows.min(40);
            let local_bounds = [0, sim_cols - 1, 0, sim_rows - 1];
            let (ox, oz, padded) = allocate_atlas19_slot(
                &placed,
                None,
                local_bounds,
                reg.preferred_sector_x,
                reg.preferred_sector_z,
            );
            // Verify zero overlap with every previously placed region!
            for prev in &placed {
                assert!(
                    !boxes_conflict(padded, prev.padded_sector_box, OCEAN_MARGIN_SECTORS),
                    "overlap between {} {:?} and {} {:?}",
                    reg.slug,
                    padded,
                    prev.slug,
                    prev.padded_sector_box
                );
            }
            placed.push(Atlas19PartRecord {
                part_tag: reg.part_tag.to_string(),
                project_id: reg.slug.to_string(),
                slug: reg.slug.to_string(),
                label: reg.name.to_string(),
                continent: reg.continent.to_string(),
                catalog_slug: Some(reg.slug.to_string()),
                legacy_catalog_slug: None,
                game_target: "ets2".to_string(),
                archive_name: format!("wf_earth19_p{}_{}_ets2.scs", reg.part_tag, reg.slug),
                archive_path: String::new(),
                archive_sha256: String::new(),
                archive_bytes: 0,
                package_version: String::new(),
                sector_offset_x: ox,
                sector_offset_z: oz,
                local_tile_bounds: local_bounds,
                padded_sector_box: padded,
                emitted_sectors: Vec::new(),
                gateway_ferry_token: format!("p{}_gw", reg.part_tag),
                gateway_ferry_name: format!("{} Port", reg.name),
                origin_lat: reg.center[0],
                origin_lon: reg.center[1],
                bounds_min_x: (padded[0] * 4000) as f32,
                bounds_max_x: ((padded[1] + 1) * 4000) as f32,
                bounds_min_z: (padded[2] * 4000) as f32,
                bounds_max_z: ((padded[3] + 1) * 4000) as f32,
                spawn_position: [(ox * 4000 + 2000) as f32, 10.0, (oz * 4000 + 2000) as f32],
                spawn_rotation: [0.0, 0.0, 0.0, 1.0],
                road_count: 100,
                building_count: 100,
                enabled: true,
                updated_at_unix: 0,
            });
        }

        // Verify entire 36-region Global 1:19 Atlas stays safely inside ETS2 float precision limits
        // AND every single curated pack strictly covers 100% of its projected NE geographic corner
        // (including Alaska, Greenland, US West, and antimeridian-adjacent New Zealand) within <= 4,096 sectors!
        for reg in ATLAS19_CURATED_REGIONS {
            let (cols, rows, proj) = compute_bbox_projected_grid(reg.bbox, 19.0);
            let full_rect = cols * rows;
            assert!(
                full_rect <= 4096,
                "Curated 1:19 pack '{}' ({}) full projected grid ({cols}x{rows}={full_rect}) exceeds 4,096 ceiling!",
                reg.name,
                reg.slug
            );
            let tile_span_m = 4000.0 * 19.0;
            let (end_lat, end_lon) =
                proj.unproject_unwrapped((cols as f64) * tile_span_m, (rows as f64) * tile_span_m);
            let [_s, _w, n, e] = reg.bbox;
            assert!(
                end_lat >= n - 1e-4 && end_lon >= e - 1e-4,
                "Projected grid for '{}' ({cols}x{rows}) stops at ({end_lat:.3}, {end_lon:.3}), missing requested NE ({n:.3}, {e:.3})!",
                reg.slug
            );
        }
        let min_x = placed.iter().map(|p| p.padded_sector_box[0]).min().unwrap();
        let max_x = placed.iter().map(|p| p.padded_sector_box[1]).max().unwrap();
        let min_z = placed.iter().map(|p| p.padded_sector_box[2]).min().unwrap();
        let max_z = placed.iter().map(|p| p.padded_sector_box[3]).max().unwrap();
        assert!(
            min_x.abs().max(max_x.abs()) * 4000 < 1_800_000,
            "X span exceeds safe float envelope: [{min_x}..{max_x}]"
        );
        assert!(
            min_z.abs().max(max_z.abs()) * 4000 < 1_800_000,
            "Z span exceeds safe float envelope: [{min_z}..{max_z}]"
        );
    }

    #[test]
    fn custom_part_tag_allocator_starts_at_10_and_skips_used_tags() {
        let mut used = HashSet::new();
        assert_eq!(allocate_next_custom_part_tag(&used).as_deref(), Some("10"));
        used.insert("10".to_string());
        used.insert("11".to_string());
        assert_eq!(allocate_next_custom_part_tag(&used).as_deref(), Some("12"));
    }

    #[test]
    fn registry_persists_and_reloads_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Atlas19Registry::default();
        reg.parts.push(Atlas19PartRecord {
            part_tag: "10".to_string(),
            project_id: "liechtenstein_test".to_string(),
            slug: "liechtenstein_test".to_string(),
            label: "Liechtenstein".to_string(),
            continent: "Europe".to_string(),
            catalog_slug: None,
            legacy_catalog_slug: None,
            game_target: "ets2".to_string(),
            archive_name: "wf_earth19_p10_liechtenstein_test_ets2.scs".to_string(),
            archive_path: "/tmp/p10.scs".to_string(),
            archive_sha256: "a".repeat(64),
            archive_bytes: 12345,
            package_version: "0.15.0-wf.12345678".to_string(),
            sector_offset_x: 0,
            sector_offset_z: 0,
            local_tile_bounds: [0, 0, 0, 0],
            padded_sector_box: [-1, 1, -1, 1],
            emitted_sectors: vec![[0, 0]],
            gateway_ferry_token: "p10_gw".to_string(),
            gateway_ferry_name: "Vaduz Global Port".to_string(),
            origin_lat: 47.14,
            origin_lon: 9.52,
            bounds_min_x: -4000.0,
            bounds_max_x: 8000.0,
            bounds_min_z: -4000.0,
            bounds_max_z: 8000.0,
            spawn_position: [2000.0, 15.0, 2000.0],
            spawn_rotation: [0.0, 0.0, 0.0, 1.0],
            road_count: 50,
            building_count: 200,
            enabled: true,
            updated_at_unix: 100,
        });
        save_registry_atomic(dir.path(), &reg).unwrap();
        let reloaded = load_registry(dir.path());
        assert_eq!(reloaded.parts.len(), 1);
        assert_eq!(reloaded.parts[0].part_tag, "10");
        assert_eq!(reloaded.parts[0].gateway_ferry_token, "p10_gw");

        // NEW-P0-01 & P3-P2-01: Gateway token validation enforces exact p<tag>_<alnum+> ownership (len >= 5)
        assert!(is_valid_gateway_ferry_token("p10_gw", "10"));
        assert!(!is_valid_gateway_ferry_token("p10_", "10"));
        assert!(!is_valid_gateway_ferry_token("p11_gw", "10"));
        assert!(!is_valid_gateway_ferry_token("../evil", "10"));
        assert!(!is_valid_gateway_ferry_token("p10_a/b", "10"));
        assert!(!is_valid_gateway_ferry_token("", "10"));

        // NEW-P1-04: Changing ONLY origin_lat/origin_lon alters compute_core_input_fingerprint!
        let fp1 = compute_core_input_fingerprint(&[&reloaded.parts[0]], "ets2");
        let mut shifted_origin = reloaded.parts[0].clone();
        shifted_origin.origin_lat += 2.5;
        let fp2 = compute_core_input_fingerprint(&[&shifted_origin], "ets2");
        assert_ne!(
            fp1, fp2,
            "Origin coordinate change must invalidate Core input fingerprint"
        );
    }
}
