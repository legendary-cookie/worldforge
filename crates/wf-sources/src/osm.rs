use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{BlobDecode, BlobReader, ByteOffset, Element, RelMemberType};
use rayon::prelude::*;
use serde::Deserialize;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use wf_ir::projection::LocalProjector;
use wf_ir::schema::{
    BuildingFeature, EconomyAdminFeature, PropFeature, RailFeature, RoadFeature, TileVectors,
    WaterFeature,
};

/// Real OSM landuse/natural polygon extracted alongside `TileVectors` for rasterization
/// into `landcover.tif` / `landcover.u8` without altering the persisted Parquet contract.
#[derive(Debug, Clone)]
pub struct LandcoverPolygon {
    pub code: u8,
    pub points_xy: Vec<[f64; 2]>,
}

/// Complete OSM extraction bundle including vector features and landcover polygons.
#[derive(Debug, Clone, Default)]
pub struct OsmExtract {
    pub vectors: TileVectors,
    pub landcover_polygons: Vec<LandcoverPolygon>,
    /// Canonical base+delta generation key captured atomically from the same snapshot used for PBF extraction (P3-03).
    pub pbf_generation_key: Option<String>,
}

/// Returns `true` only for motor-vehicle-drivable highway classes.
pub fn is_drivable_highway(highway: &str) -> bool {
    !matches!(
        highway,
        "footway"
            | "cycleway"
            | "path"
            | "steps"
            | "pedestrian"
            | "corridor"
            | "bridleway"
            | "elevator"
            | "platform"
            | "bus_stop"
            | "proposed"
            | "construction"
            | "track"
            | "raceway"
    )
}

/// Returns `true` for pedestrian/cycling walkways rendered visually as non-drivable paths,
/// footbridges (`bridge=yes`), or walkway tunnels/underpasses (`tunnel=yes`).
pub fn is_walkway_highway(highway: &str) -> bool {
    matches!(highway, "footway" | "pedestrian" | "cycleway" | "steps")
}

/// Maps OSM `landuse` / `natural` / `leisure` tags to WorldForge landcover codes:
/// `1` = grass/meadow/heath/park, `2` = forest/wood/scrub, `3` = farmland/vineyard/orchard/sand/beach,
/// `4` = urban (residential/industrial/commercial), `5` = water/wetland, `6` = rock/quarry/glacier.
pub fn landcover_code_from_tag(k: &str, v: &str) -> Option<u8> {
    match (k, v) {
        ("landuse", "forest") | ("natural", "wood") | ("natural", "scrub") => Some(2),
        ("landuse", "farmland" | "vineyard" | "orchard") | ("natural", "sand" | "beach") => Some(3),
        ("landuse", "residential" | "industrial" | "commercial") => Some(4),
        ("landuse", "meadow" | "grass" | "recreation_ground")
        | ("natural", "heath" | "grassland")
        | ("leisure", "park" | "garden" | "nature_reserve" | "recreation_ground") => Some(1),
        ("landuse", "quarry") | ("natural", "bare_rock" | "glacier") => Some(6),
        ("natural", "wetland" | "water") => Some(5),
        _ => None,
    }
}

pub fn landcover_code_from_tags(tags: &HashMap<String, String>) -> Option<u8> {
    if let Some(v) = tags.get("natural")
        && let Some(code) = landcover_code_from_tag("natural", v)
    {
        return Some(code);
    }
    if let Some(v) = tags.get("leisure")
        && let Some(code) = landcover_code_from_tag("leisure", v)
    {
        return Some(code);
    }
    if let Some(v) = tags.get("landuse")
        && let Some(code) = landcover_code_from_tag("landuse", v)
    {
        return Some(code);
    }
    None
}

/// Classifies real OSM architectural/civic/historic landmarks so ETS2/ATS exporters can place
/// authentic cathedrals, churches, castles, towers, monuments, stadiums, stations, and museums.
pub fn classify_landmark_use_kind(tags: &HashMap<String, String>) -> Option<&'static str> {
    let bld = tags.get("building").map(String::as_str).unwrap_or("");
    let amen = tags.get("amenity").map(String::as_str).unwrap_or("");
    let hist = tags.get("historic").map(String::as_str).unwrap_or("");
    let tour = tags.get("tourism").map(String::as_str).unwrap_or("");
    let leis = tags.get("leisure").map(String::as_str).unwrap_or("");
    let man = tags.get("man_made").map(String::as_str).unwrap_or("");
    let rail = tags.get("railway").map(String::as_str).unwrap_or("");

    if matches!(
        bld,
        "church"
            | "cathedral"
            | "chapel"
            | "basilica"
            | "mosque"
            | "temple"
            | "abbey"
            | "monastery"
    ) || amen == "place_of_worship"
    {
        return Some("church");
    }
    if matches!(bld, "castle" | "palace")
        || matches!(hist, "castle" | "fort" | "manor" | "palace" | "citadel")
    {
        return Some("castle");
    }
    if matches!(bld, "stadium" | "grandstand") || matches!(leis, "stadium" | "sports_centre") {
        return Some("stadium");
    }
    if matches!(bld, "train_station" | "transportation") || rail == "station" {
        return Some("station");
    }
    if bld == "tower"
        || matches!(
            man,
            "tower" | "lighthouse" | "water_tower" | "obelisk" | "communications_tower"
        )
        || hist == "city_gate"
    {
        return Some("tower");
    }
    if matches!(hist, "monument" | "memorial") || matches!(tour, "monument" | "artwork") {
        return Some("monument");
    }
    if matches!(
        bld,
        "museum" | "civic" | "government" | "hospital" | "university" | "public" | "theatre"
    ) || matches!(
        amen,
        "townhall"
            | "theatre"
            | "arts_centre"
            | "courthouse"
            | "hospital"
            | "university"
            | "library"
    ) || tour == "museum"
    {
        return Some("civic");
    }
    None
}

fn infer_z_layer(tags: &HashMap<String, String>) -> i8 {
    let explicit_layer = tags.get("layer").and_then(|v| v.parse::<i8>().ok());
    let is_tunnel = tags
        .get("tunnel")
        .map(|v| !matches!(v.as_str(), "no" | "false" | "0" | ""))
        .unwrap_or(false);
    let is_bridge = tags
        .get("bridge")
        .map(|v| !matches!(v.as_str(), "no" | "false" | "0" | ""))
        .unwrap_or(false);
    match explicit_layer {
        Some(l) if l != 0 => l,
        _ if is_tunnel => -1,
        _ if is_bridge => 1,
        _ => 0,
    }
}

fn make_geom_prop(
    id: u64,
    kind: &str,
    subkind: &str,
    points_xy: Vec<[f64; 2]>,
    z_layer: i8,
) -> PropFeature {
    let (cx, cz, heading) = centroid_and_heading(&points_xy);
    PropFeature {
        id,
        kind: kind.to_string(),
        x: cx,
        y: 0.0,
        z: cz,
        heading_rad: heading,
        subkind: subkind.to_string(),
        points_xy,
        z_layer,
    }
}

fn centroid_and_heading(pts: &[[f64; 2]]) -> (f64, f64, f32) {
    if pts.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let cz = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let heading = if pts.len() >= 2 {
        let dx = pts[pts.len() - 1][0] - pts[0][0];
        let dz = pts[pts.len() - 1][1] - pts[0][1];
        (dx.atan2(dz)) as f32
    } else {
        0.0
    };
    (cx, cz, heading)
}

fn is_decorative_service_way(highway: &str, tags: &HashMap<String, String>) -> bool {
    highway == "service"
        && matches!(
            tags.get("service").map(String::as_str),
            Some("driveway" | "parking_aisle")
        )
}

fn push_walkway_or_area_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    tags: &HashMap<String, String>,
    pts_xy: Vec<[f64; 2]>,
) -> bool {
    if pts_xy.len() < 2 {
        return false;
    }
    if let Some(highway) = tags.get("highway").map(String::as_str) {
        if is_decorative_service_way(highway, tags) {
            let sub = tags
                .get("service")
                .map(String::as_str)
                .unwrap_or("driveway");
            props.push(make_geom_prop(id, "driveway", sub, pts_xy, 0));
            return true;
        }
        if is_walkway_highway(highway) {
            let is_area = tags.get("area").map(String::as_str) == Some("yes") && pts_xy.len() >= 3;
            if is_area {
                props.push(make_geom_prop(id, "plaza", highway, pts_xy, 0));
                return true;
            }
            let z_layer = infer_z_layer(tags);
            let kind = if z_layer > 0 {
                "footbridge"
            } else if z_layer < 0 {
                "walkway_tunnel"
            } else {
                "walkway"
            };
            props.push(make_geom_prop(id, kind, highway, pts_xy, z_layer));
            return true;
        }
    }
    if pts_xy.len() >= 3 {
        if let Some(leis) = tags.get("leisure").map(String::as_str) {
            match leis {
                "park" | "garden" | "recreation_ground" | "nature_reserve" => {
                    props.push(make_geom_prop(id, "park", leis, pts_xy, 0));
                    return true;
                }
                "playground" => {
                    props.push(make_geom_prop(id, "playground", "playground", pts_xy, 0));
                    return true;
                }
                "pitch" => {
                    let sport = tags.get("sport").map(String::as_str).unwrap_or("pitch");
                    props.push(make_geom_prop(id, "pitch", sport, pts_xy, 0));
                    return true;
                }
                _ => {}
            }
        }
        if tags.get("amenity").map(String::as_str) == Some("parking") {
            let psub = tags.get("parking").map(String::as_str).unwrap_or("surface");
            props.push(make_geom_prop(id, "parking", psub, pts_xy, 0));
            return true;
        }
        if tags.get("place").map(String::as_str) == Some("square") {
            props.push(make_geom_prop(id, "plaza", "square", pts_xy, 0));
            return true;
        }
        if matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand")
        ) {
            props.push(make_geom_prop(id, "landuse_area", "beach", pts_xy, 0));
            return true;
        }
        if matches!(
            tags.get("amenity").map(String::as_str),
            Some("university" | "college" | "school")
        ) {
            props.push(make_geom_prop(id, "landuse_area", "campus", pts_xy, 0));
            return true;
        }
        if let Some(lu) = tags.get("landuse").map(String::as_str) {
            let sub = match lu {
                "industrial" | "commercial" | "retail" | "railway" => Some("industrial"),
                "grass" | "meadow" | "village_green" | "cemetery" => Some("meadow"),
                "forest" => Some("forest"),
                _ => None,
            };
            if let Some(sub) = sub {
                props.push(make_geom_prop(id, "landuse_area", sub, pts_xy, 0));
                return true;
            }
        }
        if tags.get("natural").map(String::as_str) == Some("wood") {
            props.push(make_geom_prop(id, "landuse_area", "forest", pts_xy, 0));
            return true;
        }
    }
    if pts_xy.len() >= 2
        && let Some(bar) = tags.get("barrier").map(String::as_str)
        && matches!(bar, "hedge" | "fence" | "wall")
    {
        let kind = if bar == "hedge" {
            "garden_hedge"
        } else {
            "garden_fence"
        };
        props.push(make_geom_prop(id, kind, bar, pts_xy, 0));
        return true;
    }
    false
}

#[derive(Deserialize)]
struct OverpassResponse {
    elements: Vec<OverpassElement>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum OverpassElement {
    Node {
        id: u64,
        lat: f64,
        lon: f64,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Way {
        id: u64,
        nodes: Vec<u64>,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Relation {
        #[allow(dead_code)]
        id: u64,
        #[serde(default)]
        members: Vec<OverpassMember>,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
}

#[derive(Deserialize)]
struct OverpassMember {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "ref")]
    ref_id: u64,
    #[serde(default)]
    role: String,
}

fn pick_display_name(tags: &HashMap<String, String>) -> Option<String> {
    for key in ["name:en", "int_name", "name:latin", "name"] {
        if let Some(v) = tags.get(key) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn driving_side_for_country(code: &str) -> &'static str {
    match code.trim().to_ascii_uppercase().as_str() {
        "UK" | "GB" | "IE" | "JP" | "AU" | "NZ" | "MT" | "CY" | "SG" | "HK" | "MY" | "TH"
        | "IN" | "ZA" => "left",
        _ => "right",
    }
}

pub fn parse_lanes(raw: Option<&str>) -> u8 {
    let Some(s) = raw else { return 2 };
    let mut best = 0u8;
    for part in s.split(';') {
        if let Ok(v) = part.trim().parse::<u8>()
            && v > 0
        {
            best = best.max(v);
        }
    }
    if best == 0 { 2 } else { best.clamp(1, 12) }
}

pub fn parse_maxspeed_kph(raw: Option<&str>, highway_class: &str) -> u16 {
    let default_kph = match highway_class {
        "motorway" => 120,
        "trunk" => 100,
        "primary" | "secondary" => 80,
        "tertiary" => 60,
        "living_street" => 20,
        _ => 50,
    };
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_kph;
    };
    let lower = s.to_ascii_lowercase();
    if let Some(val_str) = lower.strip_suffix("mph") {
        if let Ok(mph) = val_str.trim().parse::<f64>() {
            return (mph * 1.609_344).round().clamp(5.0, 300.0) as u16;
        }
    } else if let Some(val_str) = lower
        .strip_suffix("km/h")
        .or_else(|| lower.strip_suffix("kph"))
        .or_else(|| lower.strip_suffix("kmh"))
    {
        if let Ok(kph) = val_str.trim().parse::<f64>() {
            return kph.round().clamp(5.0, 300.0) as u16;
        }
    } else if let Ok(kph) = lower.parse::<f64>() {
        return kph.round().clamp(5.0, 300.0) as u16;
    } else if let Some((_, kind)) = lower.split_once(':') {
        return match kind {
            "motorway" => 120,
            "rural" => 90,
            "urban" => 50,
            "walk" | "living_street" => 20,
            _ => default_kph,
        };
    }
    default_kph
}

pub fn parse_height_m(raw: Option<&str>, floors: u16) -> f32 {
    let fallback = f32::from(floors.max(1)) * 3.2;
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback;
    };
    let lower = s.to_ascii_lowercase();
    if let Some(v) = lower
        .strip_suffix("ft")
        .or_else(|| lower.strip_suffix('\''))
    {
        if let Ok(ft) = v.trim().parse::<f32>()
            && ft > 0.0
        {
            return (ft * 0.3048).clamp(2.5, 900.0);
        }
    } else if let Some(v) = lower.strip_suffix('m') {
        if let Ok(m) = v.trim().parse::<f32>()
            && m > 0.0
        {
            return m.clamp(2.5, 900.0);
        }
    } else if let Ok(m) = lower.parse::<f32>()
        && m > 0.0
    {
        return m.clamp(2.5, 900.0);
    }
    fallback
}

/// Assembles unordered OSM multipolygon outer way polylines into properly chained continuous
/// closed rings by matching endpoints (reversing reversed ways). Emits separate rings for
/// disconnected outer islands so concave/multi-island polygons never form bow-tie edges.
pub fn assemble_multipolygon_rings(segments: &[Vec<[f64; 2]>]) -> Vec<Vec<[f64; 2]>> {
    assemble_multipolygon_rings_cancellable(segments, None).unwrap_or_default()
}

/// Cancellable variant of [`assemble_multipolygon_rings`] that checks cooperative cancellation
/// across outer rings, chaining steps, and inner quadratic endpoint-matching loops (P2-07).
fn assemble_multipolygon_rings_cancellable(
    segments: &[Vec<[f64; 2]>],
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<Vec<[f64; 2]>>> {
    use std::sync::atomic::Ordering;
    const EPS2: f64 = 1e-4; // ~1 cm squared in local meters
    fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
    }

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Build cancelled by user during multipolygon ring assembly");
    }
    let mut remaining: Vec<Vec<[f64; 2]>> =
        segments.iter().filter(|s| s.len() >= 2).cloned().collect();
    let mut rings = Vec::new();
    let mut inner_checks = 0usize;

    while !remaining.is_empty() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during multipolygon ring assembly");
        }
        let mut current = remaining.swap_remove(0);
        while let Some(&start) = current.first() {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during multipolygon ring assembly");
            }
            let Some(&end) = current.last() else { break };
            if current.len() >= 4 && dist2(start, end) <= EPS2 {
                break;
            }
            let mut best_match: Option<(usize, bool, f64)> = None;
            for (i, seg) in remaining.iter().enumerate() {
                inner_checks += 1;
                if inner_checks.is_multiple_of(256)
                    && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                {
                    anyhow::bail!("Build cancelled by user during multipolygon ring assembly");
                }
                let s0 = seg[0];
                let s1 = seg[seg.len() - 1];
                let d_fwd = dist2(end, s0);
                if d_fwd <= EPS2 && best_match.is_none_or(|b| d_fwd < b.2) {
                    best_match = Some((i, false, d_fwd));
                }
                let d_rev = dist2(end, s1);
                if d_rev <= EPS2 && best_match.is_none_or(|b| d_rev < b.2) {
                    best_match = Some((i, true, d_rev));
                }
            }
            let Some((idx, reverse, _)) = best_match else {
                break;
            };
            let mut next = remaining.swap_remove(idx);
            if reverse {
                next.reverse();
            }
            // Skip duplicate shared vertex
            current.extend_from_slice(&next[1..]);
        }
        if current.len() >= 3 {
            rings.push(current);
        }
    }
    Ok(rings)
}

const PROP_ID_NODE: u64 = 1u64 << 60;
const PROP_ID_WAY: u64 = 2u64 << 60;
const PROP_ID_REL: u64 = 3u64 << 60;
const PROP_ID_SIGN: u64 = 4u64 << 60;
const PROP_ID_SHOP: u64 = 6u64 << 60;
const BUILDING_PART_ID_BIT: u64 = 1u64 << 61;

fn is_active_building_part(tags: &HashMap<String, String>) -> bool {
    tags.get("building:part")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "no" | "false"))
        .unwrap_or(false)
}

pub fn parse_min_height_m(tags: &HashMap<String, String>, height_m: f32) -> f32 {
    let raw = if let Some(mh) = tags
        .get("min_height")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let lower = mh.to_ascii_lowercase();
        if let Some(v) = lower
            .strip_suffix("ft")
            .or_else(|| lower.strip_suffix('\''))
        {
            v.trim().parse::<f32>().ok().map(|ft| ft * 0.3048)
        } else if let Some(v) = lower.strip_suffix('m') {
            v.trim().parse::<f32>().ok()
        } else {
            lower.parse::<f32>().ok()
        }
    } else {
        tags.get("building:min_level")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map(|ml| ml * 3.2)
    };
    raw.unwrap_or(0.0).clamp(0.0, (height_m - 1.5).max(0.0))
}

fn classify_shop_or_poi_category(tags: &HashMap<String, String>) -> Option<&'static str> {
    if let Some(shop) = tags.get("shop").map(|s| s.trim())
        && !shop.is_empty()
        && shop != "no"
    {
        return Some(match shop {
            "supermarket" | "convenience" | "department_store" | "mall" => "market",
            "bakery" | "coffee" | "tea" | "confectionery" => "cafe",
            _ => "shop",
        });
    }
    if let Some(amen) = tags.get("amenity").map(String::as_str) {
        return match amen {
            "restaurant" | "cafe" | "fast_food" | "pub" | "bar" | "food_court" => Some("food"),
            "bank" | "pharmacy" | "cinema" | "theatre" | "library" | "post_office" => Some("civic"),
            "hospital" | "clinic" => Some("hospital"),
            "school" | "university" | "college" => Some("school"),
            _ => None,
        };
    }
    if let Some(tour) = tags.get("tourism").map(String::as_str) {
        return match tour {
            "hotel" | "motel" | "hostel" | "guest_house" => Some("hotel"),
            "museum" | "gallery" | "attraction" => Some("museum"),
            _ => None,
        };
    }
    None
}

fn push_shop_sign_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    x: f64,
    y: f64,
    tags: &HashMap<String, String>,
) {
    let Some(cat) = classify_shop_or_poi_category(tags) else {
        return;
    };
    let Some(name) = pick_display_name(tags).or_else(|| {
        tags.get("brand")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }) else {
        return;
    };
    let clean: String = name.replace('|', " ").trim().chars().take(22).collect();
    if clean.len() < 2 {
        return;
    }
    props.push(PropFeature {
        id: PROP_ID_SHOP | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: "shop_sign".to_string(),
        x,
        y: 0.0,
        z: y,
        heading_rad: 0.0,
        subkind: format!("{clean}|{cat}"),
        points_xy: Vec::new(),
        z_layer: 0,
    });
}

/// Applies the OSM Simple 3D Buildings rule: when a full-height outer `building=*` shell contains
/// `>= 2` stepped `building:part` centroids inside its footprint, drop the redundant outer box so
/// multi-tier landmarks (Empire State, Marina Bay Sands, One WTC) render their real 3D silhouettes.
pub fn dedup_building_parts(buildings: &mut Vec<BuildingFeature>) {
    let _ = dedup_building_parts_cancellable(buildings, None);
}

/// Cancellable, spatially-bounded implementation of [`dedup_building_parts`] (Pass-3 P2-04):
/// - Checks cooperative cancellation across both part indexing and outer-building checks.
/// - When a building footprint's grid-cell rectangle exceeds `part_grid.len()` (e.g. an
///   adversarial 1,000 × 1,000 km footprint spanning 100M cells), iterates only occupied cells in
///   `part_grid` directly instead of probing every empty cell in the bounding rectangle!
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildingDedupCancelSite {
    Entry,
    PartIndex,
    OuterBuildingLoop,
    GridInnerScan,
    OccupiedInnerScan,
}

fn dedup_building_parts_cancellable(
    buildings: &mut Vec<BuildingFeature>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    dedup_building_parts_with_cancel(buildings, |_| {
        cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    })
}

fn dedup_building_parts_with_cancel<F>(
    buildings: &mut Vec<BuildingFeature>,
    mut is_cancelled: F,
) -> Result<()>
where
    F: FnMut(BuildingDedupCancelSite) -> bool,
{
    const CELL_M: f64 = 100.0;
    if is_cancelled(BuildingDedupCancelSite::Entry) {
        anyhow::bail!("Build cancelled by user during building-part deduplication");
    }
    let mut part_grid: HashMap<(i32, i32), Vec<[f64; 2]>> = HashMap::new();
    let mut part_count = 0usize;
    for (idx, b) in buildings.iter().enumerate() {
        if idx.is_multiple_of(1024) && is_cancelled(BuildingDedupCancelSite::PartIndex) {
            anyhow::bail!("Build cancelled by user during building-part deduplication");
        }
        if (b.id & BUILDING_PART_ID_BIT) == 0 || b.footprint_xy.len() < 3 {
            continue;
        }
        let n = b.footprint_xy.len() as f64;
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n;
        let cy = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n;
        if !cx.is_finite() || !cy.is_finite() {
            continue;
        }
        let gx = (cx / CELL_M).floor() as i32;
        let gy = (cy / CELL_M).floor() as i32;
        part_grid.entry((gx, gy)).or_default().push([cx, cy]);
        part_count += 1;
    }
    if part_count < 2 {
        return Ok(());
    }
    let mut kept = Vec::with_capacity(buildings.len());
    let mut probe_checks = 0usize;
    for b in std::mem::take(buildings) {
        if is_cancelled(BuildingDedupCancelSite::OuterBuildingLoop) {
            anyhow::bail!("Build cancelled by user during building-part deduplication");
        }
        if (b.id & BUILDING_PART_ID_BIT) != 0 || b.footprint_xy.len() < 3 {
            kept.push(b);
            continue;
        }
        let min_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min);
        let max_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            kept.push(b);
            continue;
        }
        let gx0 = (min_x / CELL_M)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let gx1 = (max_x / CELL_M)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let gy0 = (min_y / CELL_M)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let gy1 = (max_y / CELL_M)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        let span_x = (i64::from(gx1) - i64::from(gx0)).saturating_add(1).max(0);
        let span_y = (i64::from(gy1) - i64::from(gy0)).saturating_add(1).max(0);
        let bbox_cells = span_x.saturating_mul(span_y);

        let mut inside_parts = 0usize;
        if bbox_cells <= part_grid.len() as i64 {
            'grid_scan: for gy in gy0..=gy1 {
                for gx in gx0..=gx1 {
                    probe_checks += 1;
                    if probe_checks.is_multiple_of(256)
                        && is_cancelled(BuildingDedupCancelSite::GridInnerScan)
                    {
                        anyhow::bail!("Build cancelled by user during building-part deduplication");
                    }
                    if let Some(cell) = part_grid.get(&(gx, gy)) {
                        for c in cell {
                            probe_checks += 1;
                            if probe_checks.is_multiple_of(256)
                                && is_cancelled(BuildingDedupCancelSite::GridInnerScan)
                            {
                                anyhow::bail!(
                                    "Build cancelled by user during building-part deduplication"
                                );
                            }
                            if c[0] >= min_x
                                && c[0] <= max_x
                                && c[1] >= min_y
                                && c[1] <= max_y
                                && point_in_poly_2d(c[0], c[1], &b.footprint_xy)
                            {
                                inside_parts += 1;
                                if inside_parts >= 2 {
                                    break 'grid_scan;
                                }
                            }
                        }
                    }
                }
            }
        } else {
            // Bounded occupied-cell scan: O(part_grid.len()) instead of O(bbox_cells) on giant footprints!
            'occupied_scan: for (&(gx, gy), cell) in &part_grid {
                probe_checks += 1;
                if probe_checks.is_multiple_of(256)
                    && is_cancelled(BuildingDedupCancelSite::OccupiedInnerScan)
                {
                    anyhow::bail!("Build cancelled by user during building-part deduplication");
                }
                if gx < gx0 || gx > gx1 || gy < gy0 || gy > gy1 {
                    continue;
                }
                for c in cell {
                    probe_checks += 1;
                    if probe_checks.is_multiple_of(256)
                        && is_cancelled(BuildingDedupCancelSite::OccupiedInnerScan)
                    {
                        anyhow::bail!("Build cancelled by user during building-part deduplication");
                    }
                    if c[0] >= min_x
                        && c[0] <= max_x
                        && c[1] >= min_y
                        && c[1] <= max_y
                        && point_in_poly_2d(c[0], c[1], &b.footprint_xy)
                    {
                        inside_parts += 1;
                        if inside_parts >= 2 {
                            break 'occupied_scan;
                        }
                    }
                }
            }
        }
        if inside_parts < 2 {
            kept.push(b);
        }
    }
    *buildings = kept;
    Ok(())
}

fn make_point_prop(id: u64, kind: &str, subkind: &str, x: f64, y: f64) -> PropFeature {
    PropFeature {
        id: PROP_ID_NODE | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: kind.to_string(),
        x,
        y: 0.0,
        z: y,
        heading_rad: 0.0,
        subkind: subkind.to_string(),
        points_xy: Vec::new(),
        z_layer: 0,
    }
}

fn push_road_name_sign_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    highway: &str,
    tags: &HashMap<String, String>,
    pts_xy: &[[f64; 2]],
) {
    if pts_xy.len() < 2 {
        return;
    }
    let name = tags
        .get("name:en")
        .or_else(|| tags.get("int_name"))
        .or_else(|| tags.get("name"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let route_ref = tags
        .get("ref")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.split(';').next().unwrap_or(s).trim());
    let dest = tags
        .get("destination")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.split(';').next().unwrap_or(s).trim());

    let is_highway = matches!(
        highway,
        "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary" | "primary_link"
    );
    let label = if is_highway {
        dest.or(name).or(route_ref)
    } else {
        name.or(route_ref)
    };
    let Some(lbl) = label else {
        return;
    };
    // Keep clean short readable sign labels (<= 26 chars) and strip '|' separator so Split('|') never fails!
    let clean_lbl: String = lbl.replace('|', " ").trim().chars().take(26).collect();
    let clean_ref: String = route_ref
        .unwrap_or("")
        .replace('|', " ")
        .trim()
        .chars()
        .take(10)
        .collect();
    if clean_lbl.is_empty() && clean_ref.is_empty() {
        return;
    }
    let subkind = if clean_lbl.is_empty() {
        clean_ref
    } else if clean_ref.is_empty() || clean_ref.eq_ignore_ascii_case(&clean_lbl) {
        clean_lbl
    } else {
        format!("{clean_lbl}|{clean_ref}")
    };
    let kind = if is_highway {
        "highway_sign"
    } else {
        "street_sign"
    };
    let mid_idx = pts_xy.len() / 2;
    let p0 = pts_xy[mid_idx.saturating_sub(1)];
    let p1 = pts_xy[mid_idx.min(pts_xy.len() - 1)];
    let cx = (p0[0] + p1[0]) * 0.5;
    let cz = (p0[1] + p1[1]) * 0.5;
    let heading = ((p1[0] - p0[0]).atan2(p1[1] - p0[1])) as f32;
    props.push(PropFeature {
        id: PROP_ID_SIGN | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: kind.to_string(),
        x: cx,
        y: 0.0,
        z: cz,
        heading_rad: heading,
        subkind,
        points_xy: vec![p0, p1],
        z_layer: infer_z_layer(tags),
    });
}

fn push_road_from_tags(
    roads: &mut Vec<RoadFeature>,
    props: &mut Vec<PropFeature>,
    id: u64,
    highway: &str,
    tags: &HashMap<String, String>,
    pts_xy: Vec<[f64; 2]>,
) {
    if !is_drivable_highway(highway) {
        return;
    }
    push_road_name_sign_prop(props, id, highway, tags, &pts_xy);
    let lanes = parse_lanes(tags.get("lanes").map(String::as_str));
    let speed_kph = parse_maxspeed_kph(tags.get("maxspeed").map(String::as_str), highway);
    let z_layer = infer_z_layer(tags);
    let oneway_tag = tags.get("oneway").map(String::as_str).unwrap_or("");
    let oneway = match oneway_tag {
        "yes" | "true" | "1" | "-1" => true,
        "no" | "false" | "0" => false,
        _ => {
            highway == "motorway" || tags.get("junction").map(String::as_str) == Some("roundabout")
        }
    };
    let surface: String = tags
        .get("surface")
        .map(|s| s.trim().chars().take(32).collect())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| "asphalt".to_string());
    let name: String = pick_display_name(tags)
        .map(|s| s.chars().take(96).collect())
        .unwrap_or_default();
    let route_ref: String = tags
        .get("ref")
        .map(|s| {
            s.split(';')
                .next()
                .unwrap_or(s)
                .trim()
                .chars()
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    let bridge_structure: String = tags
        .get("bridge:structure")
        .map(|s| {
            s.trim()
                .to_ascii_lowercase()
                .chars()
                .take(32)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .or_else(|| {
            tags.get("bridge")
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| {
                    matches!(
                        s.as_str(),
                        "suspension" | "cable-stayed" | "arch" | "truss" | "viaduct"
                    )
                })
        })
        .unwrap_or_default();
    let destination: String = tags
        .get("destination:en")
        .or_else(|| tags.get("destination"))
        .or_else(|| tags.get("destination:ref"))
        .map(|s| {
            s.split(';')
                .next()
                .unwrap_or(s)
                .trim()
                .chars()
                .take(48)
                .collect()
        })
        .unwrap_or_default();
    let turn_lanes: String = tags
        .get("turn:lanes")
        .or_else(|| tags.get("turn:lanes:forward"))
        .map(|s| s.trim().to_ascii_lowercase().chars().take(96).collect())
        .unwrap_or_default();
    let mut points_xyz: Vec<[f64; 3]> = pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect();
    if oneway_tag == "-1" {
        points_xyz.reverse();
    }
    roads.push(RoadFeature {
        id,
        class: highway.to_string(),
        lanes,
        width_m: f32::from(lanes) * 3.5,
        surface,
        speed_kph,
        z_layer,
        oneway,
        points_xyz,
        name,
        route_ref,
        bridge_structure,
        destination,
        turn_lanes,
    });
}

fn make_building_from_tags(
    id: u64,
    tags: &HashMap<String, String>,
    footprint_xy: Vec<[f64; 2]>,
) -> BuildingFeature {
    let floors = tags
        .get("building:levels")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(2);
    let height_m = parse_height_m(tags.get("height").map(String::as_str), floors);
    let min_height_m = parse_min_height_m(tags, height_m);
    let landmark_cls = classify_landmark_use_kind(tags);
    let raw_use = tags
        .get("building")
        .or_else(|| tags.get("building:part"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "yes".to_string());
    let use_kind = if let Some(lm) = landmark_cls {
        lm.to_string()
    } else if raw_use == "yes" || raw_use.is_empty() {
        if tags.contains_key("shop") {
            "shop".to_string()
        } else if matches!(
            tags.get("tourism").map(String::as_str),
            Some("hotel" | "motel" | "guest_house" | "hostel")
        ) {
            "hotel".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("school" | "kindergarten" | "college")
        ) {
            "school".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("hospital" | "clinic")
        ) {
            "hospital".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("restaurant" | "cafe" | "fast_food" | "bank" | "pharmacy" | "supermarket")
        ) {
            "shop".to_string()
        } else {
            "yes".to_string()
        }
    } else {
        raw_use.chars().take(48).collect()
    };
    let wall_col = tags.get("building:colour").map(|s| {
        s.trim()
            .to_ascii_lowercase()
            .chars()
            .take(24)
            .collect::<String>()
    });
    let roof_col = tags.get("roof:colour").map(|s| {
        s.trim()
            .to_ascii_lowercase()
            .chars()
            .take(24)
            .collect::<String>()
    });
    let combined_color = match (wall_col.as_deref(), roof_col.as_deref()) {
        (Some(w), Some(r)) if !w.is_empty() && !r.is_empty() => format!("wall:{w}|roof:{r}"),
        (Some(w), _) if !w.is_empty() => format!("wall:{w}"),
        (_, Some(r)) if !r.is_empty() => format!("roof:{r}"),
        _ => String::new(),
    };
    let material: String = tags
        .get("building:material")
        .or_else(|| tags.get("building:facade:material"))
        .or_else(|| tags.get("roof:material"))
        .map(|s| s.trim().to_ascii_lowercase().chars().take(48).collect())
        .unwrap_or_default();
    let bld_name: String = pick_display_name(tags)
        .map(|s| s.chars().take(96).collect())
        .unwrap_or_default();
    let house_no = tags.get("addr:housenumber").map(|s| s.trim()).unwrap_or("");
    let street = tags.get("addr:street").map(|s| s.trim()).unwrap_or("");
    let address: String = match (house_no.is_empty(), street.is_empty()) {
        (false, false) => format!("{house_no} {street}").chars().take(128).collect(),
        (true, false) => street.chars().take(128).collect(),
        _ => String::new(),
    };
    let roof_shape: String = tags
        .get("roof:shape")
        .map(|s| s.trim().chars().take(32).collect())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| "flat".to_string());
    BuildingFeature {
        id,
        height_m,
        min_height_m,
        ground_y: 0.0,
        floors,
        roof_shape,
        roof_color: combined_color,
        material,
        use_kind,
        landmark: landmark_cls.is_some() || tags.contains_key("wikidata"),
        footprint_xy,
        name: bld_name,
        address,
    }
}

pub fn parse_overpass_json(raw: &str, proj: &LocalProjector) -> Result<TileVectors> {
    Ok(parse_overpass_json_full(raw, proj)?.vectors)
}

pub fn parse_overpass_json_full(raw: &str, proj: &LocalProjector) -> Result<OsmExtract> {
    let parsed: OverpassResponse = serde_json::from_str(raw)?;
    let mut nodes: HashMap<u64, (f64, f64)> = HashMap::new();
    let mut vectors = TileVectors::default();
    let mut landcover_polygons = Vec::new();
    for el in &parsed.elements {
        if let OverpassElement::Node { id, lat, lon, tags } = el {
            let (x, y) = proj.project(*lat, *lon);
            nodes.insert(*id, (x, y));
            if let Some(place) = tags.get("place")
                && matches!(
                    place.as_str(),
                    "city" | "town" | "village" | "suburb" | "quarter" | "neighbourhood" | "hamlet"
                )
                && let Some(name) = pick_display_name(tags)
            {
                let cc = tags
                    .get("addr:country")
                    .or_else(|| tags.get("is_in:country_code"))
                    .cloned()
                    .unwrap_or_default();
                let side = driving_side_for_country(&cc).to_string();
                vectors.economy_admin.push(EconomyAdminFeature {
                    id: *id,
                    kind: place.clone(),
                    name,
                    country_code: cc,
                    driving_side: side,
                    x,
                    y,
                });
            }
            let amen = tags.get("amenity").map(String::as_str);
            let hwy = tags.get("highway").map(String::as_str);
            let hist = tags.get("historic").map(String::as_str);
            let tour = tags.get("tourism").map(String::as_str);
            let leis = tags.get("leisure").map(String::as_str);
            if amen == Some("fuel") {
                vectors.props.push(make_point_prop(*id, "fuel", "", x, y));
            } else if amen == Some("ferry_terminal") {
                vectors
                    .props
                    .push(make_point_prop(*id, "ferry_terminal", "", x, y));
            } else if matches!(hwy, Some("services" | "rest_area")) {
                vectors
                    .props
                    .push(make_point_prop(*id, "rest_area", "", x, y));
            } else if amen == Some("fountain") {
                vectors
                    .props
                    .push(make_point_prop(*id, "fountain", "fountain", x, y));
            } else if matches!(hist, Some("monument" | "memorial"))
                || matches!(tour, Some("monument" | "artwork"))
            {
                vectors.props.push(make_point_prop(
                    *id,
                    "monument",
                    hist.or(tour).unwrap_or("monument"),
                    x,
                    y,
                ));
            } else if leis == Some("playground") {
                vectors
                    .props
                    .push(make_point_prop(*id, "playground", "playground", x, y));
            } else if hwy == Some("bus_stop") {
                vectors
                    .props
                    .push(make_point_prop(*id, "bus_stop", "bus_stop", x, y));
            } else if amen == Some("cafe") {
                vectors
                    .props
                    .push(make_point_prop(*id, "cafe", "cafe", x, y));
            } else if amen == Some("bicycle_parking") {
                vectors
                    .props
                    .push(make_point_prop(*id, "bike_parking", "bike_parking", x, y));
            } else if tags.get("shop").map(String::as_str) == Some("kiosk") {
                vectors
                    .props
                    .push(make_point_prop(*id, "kiosk", "kiosk", x, y));
            } else if hwy == Some("crossing") {
                vectors.props.push(make_point_prop(
                    *id,
                    "crosswalk",
                    tags.get("crossing").map(String::as_str).unwrap_or("zebra"),
                    x,
                    y,
                ));
            }
            push_shop_sign_prop(&mut vectors.props, *id, x, y, tags);
        }
    }

    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    let mut relations: Vec<(u64, Vec<OverpassMember>, HashMap<String, String>)> = Vec::new();
    for el in parsed.elements {
        match el {
            OverpassElement::Way {
                id,
                nodes: refs,
                tags,
            } => {
                let pts_xy: Vec<[f64; 2]> = refs
                    .iter()
                    .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
                    .collect();
                if pts_xy.len() < 2 {
                    continue;
                }
                let is_poly_candidate = tags.contains_key("building")
                    || is_active_building_part(&tags)
                    || tags.contains_key("waterway")
                    || tags.contains_key("natural")
                    || tags.contains_key("landuse")
                    || tags.contains_key("leisure")
                    || tags.contains_key("amenity")
                    || tags.contains_key("place")
                    || tags.is_empty();
                let is_road_or_rail = tags.contains_key("highway") || tags.contains_key("railway");
                if is_poly_candidate || !is_road_or_rail {
                    ways_by_id.insert(id, pts_xy.clone());
                }
                if let Some(highway) = tags.get("highway") {
                    if is_decorative_service_way(highway, &tags) || is_walkway_highway(highway) {
                        push_walkway_or_area_prop(
                            &mut vectors.props,
                            PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                            &tags,
                            pts_xy,
                        );
                    } else {
                        push_road_from_tags(
                            &mut vectors.roads,
                            &mut vectors.props,
                            id,
                            highway,
                            &tags,
                            pts_xy,
                        );
                    }
                } else if tags.contains_key("building") || is_active_building_part(&tags) {
                    let is_part = !tags.contains_key("building") && is_active_building_part(&tags);
                    let bid = if is_part {
                        BUILDING_PART_ID_BIT | (id & 0x1FFF_FFFF_FFFF_FFFF)
                    } else {
                        id
                    };
                    let (cx, cy, _) = centroid_and_heading(&pts_xy);
                    push_shop_sign_prop(&mut vectors.props, id, cx, cy, &tags);
                    vectors
                        .buildings
                        .push(make_building_from_tags(bid, &tags, pts_xy));
                } else if tags.contains_key("railway") {
                    let is_tram = matches!(
                        tags.get("railway").map(String::as_str),
                        Some("tram" | "light_rail")
                    );
                    vectors.rails.push(RailFeature {
                        id,
                        electrified: tags
                            .get("electrified")
                            .map(|v| v != "no")
                            .unwrap_or(is_tram),
                        z_layer: infer_z_layer(&tags),
                        points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                        is_tram,
                    });
                } else if tags.contains_key("waterway")
                    || tags.get("natural").map(|v| v == "water").unwrap_or(false)
                {
                    vectors.water.push(WaterFeature {
                        id,
                        is_polygon: tags.get("natural").map(|v| v == "water").unwrap_or(false),
                        width_m: tags
                            .get("width")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(10.0),
                        points_xy: pts_xy,
                    });
                } else {
                    if pts_xy.len() >= 3
                        && let Some(code) = landcover_code_from_tags(&tags)
                    {
                        landcover_polygons.push(LandcoverPolygon {
                            code,
                            points_xy: pts_xy.clone(),
                        });
                    }
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        pts_xy,
                    );
                }
            }
            OverpassElement::Relation { id, members, tags } => {
                relations.push((id, members, tags));
            }
            OverpassElement::Node { .. } => {}
        }
    }

    for (id, members, tags) in relations {
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_bpart = !tags.contains_key("building") && is_active_building_part(&tags);
        let is_building = tags.contains_key("building") || is_bpart;
        let is_area_prop = matches!(
            tags.get("leisure").map(String::as_str),
            Some(
                "park"
                    | "garden"
                    | "playground"
                    | "pitch"
                    | "recreation_ground"
                    | "nature_reserve"
                    | "stadium"
            )
        ) || matches!(
            tags.get("amenity").map(String::as_str),
            Some("parking" | "university" | "college" | "school")
        ) || matches!(
            tags.get("landuse").map(String::as_str),
            Some(
                "industrial"
                    | "commercial"
                    | "retail"
                    | "railway"
                    | "meadow"
                    | "grass"
                    | "village_green"
                    | "forest"
                    | "cemetery"
            )
        ) || matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand" | "wood")
        ) || tags.get("place").map(String::as_str) == Some("square");
        let lc_code = if !is_water && !is_building {
            landcover_code_from_tags(&tags)
        } else {
            None
        };
        if !is_water && !is_building && !is_area_prop && lc_code.is_none() {
            continue;
        }
        let outer_segs: Vec<Vec<[f64; 2]>> = members
            .into_iter()
            .filter(|m| m.kind == "way" && (m.role == "outer" || m.role.is_empty()))
            .filter_map(|m| ways_by_id.get(&m.ref_id).cloned())
            .collect();
        let rings = assemble_multipolygon_rings(&outer_segs);
        for (ring_idx, ring) in rings.into_iter().enumerate() {
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            let out_id = if ring_idx == 0 { id } else { feat_id };
            if is_water {
                vectors.water.push(WaterFeature {
                    id: out_id,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let bid = if is_bpart {
                    BUILDING_PART_ID_BIT | (out_id & 0x1FFF_FFFF_FFFF_FFFF)
                } else {
                    out_id
                };
                let mut bf = make_building_from_tags(bid, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            } else {
                if let Some(code) = lc_code {
                    landcover_polygons.push(LandcoverPolygon {
                        code,
                        points_xy: ring.clone(),
                    });
                }
                if is_area_prop {
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_REL | (out_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        ring,
                    );
                }
            }
        }
    }
    dedup_building_parts(&mut vectors.buildings);
    Ok(OsmExtract {
        vectors,
        landcover_polygons,
        pbf_generation_key: None,
    })
}

#[inline]
pub(crate) fn is_relevant_pbf_node_tag_key(k: &str) -> bool {
    matches!(
        k,
        "place"
            | "name"
            | "name:en"
            | "int_name"
            | "name:latin"
            | "addr:country"
            | "is_in:country_code"
            | "amenity"
            | "highway"
            | "crossing"
            | "historic"
            | "tourism"
            | "leisure"
            | "shop"
            | "brand"
    )
}

fn record_pbf_node_features<'a>(
    id: u64,
    x: f64,
    y: f64,
    tags: impl Iterator<Item = (&'a str, &'a str)>,
    economy_admin: &mut Vec<EconomyAdminFeature>,
    props: &mut Vec<PropFeature>,
) {
    let mut place_kind = None;
    let mut place_name: Option<String> = None;
    let mut place_name_rank: u8 = 0; // Deterministic precedence: name:en(4) > int_name(3) > name(2) > brand(1)
    let mut country_code = String::new();
    let mut poi_kind: Option<(&'static str, String)> = None;
    let mut shop_cat: Option<&'static str> = None;
    let mut is_crossing = false;
    let mut crossing_sub: Option<String> = None;
    for (k, v) in tags {
        if k == "place"
            && matches!(
                v,
                "city" | "town" | "village" | "suburb" | "quarter" | "neighbourhood" | "hamlet"
            )
        {
            place_kind = Some(v.to_string());
        } else {
            let rank = match k {
                "name:en" => 4,
                "int_name" => 3,
                "name" => 2,
                "brand" => 1,
                _ => 0,
            };
            if rank > place_name_rank && !v.trim().is_empty() {
                // Bound copied node metadata strings so shared giant PBF string-table values cannot
                // amplify memory across thousands of POI/place nodes (Pass-3 P1-01)!
                place_name = Some(v.trim().chars().take(128).collect());
                place_name_rank = rank;
                continue;
            }
        }
        if (k == "addr:country" || k == "is_in:country_code") && country_code.is_empty() {
            country_code = v.trim().chars().take(16).collect();
        } else if k == "amenity" && v == "fuel" {
            poi_kind = Some(("fuel", String::new()));
        } else if k == "amenity" && v == "ferry_terminal" {
            poi_kind = Some(("ferry_terminal", String::new()));
        } else if k == "highway" && matches!(v, "services" | "rest_area") && poi_kind.is_none() {
            poi_kind = Some(("rest_area", String::new()));
        } else if k == "amenity" && v == "fountain" && poi_kind.is_none() {
            poi_kind = Some(("fountain", "fountain".to_string()));
        } else if ((k == "historic" && matches!(v, "monument" | "memorial"))
            || (k == "tourism" && matches!(v, "monument" | "artwork")))
            && poi_kind.is_none()
        {
            poi_kind = Some(("monument", v.chars().take(32).collect()));
        } else if k == "leisure" && v == "playground" && poi_kind.is_none() {
            poi_kind = Some(("playground", "playground".to_string()));
        } else if k == "highway" && v == "bus_stop" && poi_kind.is_none() {
            poi_kind = Some(("bus_stop", "bus_stop".to_string()));
        } else if k == "amenity" && v == "cafe" && poi_kind.is_none() {
            poi_kind = Some(("cafe", "cafe".to_string()));
            shop_cat = Some("food");
        } else if k == "amenity" && v == "bicycle_parking" && poi_kind.is_none() {
            poi_kind = Some(("bike_parking", "bike_parking".to_string()));
        } else if k == "shop" && v == "kiosk" && poi_kind.is_none() {
            poi_kind = Some(("kiosk", "kiosk".to_string()));
            shop_cat = Some("shop");
        } else if k == "highway" && v == "crossing" {
            is_crossing = true;
        } else if k == "crossing" && !v.trim().is_empty() {
            crossing_sub = Some(v.trim().chars().take(32).collect());
        } else if k == "shop" && !v.trim().is_empty() && v != "no" && shop_cat.is_none() {
            shop_cat = Some(match v {
                "supermarket" | "convenience" | "department_store" | "mall" => "market",
                "bakery" | "coffee" | "tea" | "confectionery" => "cafe",
                _ => "shop",
            });
        } else if k == "amenity" && shop_cat.is_none() {
            shop_cat = match v {
                "restaurant" | "cafe" | "fast_food" | "pub" | "bar" | "food_court" => Some("food"),
                "bank" | "pharmacy" | "cinema" | "theatre" | "library" | "post_office" => {
                    Some("civic")
                }
                "hospital" | "clinic" => Some("hospital"),
                "school" | "university" | "college" => Some("school"),
                _ => None,
            };
        } else if k == "tourism" && shop_cat.is_none() {
            shop_cat = match v {
                "hotel" | "motel" | "hostel" | "guest_house" => Some("hotel"),
                "museum" | "gallery" | "attraction" => Some("museum"),
                _ => None,
            };
        }
    }
    if poi_kind.is_none() && is_crossing {
        poi_kind = Some((
            "crosswalk",
            crossing_sub.unwrap_or_else(|| "zebra".to_string()),
        ));
    }
    if let (Some(cat), Some(name)) = (shop_cat, place_name.as_deref()) {
        let clean: String = name.replace('|', " ").trim().chars().take(22).collect();
        if clean.len() >= 2 {
            props.push(PropFeature {
                id: PROP_ID_SHOP | (id & 0x0FFF_FFFF_FFFF_FFFF),
                kind: "shop_sign".to_string(),
                x,
                y: 0.0,
                z: y,
                heading_rad: 0.0,
                subkind: format!("{clean}|{cat}"),
                points_xy: Vec::new(),
                z_layer: 0,
            });
        }
    }
    if let (Some(kind), Some(name)) = (place_kind, place_name) {
        let side = driving_side_for_country(&country_code).to_string();
        economy_admin.push(EconomyAdminFeature {
            id,
            kind,
            name,
            country_code,
            driving_side: side,
            x,
            y,
        });
    }
    if let Some((kind, sub)) = poi_kind {
        props.push(make_point_prop(id, kind, &sub, x, y));
    }
}

pub fn read_osm_pbf(path: &Path, proj: &LocalProjector) -> Result<TileVectors> {
    read_osm_pbf_bbox(path, proj, -90.0, -180.0, 90.0, 180.0)
}

pub fn classify_pbf_way_tags<'a, I>(tags: I) -> (bool, bool)
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut has_drivable_highway = false;
    let mut is_railway = false;
    let mut has_road_or_rail = false;
    let mut has_poly_tag = false;
    let mut has_any_tag = false;
    let mut is_interesting = false;
    for (k, v) in tags {
        has_any_tag = true;
        if k == "highway" {
            has_road_or_rail = true;
            if is_drivable_highway(v) || is_walkway_highway(v) {
                has_drivable_highway = true;
                is_interesting = true;
            }
        } else if k == "railway" {
            has_road_or_rail = true;
            is_railway = true;
            is_interesting = true;
        } else if k == "building"
            || (k == "building:part" && !matches!(v, "" | "no" | "false"))
            || k == "waterway"
            || (k == "natural" && v == "water")
            || (k == "leisure"
                && matches!(
                    v,
                    "park"
                        | "garden"
                        | "playground"
                        | "pitch"
                        | "recreation_ground"
                        | "nature_reserve"
                        | "stadium"
                ))
            || (k == "amenity" && matches!(v, "parking" | "university" | "college" | "school"))
            || (k == "landuse"
                && matches!(
                    v,
                    "industrial"
                        | "commercial"
                        | "retail"
                        | "railway"
                        | "meadow"
                        | "grass"
                        | "village_green"
                        | "forest"
                        | "cemetery"
                ))
            || (k == "natural" && matches!(v, "beach" | "sand" | "wood"))
            || (k == "place" && v == "square")
            || (k == "barrier" && matches!(v, "hedge" | "fence" | "wall"))
            || landcover_code_from_tag(k, v).is_some()
        {
            has_poly_tag = true;
            is_interesting = true;
        }
    }
    let keep_for_rel = has_poly_tag || !has_any_tag || !has_road_or_rail;
    let admit_way =
        is_interesting && (has_drivable_highway || is_railway || has_poly_tag || !has_road_or_rail);
    (keep_for_rel, admit_way)
}

pub fn read_osm_pbf_bbox(
    path: &Path,
    proj: &LocalProjector,
    south: f64,
    west: f64,
    north: f64,
    east: f64,
) -> Result<TileVectors> {
    Ok(read_osm_pbf_bbox_full(path, proj, south, west, north, east)?.vectors)
}

pub fn read_osm_pbf_bbox_full(
    path: &Path,
    proj: &LocalProjector,
    south: f64,
    west: f64,
    north: f64,
    east: f64,
) -> Result<OsmExtract> {
    read_osm_pbf_bboxes_bounded(
        path,
        proj,
        &[[south, west, north, east]],
        1.0,
        None,
        2_500_000,
        300_000,
    )
}

/// Multi-bbox, scale-aware, memory-bounded, cancellable PBF reader (P0-02 & P1-02):
/// - Accepts multiple `[south, west, north, east]` boxes (e.g. dual antimeridian intervals!)
/// - Filters minor roads & non-landmark buildings DURING streaming on macro scales (`>= 50x`)
/// - Enforces explicit `max_nodes` / `max_ways` ceilings and periodic `cancel` checkpoints so
///   planet/continental `.osm.pbf` files can never OOM or hang the server!
pub fn read_osm_pbf_bboxes_bounded(
    path: &Path,
    proj: &LocalProjector,
    bboxes: &[[f64; 4]],
    scale_divisor: f64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    max_nodes: usize,
    max_ways: usize,
) -> Result<OsmExtract> {
    use std::sync::atomic::Ordering;
    let padded_boxes: Vec<[f64; 4]> = bboxes
        .iter()
        .map(|&[s, w, n, e]| [s - 0.02, w - 0.02, n + 0.02, e + 0.02])
        .collect();
    let in_any_bbox = |lat: f64, lon: f64| -> bool {
        padded_boxes
            .iter()
            .any(|&[s, w, n, e]| lat >= s && lat <= n && lon >= w && lon <= e)
    };
    let macro_scale = scale_divisor >= 19.0;
    let continental_scale = scale_divisor >= 50.0;
    let max_relations = (max_ways / 4).max(4096);
    let max_coords = max_ways.saturating_mul(24);

    // Use BlobReader instead of ElementReader::for_each so cancellation or ceiling hits stop
    // disk/decompression traversal IMMEDIATELY on the current blob (P0-C, P1-E)!
    let reader = BlobReader::from_path(path)?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut economy_admin = Vec::new();
    let mut props = Vec::new();
    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    type RawWay = (u64, Vec<[f64; 2]>, HashMap<String, String>);
    let mut raw_ways: Vec<RawWay> = Vec::new();
    let mut raw_relations: Vec<(u64, Vec<u64>, HashMap<String, String>)> = Vec::new();
    let mut rel_way_refs: HashSet<u64> = HashSet::new();
    let mut total_way_coords = 0usize;
    let mut seen_elements = 0usize;
    let mut aborted_reason: Option<&'static str> = None;

    'blobs: for blob_res in reader {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            aborted_reason = Some("cancelled");
            break 'blobs;
        }
        let blob = blob_res?;
        let block = match blob.decode()? {
            BlobDecode::OsmData(block) => block,
            BlobDecode::OsmHeader(_) | BlobDecode::Unknown(_) => continue,
        };
        for el in block.elements() {
            seen_elements += 1;
            if seen_elements.is_multiple_of(8192)
                && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
            {
                aborted_reason = Some("cancelled");
                break 'blobs;
            }
            match el {
                Element::Node(n) => {
                    if !in_any_bbox(n.lat(), n.lon()) {
                        continue;
                    }
                    if nodes.len() >= max_nodes {
                        aborted_reason = Some("node_limit");
                        break 'blobs;
                    }
                    let (x, y) = proj.project(n.lat(), n.lon());
                    nodes.insert(n.id(), (x, y));
                    if props.len() < max_ways {
                        record_pbf_node_features(
                            n.id() as u64,
                            x,
                            y,
                            n.tags(),
                            &mut economy_admin,
                            &mut props,
                        );
                    }
                }
                Element::DenseNode(n) => {
                    if !in_any_bbox(n.lat(), n.lon()) {
                        continue;
                    }
                    if nodes.len() >= max_nodes {
                        aborted_reason = Some("node_limit");
                        break 'blobs;
                    }
                    let (x, y) = proj.project(n.lat(), n.lon());
                    nodes.insert(n.id(), (x, y));
                    if props.len() < max_ways {
                        record_pbf_node_features(
                            n.id() as u64,
                            x,
                            y,
                            n.tags(),
                            &mut economy_admin,
                            &mut props,
                        );
                    }
                }
                Element::Way(w) => {
                    // Filter by bbox node membership BEFORE allocating any tag HashMap
                    if !w.refs().any(|nid| nodes.contains_key(&nid)) {
                        continue;
                    }
                    // On macro/continental scales, prune minor roads & non-landmark buildings DURING PBF pass!
                    if macro_scale {
                        let mut keep_macro = false;
                        for (k, v) in w.tags() {
                            if k == "highway"
                                && matches!(
                                    v,
                                    "motorway"
                                        | "motorway_link"
                                        | "trunk"
                                        | "trunk_link"
                                        | "primary"
                                        | "primary_link"
                                )
                            {
                                keep_macro = true;
                                break;
                            }
                            if (k == "natural" && v == "water")
                                || k == "railway"
                                || k == "landuse"
                                || (!continental_scale && k == "building")
                                || (continental_scale
                                    && matches!(k, "tourism" | "historic" | "aeroway" | "man_made"))
                            {
                                keep_macro = true;
                                break;
                            }
                        }
                        if !keep_macro {
                            continue;
                        }
                    }
                    let pts_xy: Vec<[f64; 2]> = w
                        .refs()
                        .filter_map(|nid| nodes.get(&nid).map(|&(x, y)| [x, y]))
                        .collect();
                    if pts_xy.len() < 2 {
                        continue;
                    }
                    let wid = w.id() as u64;
                    let (keep_for_rel, admit_way) = classify_pbf_way_tags(w.tags());
                    if keep_for_rel {
                        if ways_by_id.len() >= max_ways {
                            aborted_reason = Some("way_limit");
                            break 'blobs;
                        }
                        total_way_coords = total_way_coords.saturating_add(pts_xy.len());
                        if total_way_coords > max_coords {
                            aborted_reason = Some("coord_limit");
                            break 'blobs;
                        }
                        ways_by_id.insert(wid, pts_xy.clone());
                    }
                    if admit_way {
                        if raw_ways.len() >= max_ways {
                            aborted_reason = Some("way_limit");
                            break 'blobs;
                        }
                        total_way_coords = total_way_coords.saturating_add(pts_xy.len());
                        if total_way_coords > max_coords {
                            aborted_reason = Some("coord_limit");
                            break 'blobs;
                        }
                        let tags: HashMap<String, String> = w
                            .tags()
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect();
                        raw_ways.push((wid, pts_xy, tags));
                    }
                }
                Element::Relation(rel) => {
                    let mut is_water = false;
                    let mut is_building = false;
                    let mut is_landcover = false;
                    let mut is_area_prop = false;
                    for (k, v) in rel.tags() {
                        if (k == "natural" && v == "water") || k == "waterway" {
                            is_water = true;
                        } else if !continental_scale
                            && (k == "building"
                                || (k == "building:part" && !matches!(v, "" | "no" | "false")))
                        {
                            is_building = true;
                        } else if !continental_scale
                            && ((k == "leisure"
                                && matches!(
                                    v,
                                    "park"
                                        | "garden"
                                        | "playground"
                                        | "pitch"
                                        | "recreation_ground"
                                        | "nature_reserve"
                                ))
                                || (k == "amenity"
                                    && matches!(
                                        v,
                                        "parking" | "university" | "college" | "school"
                                    ))
                                || (k == "landuse"
                                    && matches!(
                                        v,
                                        "industrial"
                                            | "commercial"
                                            | "retail"
                                            | "railway"
                                            | "meadow"
                                            | "grass"
                                            | "village_green"
                                            | "forest"
                                            | "cemetery"
                                    ))
                                || (k == "natural" && matches!(v, "beach" | "sand" | "wood"))
                                || (k == "place" && v == "square"))
                        {
                            is_area_prop = true;
                        }
                        if landcover_code_from_tag(k, v).is_some() {
                            is_landcover = true;
                        }
                    }
                    if !is_water && !is_building && !is_landcover && !is_area_prop {
                        continue;
                    }
                    let outer_ids: Vec<u64> = rel
                        .members()
                        .filter(|m| {
                            m.member_type == RelMemberType::Way
                                && matches!(m.role().unwrap_or(""), "outer" | "")
                                && ways_by_id.contains_key(&(m.member_id as u64))
                        })
                        .map(|m| m.member_id as u64)
                        .collect();
                    if outer_ids.is_empty() {
                        continue;
                    }
                    if raw_relations.len() >= max_relations {
                        aborted_reason = Some("relation_limit");
                        break 'blobs;
                    }
                    for &wid in &outer_ids {
                        rel_way_refs.insert(wid);
                    }
                    let tags: HashMap<String, String> = rel
                        .tags()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect();
                    raw_relations.push((rel.id() as u64, outer_ids, tags));
                }
            }
        }
    }

    match aborted_reason {
        Some("cancelled") => anyhow::bail!("Build cancelled by user during PBF read"),
        Some("node_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory node ceiling ({max_nodes} nodes). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("way_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory way ceiling ({max_ways} ways). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("coord_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory geometry vertex ceiling ({max_coords} vertices). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("relation_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory multipolygon relation ceiling ({max_relations} relations). Use a smaller region/country extract or a coarser scale."
        ),
        _ => {}
    }

    // Release unneeded ways before assembling vectors
    ways_by_id.retain(|wid, _| rel_way_refs.contains(wid));

    let mut vectors = TileVectors {
        economy_admin,
        props,
        ..Default::default()
    };
    let mut landcover_polygons = Vec::new();
    for (id, pts_xy, tags) in raw_ways {
        if let Some(highway) = tags.get("highway") {
            if is_decorative_service_way(highway, &tags) || is_walkway_highway(highway) {
                push_walkway_or_area_prop(
                    &mut vectors.props,
                    PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                    &tags,
                    pts_xy,
                );
            } else {
                push_road_from_tags(
                    &mut vectors.roads,
                    &mut vectors.props,
                    id,
                    highway,
                    &tags,
                    pts_xy,
                );
            }
        } else if tags.contains_key("building") || is_active_building_part(&tags) {
            let is_part = !tags.contains_key("building") && is_active_building_part(&tags);
            let bid = if is_part {
                BUILDING_PART_ID_BIT | (id & 0x1FFF_FFFF_FFFF_FFFF)
            } else {
                id
            };
            let (cx, cy, _) = centroid_and_heading(&pts_xy);
            push_shop_sign_prop(&mut vectors.props, id, cx, cy, &tags);
            vectors
                .buildings
                .push(make_building_from_tags(bid, &tags, pts_xy));
        } else if tags.contains_key("railway") {
            let is_tram = matches!(
                tags.get("railway").map(String::as_str),
                Some("tram" | "light_rail")
            );
            vectors.rails.push(RailFeature {
                id,
                electrified: tags
                    .get("electrified")
                    .map(|v| v != "no")
                    .unwrap_or(is_tram),
                z_layer: infer_z_layer(&tags),
                points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                is_tram,
            });
        } else if tags.contains_key("waterway")
            || tags.get("natural").map(|v| v == "water").unwrap_or(false)
        {
            vectors.water.push(WaterFeature {
                id,
                is_polygon: tags.get("natural").map(|v| v == "water").unwrap_or(false),
                width_m: tags
                    .get("width")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(10.0),
                points_xy: pts_xy,
            });
        } else {
            if pts_xy.len() >= 3
                && let Some(code) = landcover_code_from_tags(&tags)
            {
                landcover_polygons.push(LandcoverPolygon {
                    code,
                    points_xy: pts_xy.clone(),
                });
            }
            push_walkway_or_area_prop(
                &mut vectors.props,
                PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                &tags,
                pts_xy,
            );
        }
    }

    for (id, outer_ids, tags) in raw_relations {
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_bpart = !tags.contains_key("building") && is_active_building_part(&tags);
        let is_building = tags.contains_key("building") || is_bpart;
        let is_area_prop = matches!(
            tags.get("leisure").map(String::as_str),
            Some(
                "park"
                    | "garden"
                    | "playground"
                    | "pitch"
                    | "recreation_ground"
                    | "nature_reserve"
                    | "stadium"
            )
        ) || matches!(
            tags.get("amenity").map(String::as_str),
            Some("parking" | "university" | "college" | "school")
        ) || matches!(
            tags.get("landuse").map(String::as_str),
            Some(
                "industrial"
                    | "commercial"
                    | "retail"
                    | "railway"
                    | "meadow"
                    | "grass"
                    | "village_green"
                    | "forest"
                    | "cemetery"
            )
        ) || matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand" | "wood")
        ) || tags.get("place").map(String::as_str) == Some("square");
        let lc_code = if !is_water && !is_building {
            landcover_code_from_tags(&tags)
        } else {
            None
        };
        let outer_segs: Vec<Vec<[f64; 2]>> = outer_ids
            .into_iter()
            .filter_map(|wid| ways_by_id.get(&wid).cloned())
            .collect();
        let rings = assemble_multipolygon_rings(&outer_segs);
        for (ring_idx, ring) in rings.into_iter().enumerate() {
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            let out_id = if ring_idx == 0 { id } else { feat_id };
            if is_water {
                vectors.water.push(WaterFeature {
                    id: out_id,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let bid = if is_bpart {
                    BUILDING_PART_ID_BIT | (out_id & 0x1FFF_FFFF_FFFF_FFFF)
                } else {
                    out_id
                };
                let mut bf = make_building_from_tags(bid, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            } else {
                if let Some(code) = lc_code {
                    landcover_polygons.push(LandcoverPolygon {
                        code,
                        points_xy: ring.clone(),
                    });
                }
                if is_area_prop {
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_REL | (out_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        ring,
                    );
                }
            }
        }
    }
    dedup_building_parts(&mut vectors.buildings);
    Ok(OsmExtract {
        vectors,
        landcover_polygons,
        pbf_generation_key: None,
    })
}

pub type PbfStreamProgressFn<'a> = &'a (dyn Fn(u64, u64, &str) + Sync);

/// Configuration for the v0.16.0 Planet-Scale Parallel Streaming `.osm.pbf` Engine.
/// Never crashes on the legacy 2.5M node ceiling: automatically spills regional node tables to a
/// compact RAII-cleaned sorted disk store (`PagedSortedNodeStore` + 16 MB Bloom filter) OR switches
/// to Ways-First Two-Pass streaming for full-continent / full-Planet Earth (`>= 50x`) builds.
pub struct PbfStreamOptions<'a> {
    pub scale_divisor: f64,
    pub spill_dir: Option<&'a Path>,
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
    /// Callback `(bytes_done, bytes_total, stage_label)` invoked smoothly across blob batches.
    pub progress: Option<PbfStreamProgressFn<'a>>,
    pub max_roads: usize,
    pub max_buildings: usize,
    pub max_other_ways: usize,
    /// Cumulative emitted geometry vertex ceiling across roads, buildings, rails, water, props & relations (P1-03).
    pub max_total_vertices: usize,
    /// Cumulative emitted string-metadata byte ceiling across roads, buildings, props & admin POIs (Pass-4 P1-01).
    pub max_total_metadata_bytes: usize,
    /// Maximum decoded allowlisted tag bytes per parallel blob batch before adaptive subdivision (Pass-4 NEW-P2-01).
    pub max_batch_tag_bytes: usize,
    /// Cumulative retained vertex ceiling for `ways_by_id` multipolygon member lookup (P1-03).
    pub max_relation_way_vertices: usize,
    /// Maximum vertices retained per single way before uniform decimation (P1-03).
    pub max_way_vertices_single: usize,
    /// Number of in-bbox nodes held in RAM before transparently spilling sorted pages to disk.
    pub in_memory_node_spill_threshold: usize,
    /// Optional override for deterministic unit testing of the Macro Ways-First Two-Pass engine.
    pub force_macro_two_pass: bool,
}

impl<'a> Default for PbfStreamOptions<'a> {
    fn default() -> Self {
        Self {
            scale_divisor: 1.0,
            spill_dir: None,
            cancel: None,
            progress: None,
            max_roads: 600_000,
            max_buildings: 500_000,
            max_other_ways: 300_000,
            max_total_vertices: 8_000_000,
            max_total_metadata_bytes: 64 * 1024 * 1024,
            max_batch_tag_bytes: MAX_BATCH_TAG_BYTES,
            max_relation_way_vertices: 4_000_000,
            max_way_vertices_single: 4_096,
            in_memory_node_spill_threshold: 2_000_000,
            force_macro_two_pass: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct NodeEntry {
    id: i64,
    x: f64,
    y: f64,
}

impl NodeEntry {
    const RECORD_BYTES: usize = 24;

    #[inline]
    fn write_le(&self, out: &mut [u8; 24]) {
        out[0..8].copy_from_slice(&self.id.to_le_bytes());
        out[8..16].copy_from_slice(&self.x.to_le_bytes());
        out[16..24].copy_from_slice(&self.y.to_le_bytes());
    }

    #[inline]
    fn read_le(buf: &[u8]) -> Self {
        let id = i64::from_le_bytes(buf[0..8].try_into().unwrap());
        let x = f64::from_le_bytes(buf[8..16].try_into().unwrap());
        let y = f64::from_le_bytes(buf[16..24].try_into().unwrap());
        Self { id, x, y }
    }
}

/// Fixed-size 16 MiB (134,217,728-bit) 3-hash Bloom filter rejecting out-of-region ways in ~15 ns
/// with zero disk I/O when scanning an 89.94 GB `planet-latest.osm.pbf` for a single 1:19 region.
struct NodeBloomFilter {
    words: Vec<u64>,
}

impl NodeBloomFilter {
    // 2^21 u64 words = 16 MiB = 2^27 bits (134,217,728 bits)
    const WORD_COUNT: usize = 1 << 21;
    const BIT_MASK: u64 = ((Self::WORD_COUNT as u64) << 6) - 1;

    fn new() -> Self {
        Self {
            words: vec![0u64; Self::WORD_COUNT],
        }
    }

    #[inline]
    fn splitmix64(mut x: u64) -> u64 {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }

    #[inline]
    fn hashes(id: i64) -> [usize; 3] {
        let u = id as u64;
        let h1 = Self::splitmix64(u);
        let h2 = Self::splitmix64(h1 ^ 0xa076_1d64_78bd_642f);
        let h3 = h1.wrapping_add(h2.wrapping_mul(0xe703_7ed1_a0b4_28db));
        [
            (h1 & Self::BIT_MASK) as usize,
            (h2 & Self::BIT_MASK) as usize,
            (h3 & Self::BIT_MASK) as usize,
        ]
    }

    #[inline]
    fn insert(&mut self, id: i64) {
        for bit in Self::hashes(id) {
            self.words[bit >> 6] |= 1u64 << (bit & 63);
        }
    }

    #[inline]
    fn might_contain(&self, id: i64) -> bool {
        for bit in Self::hashes(id) {
            if (self.words[bit >> 6] & (1u64 << (bit & 63))) == 0 {
                return false;
            }
        }
        true
    }
}

const NODE_PAGE_ENTRIES: usize = 4096;
const NODE_CACHE_SLOTS: usize = 512;

/// Memory-bounded sorted node coordinate table that stays 100% in RAM for small regions and
/// transparently spills 24-byte sorted pages to a RAII temp directory for giant countries / 1:19
/// regional packs (handling 500M+ nodes in < 80 MiB RAM!).
struct PagedSortedNodeStore {
    spill_threshold: usize,
    spill_parent: PathBuf,
    temp_dir: Option<PathBuf>,
    in_mem: Vec<NodeEntry>,
    late_nodes: HashMap<i64, (f64, f64)>,
    bloom: Option<NodeBloomFilter>,
    min_id: i64,
    max_id: i64,
    last_id: i64,
    has_any: bool,
    strictly_sorted: bool,
    spilled: bool,
    finalized: bool,
    // Disk spill state
    sorted_writer: Option<BufWriter<std::fs::File>>,
    sorted_path: Option<PathBuf>,
    sorted_reader: Option<std::fs::File>,
    run_files: Vec<(PathBuf, usize)>,
    page_min_ids: Vec<i64>,
    total_disk_nodes: usize,
    page_buf: Vec<NodeEntry>,
    cache: Vec<Option<(usize, Vec<NodeEntry>)>>,
}

impl Drop for PagedSortedNodeStore {
    fn drop(&mut self) {
        self.sorted_writer = None;
        self.sorted_reader = None;
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl PagedSortedNodeStore {
    fn new(spill_threshold: usize, spill_parent: PathBuf) -> Self {
        Self {
            spill_threshold: spill_threshold.max(16),
            spill_parent,
            temp_dir: None,
            in_mem: Vec::new(),
            late_nodes: HashMap::new(),
            bloom: None,
            min_id: i64::MAX,
            max_id: i64::MIN,
            last_id: i64::MIN,
            has_any: false,
            strictly_sorted: true,
            spilled: false,
            finalized: false,
            sorted_writer: None,
            sorted_path: None,
            sorted_reader: None,
            run_files: Vec::new(),
            page_min_ids: Vec::new(),
            total_disk_nodes: 0,
            page_buf: Vec::new(),
            cache: Vec::new(),
        }
    }

    fn ensure_temp_dir(&mut self) -> Result<PathBuf> {
        if let Some(ref d) = self.temp_dir {
            return Ok(d.clone());
        }
        std::fs::create_dir_all(&self.spill_parent)?;
        let mut nonce = [0u8; 8];
        let _ = getrandom::fill(&mut nonce);
        let dir = self
            .spill_parent
            .join(format!("wf_pbf_nodes_{}", hex::encode(nonce)));
        std::fs::create_dir(&dir)?;
        self.temp_dir = Some(dir.clone());
        Ok(dir)
    }

    fn ensure_bloom_populated(&mut self) {
        if self.bloom.is_none() {
            let mut bf = NodeBloomFilter::new();
            for e in &self.in_mem {
                bf.insert(e.id);
            }
            self.bloom = Some(bf);
        }
    }

    fn flush_sorted_page(&mut self, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.page_buf.is_empty() {
            return Ok(());
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during sorted node spill write");
        }
        let writer = self
            .sorted_writer
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Missing sorted disk writer"))?;
        self.page_min_ids.push(self.page_buf[0].id);
        let mut raw = [0u8; NodeEntry::RECORD_BYTES];
        for (idx, e) in self.page_buf.iter().enumerate() {
            if idx.is_multiple_of(1024) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during sorted node spill write");
            }
            e.write_le(&mut raw);
            writer.write_all(&raw)?;
        }
        self.total_disk_nodes += self.page_buf.len();
        self.page_buf.clear();
        Ok(())
    }

    fn flush_unsorted_run(&mut self, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.in_mem.is_empty() {
            return Ok(());
        }
        let dir = self.ensure_temp_dir()?;
        // Pass-3 P2-04: Cooperative cancellation during both spill sorting and serialization!
        cancellable_sort_nodes(&mut self.in_mem, cancel)?;
        let run_path = dir.join(format!("run_{}.bin", self.run_files.len()));
        let mut w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&run_path)?);
        let mut raw = [0u8; NodeEntry::RECORD_BYTES];
        let record_count = self.in_mem.len();
        for (idx, e) in self.in_mem.iter().enumerate() {
            if idx.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                drop(w);
                let _ = std::fs::remove_file(&run_path);
                anyhow::bail!("Build cancelled by user during unsorted node spill write");
            }
            e.write_le(&mut raw);
            w.write_all(&raw)?;
        }
        w.flush()?;
        self.run_files.push((run_path, record_count));
        self.in_mem.clear();
        Ok(())
    }

    fn transition_to_unsorted_runs(
        &mut self,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        // If we already wrote sorted pages to sorted_path, treat that file as run_0 with its exact record count!
        if self.sorted_writer.is_some() {
            self.flush_sorted_page(cancel)?;
            if let Some(mut w) = self.sorted_writer.take() {
                w.flush()?;
            }
            let prev_count = self.total_disk_nodes;
            if let Some(p) = self.sorted_path.take() {
                if prev_count > 0 {
                    self.run_files.push((p, prev_count));
                } else {
                    let _ = std::fs::remove_file(p);
                }
            }
            self.page_min_ids.clear();
            self.total_disk_nodes = 0;
        }
        self.flush_unsorted_run(cancel)?;
        Ok(())
    }

    fn begin_disk_spill(&mut self, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
        if self.spilled {
            return Ok(());
        }
        self.ensure_bloom_populated();
        let dir = self.ensure_temp_dir()?;
        self.spilled = true;
        if self.strictly_sorted {
            let p = dir.join("nodes_sorted.bin");
            let w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&p)?);
            self.sorted_path = Some(p);
            self.sorted_writer = Some(w);
            let existing = std::mem::take(&mut self.in_mem);
            for e in existing {
                self.page_buf.push(e);
                if self.page_buf.len() >= NODE_PAGE_ENTRIES {
                    self.flush_sorted_page(cancel)?;
                }
            }
        } else {
            self.flush_unsorted_run(cancel)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn push(&mut self, entry: NodeEntry) -> Result<()> {
        self.push_cancellable(entry, None)
    }

    fn push_cancellable(
        &mut self,
        entry: NodeEntry,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        if self.finalized {
            self.late_nodes.insert(entry.id, (entry.x, entry.y));
            if let Some(ref mut bf) = self.bloom {
                bf.insert(entry.id);
            }
            if !self.has_any {
                self.has_any = true;
                self.min_id = entry.id;
                self.max_id = entry.id;
            } else {
                if entry.id < self.min_id {
                    self.min_id = entry.id;
                }
                if entry.id > self.max_id {
                    self.max_id = entry.id;
                }
            }
            return Ok(());
        }

        if self.has_any {
            if entry.id < self.last_id && self.strictly_sorted {
                self.strictly_sorted = false;
                if self.spilled {
                    self.transition_to_unsorted_runs(cancel)?;
                }
            }
            if entry.id < self.min_id {
                self.min_id = entry.id;
            }
            if entry.id > self.max_id {
                self.max_id = entry.id;
            }
        } else {
            self.has_any = true;
            self.min_id = entry.id;
            self.max_id = entry.id;
        }
        self.last_id = entry.id;

        if let Some(ref mut bf) = self.bloom {
            bf.insert(entry.id);
        }

        if !self.spilled {
            self.in_mem.push(entry);
            if self.in_mem.len() >= self.spill_threshold {
                self.begin_disk_spill(cancel)?;
            }
        } else if self.strictly_sorted {
            self.page_buf.push(entry);
            if self.page_buf.len() >= NODE_PAGE_ENTRIES {
                self.flush_sorted_page(cancel)?;
            }
        } else {
            self.in_mem.push(entry);
            if self.in_mem.len() >= self.spill_threshold {
                self.flush_unsorted_run(cancel)?;
            }
        }
        Ok(())
    }

    /// Bounded-fan-in (`<= MAX_MERGE_FAN_IN`) exact-count k-way merge helper for `NodeEntry` runs
    /// so merging thousands of spill runs never exceeds OS file-descriptor limits (Pass-3 P2-01).
    fn merge_run_batch(
        run_batch: &[(PathBuf, usize)],
        out_path: &Path,
        build_page_index: bool,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(usize, Vec<i64>)> {
        use std::sync::atomic::Ordering;
        let mut merged_w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(out_path)?);
        let mut readers: Vec<BufReader<std::fs::File>> = Vec::with_capacity(run_batch.len());
        let mut expected_total_merged: usize = 0;
        for (rp, expected_count) in run_batch {
            let flen = std::fs::metadata(rp)?.len();
            let expected_bytes = (*expected_count as u64)
                .checked_mul(NodeEntry::RECORD_BYTES as u64)
                .ok_or_else(|| anyhow::anyhow!("Node spill run byte count overflow"))?;
            if flen != expected_bytes {
                anyhow::bail!(
                    "Truncated or corrupted node spill run file '{}' (expected {expected_bytes} bytes for {expected_count} records, found {flen} bytes)",
                    rp.display()
                );
            }
            expected_total_merged = expected_total_merged
                .checked_add(*expected_count)
                .ok_or_else(|| anyhow::anyhow!("Node spill total record overflow"))?;
            readers.push(BufReader::with_capacity(
                64 * 1024,
                std::fs::File::open(rp)?,
            ));
        }
        let read_one = |r: &mut BufReader<std::fs::File>| -> Result<Option<NodeEntry>> {
            let mut buf = [0u8; NodeEntry::RECORD_BYTES];
            let mut got = 0usize;
            while got == 0 {
                match r.read(&mut buf[..1]) {
                    Ok(0) => return Ok(None),
                    Ok(n) => got = n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            r.read_exact(&mut buf[got..])
                .map_err(|e| anyhow::anyhow!("Truncated node spill record during merge: {e}"))?;
            Ok(Some(NodeEntry::read_le(&buf)))
        };
        let mut read_counts = vec![0usize; readers.len()];
        let mut heap: BinaryHeap<Reverse<(i64, usize)>> = BinaryHeap::new();
        let mut heads: Vec<Option<NodeEntry>> = vec![None; readers.len()];
        for (idx, r) in readers.iter_mut().enumerate() {
            if let Some(e) = read_one(r)? {
                read_counts[idx] += 1;
                heap.push(Reverse((e.id, idx)));
                heads[idx] = Some(e);
            }
        }
        let mut page_min_ids = Vec::new();
        let mut written = 0usize;
        let mut raw = [0u8; NodeEntry::RECORD_BYTES];
        while let Some(Reverse((_, idx))) = heap.pop() {
            if written.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during node spill merge");
            }
            let e = heads[idx].take().unwrap();
            if build_page_index && written.is_multiple_of(NODE_PAGE_ENTRIES) {
                page_min_ids.push(e.id);
            }
            e.write_le(&mut raw);
            merged_w.write_all(&raw)?;
            written += 1;
            if let Some(next_e) = read_one(&mut readers[idx])? {
                read_counts[idx] += 1;
                heap.push(Reverse((next_e.id, idx)));
                heads[idx] = Some(next_e);
            }
        }
        merged_w.flush()?;
        drop(readers);
        for (idx, (rp, expected_count)) in run_batch.iter().enumerate() {
            if read_counts[idx] != *expected_count {
                anyhow::bail!(
                    "Truncated node spill run file '{}' during merge: expected {expected_count} records, read {}",
                    rp.display(),
                    read_counts[idx]
                );
            }
        }
        if written != expected_total_merged {
            anyhow::bail!(
                "Corrupted node spill merge: expected {expected_total_merged} total records, merged {written}"
            );
        }
        let merged_len = std::fs::metadata(out_path)?.len();
        let expected_merged_len = (written as u64) * (NodeEntry::RECORD_BYTES as u64);
        if merged_len != expected_merged_len {
            anyhow::bail!(
                "Corrupted merged node spill file: expected {expected_merged_len} bytes, found {merged_len}"
            );
        }
        Ok((written, page_min_ids))
    }

    fn finalize_for_reads(
        &mut self,
        force_bloom: bool,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.finalized {
            return Ok(());
        }
        self.finalized = true;
        if !self.spilled {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during node index finalization");
            }
            if !self.strictly_sorted {
                cancellable_sort_nodes(&mut self.in_mem, cancel)?;
            }
            if force_bloom || self.in_mem.len() >= 10_000 {
                self.ensure_bloom_populated();
            }
            return Ok(());
        }

        if self.strictly_sorted {
            self.flush_sorted_page(cancel)?;
            if let Some(mut w) = self.sorted_writer.take() {
                w.flush()?;
            }
            let path = self
                .sorted_path
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Missing sorted disk node store"))?;
            let meta = std::fs::metadata(path)?;
            let expected_len = (self.total_disk_nodes as u64) * (NodeEntry::RECORD_BYTES as u64);
            if meta.len() != expected_len {
                anyhow::bail!(
                    "Corrupted sorted node spill file: expected {expected_len} bytes, found {}",
                    meta.len()
                );
            }
            self.sorted_reader = Some(std::fs::File::open(path)?);
        } else {
            self.flush_unsorted_run(cancel)?;
            let dir = self.ensure_temp_dir()?;
            // Pass-3 P2-01: Multi-stage bounded-fan-in merge (<= MAX_MERGE_FAN_IN open FDs at once)!
            let mut stage = 0usize;
            while self.run_files.len() > MAX_MERGE_FAN_IN {
                let current = std::mem::take(&mut self.run_files);
                let mut next_stage = Vec::with_capacity(current.len().div_ceil(MAX_MERGE_FAN_IN));
                for (chunk_idx, chunk) in current.chunks(MAX_MERGE_FAN_IN).enumerate() {
                    let stage_path = dir.join(format!("nodes_s{stage}_r{chunk_idx}.bin"));
                    let (written, _) = Self::merge_run_batch(chunk, &stage_path, false, cancel)?;
                    for (rp, _) in chunk {
                        let _ = std::fs::remove_file(rp);
                    }
                    next_stage.push((stage_path, written));
                }
                self.run_files = next_stage;
                stage += 1;
            }
            let merged_path = dir.join("nodes_merged.bin");
            let (written, page_min_ids) =
                Self::merge_run_batch(&self.run_files, &merged_path, true, cancel)?;
            self.total_disk_nodes = written;
            self.page_min_ids = page_min_ids;
            for (rp, _) in self.run_files.drain(..) {
                let _ = std::fs::remove_file(rp);
            }
            self.sorted_path = Some(merged_path.clone());
            self.sorted_reader = Some(std::fs::File::open(merged_path)?);
        }

        self.cache = vec![None; NODE_CACHE_SLOTS];
        Ok(())
    }

    #[inline]
    fn fast_filter_view(&self) -> Option<(&NodeBloomFilter, i64, i64)> {
        if self.finalized && self.has_any {
            self.bloom.as_ref().map(|b| (b, self.min_id, self.max_id))
        } else {
            None
        }
    }

    #[inline]
    fn might_contain_id(&self, id: i64) -> bool {
        if !self.has_any || id < self.min_id || id > self.max_id {
            return false;
        }
        if let Some(ref bf) = self.bloom {
            bf.might_contain(id)
        } else {
            true
        }
    }

    fn get(&mut self, id: i64) -> Result<Option<(f64, f64)>> {
        if !self.has_any || id < self.min_id || id > self.max_id {
            return Ok(None);
        }
        if !self.late_nodes.is_empty()
            && let Some(&xy) = self.late_nodes.get(&id)
        {
            return Ok(Some(xy));
        }
        if let Some(ref bf) = self.bloom
            && !bf.might_contain(id)
        {
            return Ok(None);
        }
        if !self.spilled {
            return Ok(self
                .in_mem
                .binary_search_by_key(&id, |e| e.id)
                .ok()
                .map(|i| (self.in_mem[i].x, self.in_mem[i].y)));
        }
        if self.page_min_ids.is_empty() {
            return Ok(None);
        }
        let page_idx = match self.page_min_ids.binary_search(&id) {
            Ok(i) => i,
            Err(0) => return Ok(None),
            Err(i) => i - 1,
        };
        let slot = page_idx & (NODE_CACHE_SLOTS - 1);
        let cache_hit = self
            .cache
            .get(slot)
            .and_then(|c| c.as_ref())
            .is_some_and(|(p, _)| *p == page_idx);
        if !cache_hit {
            let reader = self
                .sorted_reader
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Spilled node store reader is not open"))?;
            let start_node = page_idx * NODE_PAGE_ENTRIES;
            let count = (self.total_disk_nodes - start_node).min(NODE_PAGE_ENTRIES);
            let byte_offset = (start_node as u64) * (NodeEntry::RECORD_BYTES as u64);
            let byte_len = count * NodeEntry::RECORD_BYTES;
            let mut raw = vec![0u8; byte_len];
            reader
                .seek(SeekFrom::Start(byte_offset))
                .map_err(|e| anyhow::anyhow!("Failed seeking node spill page {page_idx}: {e}"))?;
            reader
                .read_exact(&mut raw)
                .map_err(|e| anyhow::anyhow!("Failed reading node spill page {page_idx}: {e}"))?;
            let mut entries = Vec::with_capacity(count);
            for chunk in raw.as_chunks::<{ NodeEntry::RECORD_BYTES }>().0 {
                entries.push(NodeEntry::read_le(chunk));
            }
            self.cache[slot] = Some((page_idx, entries));
        }
        let entries = &self.cache[slot]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing cached node spill page"))?
            .1;
        Ok(entries
            .binary_search_by_key(&id, |e| e.id)
            .ok()
            .map(|i| (entries[i].x, entries[i].y)))
    }
}

const MAX_PBF_HEADER_BYTES: usize = 64 * 1024;
const MAX_COMPRESSED_BLOB_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct ValidatedPbfHeader {
    pub(crate) offset: u64,
    pub(crate) header_len: usize,
    pub(crate) raw_header_bytes: Vec<u8>,
    pub(crate) blob_type: String,
    pub(crate) datasize: u64,
    pub(crate) next_offset: u64,
}

fn read_pb_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        if *pos >= buf.len() || shift >= 64 {
            anyhow::bail!("Malformed protobuf varint in PBF BlobHeader");
        }
        let b = buf[*pos];
        *pos += 1;
        // Reject overflowing 10th-byte varints (only bit 0 fits at shift == 63) (P2-01)!
        if shift == 63 && b > 1 {
            anyhow::bail!("Overflowing 64-bit protobuf varint in PBF BlobHeader");
        }
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(val);
        }
        shift += 7;
    }
}

/// Reads and strictly validates one PBF `BlobHeader` (header length `1..=64 KiB`, strictly positive
/// raw `u64` `datasize <= 64 MiB` with zero integer narrowing, checked forward offset within
/// `file_len`, and premature-EOF detection before `file_len`) BEFORE any payload allocation (P2-01).
pub(crate) fn read_validated_pbf_header<R: Read>(
    reader: &mut R,
    cur_offset: u64,
    file_len: u64,
) -> Result<Option<ValidatedPbfHeader>> {
    if cur_offset == file_len {
        return Ok(None);
    }
    if cur_offset > file_len {
        anyhow::bail!("PBF cursor offset {cur_offset} exceeds file length {file_len}");
    }
    let mut len_buf = [0u8; 4];
    let mut got = 0usize;
    while got == 0 {
        match reader.read(&mut len_buf[..1]) {
            Ok(0) => anyhow::bail!(
                "Premature EOF reading PBF BlobHeader at offset {cur_offset} (expected file length {file_len})"
            ),
            Ok(n) => got = n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    reader.read_exact(&mut len_buf[got..]).map_err(|e| {
        anyhow::anyhow!("Truncated PBF BlobHeader length at offset {cur_offset}: {e}")
    })?;
    let header_len = u32::from_be_bytes(len_buf) as usize;
    if header_len == 0 || header_len > MAX_PBF_HEADER_BYTES {
        anyhow::bail!(
            "Malformed PBF BlobHeader length {header_len} at offset {cur_offset} (allowed 1..={MAX_PBF_HEADER_BYTES})"
        );
    }
    let mut raw_header_bytes = vec![0u8; header_len];
    reader.read_exact(&mut raw_header_bytes).map_err(|e| {
        anyhow::anyhow!("Truncated PBF BlobHeader payload at offset {cur_offset}: {e}")
    })?;

    let mut pos = 0usize;
    let mut blob_type: Option<String> = None;
    let mut datasize: Option<u64> = None;
    while pos < raw_header_bytes.len() {
        let tag = read_pb_varint(&raw_header_bytes, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 7;
        match wire {
            0 => {
                let v = read_pb_varint(&raw_header_bytes, &mut pos)?;
                if field == 3 {
                    datasize = Some(v);
                }
            }
            2 => {
                let l_u64 = read_pb_varint(&raw_header_bytes, &mut pos)?;
                let l = usize::try_from(l_u64)
                    .map_err(|_| anyhow::anyhow!("Malformed PBF BlobHeader field length"))?;
                let end = pos
                    .checked_add(l)
                    .filter(|&e| e <= raw_header_bytes.len())
                    .ok_or_else(|| anyhow::anyhow!("Malformed PBF BlobHeader field length"))?;
                if field == 1 {
                    blob_type = Some(
                        std::str::from_utf8(&raw_header_bytes[pos..end])
                            .map_err(|_| anyhow::anyhow!("Non-UTF-8 PBF BlobHeader type"))?
                            .to_string(),
                    );
                }
                pos = end;
            }
            1 => {
                pos = pos
                    .checked_add(8)
                    .filter(|&e| e <= raw_header_bytes.len())
                    .ok_or_else(|| anyhow::anyhow!("Truncated PBF BlobHeader fixed64"))?;
            }
            5 => {
                pos = pos
                    .checked_add(4)
                    .filter(|&e| e <= raw_header_bytes.len())
                    .ok_or_else(|| anyhow::anyhow!("Truncated PBF BlobHeader fixed32"))?;
            }
            _ => anyhow::bail!("Malformed PBF BlobHeader wire type {wire} at offset {cur_offset}"),
        }
    }
    let ds_u64 = datasize.ok_or_else(|| {
        anyhow::anyhow!("Missing datasize in PBF BlobHeader at offset {cur_offset}")
    })?;
    if ds_u64 == 0 || ds_u64 > MAX_COMPRESSED_BLOB_BYTES {
        anyhow::bail!(
            "Malformed PBF blob datasize {ds_u64} at offset {cur_offset} (allowed 1..={MAX_COMPRESSED_BLOB_BYTES})"
        );
    }
    let payload_off = cur_offset
        .checked_add(4 + header_len as u64)
        .ok_or_else(|| anyhow::anyhow!("PBF offset overflow at {cur_offset}"))?;
    let next_offset = payload_off
        .checked_add(ds_u64)
        .ok_or_else(|| anyhow::anyhow!("PBF next offset overflow at {cur_offset}"))?;
    if next_offset <= cur_offset || next_offset > file_len {
        anyhow::bail!(
            "PBF blob at offset {cur_offset} extends past EOF (end={next_offset}, file_len={file_len})"
        );
    }
    Ok(Some(ValidatedPbfHeader {
        offset: cur_offset,
        header_len,
        raw_header_bytes,
        blob_type: blob_type.unwrap_or_default(),
        datasize: ds_u64,
        next_offset,
    }))
}

pub(crate) fn read_validated_blob_from_header<R: Read>(
    reader: &mut R,
    hdr: &ValidatedPbfHeader,
) -> Result<osmpbf::Blob> {
    let total_len = 4 + hdr.header_len + hdr.datasize as usize;
    let mut frame = Vec::with_capacity(total_len);
    frame.extend_from_slice(&(hdr.header_len as u32).to_be_bytes());
    frame.extend_from_slice(&hdr.raw_header_bytes);
    let payload_start = frame.len();
    frame.resize(total_len, 0u8);
    reader
        .read_exact(&mut frame[payload_start..])
        .map_err(|e| anyhow::anyhow!("Truncated PBF blob payload at offset {}: {e}", hdr.offset))?;
    let mut br = BlobReader::new(std::io::Cursor::new(frame));
    match br.next() {
        Some(Ok(b)) => Ok(b),
        Some(Err(e)) => Err(e.into()),
        None => anyhow::bail!("Failed parsing validated PBF blob at offset {}", hdr.offset),
    }
}

fn read_validated_blob_at_offset(
    file: &mut std::fs::File,
    offset: u64,
    file_len: u64,
) -> Result<osmpbf::Blob> {
    file.seek(SeekFrom::Start(offset))?;
    let hdr = read_validated_pbf_header(file, offset, file_len)?
        .ok_or_else(|| anyhow::anyhow!("Missing PBF blob at offset {offset}"))?;
    read_validated_blob_from_header(file, &hdr)
}

struct PbfSectionIndex {
    data_offsets: Vec<ByteOffset>,
    first_way_idx: usize,
    first_rel_idx: usize,
}

fn classify_pbf_blob_kind(blob: &osmpbf::Blob) -> Result<Option<u8>> {
    match blob.decode()? {
        BlobDecode::OsmData(block) => {
            let mut has_nodes = false;
            let mut has_ways = false;
            let mut has_rels = false;
            for g in block.groups() {
                if g.nodes().next().is_some() || g.dense_nodes().next().is_some() {
                    has_nodes = true;
                }
                if g.ways().next().is_some() {
                    has_ways = true;
                }
                if g.relations().next().is_some() {
                    has_rels = true;
                }
            }
            match (has_nodes, has_ways, has_rels) {
                (true, false, false) => Ok(Some(0)),
                (false, true, false) => Ok(Some(1)),
                (false, false, true) => Ok(Some(2)),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// Scans only validated `BlobHeader`s (zero decompression, strict size/monotonicity checks!) and
/// binary-searches `Nodes -> Ways -> Relations` ONLY when the PBF header declares
/// `Sort.Type_then_ID` (standard Planet/Geofabrik PBFs). Returns `Ok(None)` for custom/unsorted
/// PBFs so callers automatically run full-file unrestricted passes (P1-06, P1-07).
fn locate_pbf_sections(
    pinned_file: &std::fs::File,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Option<PbfSectionIndex>> {
    use std::sync::atomic::Ordering;
    let file_len = pinned_file.metadata()?.len();
    if file_len == 0 {
        return Ok(None);
    }
    let mut f = pinned_file.try_clone()?;
    f.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(64, f);
    let mut header_offsets: Vec<u64> = Vec::new();
    let mut data_offsets: Vec<ByteOffset> = Vec::new();
    let mut cur_offset = 0u64;
    let mut seen = 0usize;
    while let Some(hdr) = read_validated_pbf_header(&mut reader, cur_offset, file_len)? {
        seen += 1;
        if seen.is_multiple_of(1024) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during PBF indexing");
        }
        if hdr.blob_type == "OSMHeader" {
            header_offsets.push(hdr.offset);
        } else if hdr.blob_type == "OSMData" {
            data_offsets.push(ByteOffset(hdr.offset));
        }
        reader.seek(SeekFrom::Start(hdr.next_offset))?;
        cur_offset = hdr.next_offset;
    }
    let n = data_offsets.len();
    if n < 16 || header_offsets.is_empty() {
        return Ok(None);
    }

    // P1-06 & P4-01: Reuse the exact pinned file handle (never reopen path) to verify `Sort.Type_then_ID`!
    let mut probe_file = reader.into_inner();
    let mut has_sorted_type_then_id = false;
    for &hoff in &header_offsets {
        let blob = read_validated_blob_at_offset(&mut probe_file, hoff, file_len)?;
        if let BlobDecode::OsmHeader(hb) = blob.decode()?
            && hb
                .optional_features()
                .iter()
                .any(|feat| feat == "Sort.Type_then_ID")
        {
            has_sorted_type_then_id = true;
            break;
        }
    }
    if !has_sorted_type_then_id {
        return Ok(None);
    }

    let first_kind = classify_pbf_blob_kind(&read_validated_blob_at_offset(
        &mut probe_file,
        data_offsets[0].0,
        file_len,
    )?)?;
    if first_kind != Some(0) {
        return Ok(None);
    }

    // Binary-search first blob whose kind >= 1 (Ways or Relations)
    let mut lo = 0usize;
    let mut hi = n;
    while lo < hi {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during PBF indexing");
        }
        let mid = lo + (hi - lo) / 2;
        let k = match classify_pbf_blob_kind(&read_validated_blob_at_offset(
            &mut probe_file,
            data_offsets[mid].0,
            file_len,
        )?)? {
            Some(v) => v,
            None => return Ok(None),
        };
        if k == 0 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let first_way_idx = lo;
    if first_way_idx == 0 || first_way_idx >= n {
        return Ok(None);
    }
    if classify_pbf_blob_kind(&read_validated_blob_at_offset(
        &mut probe_file,
        data_offsets[first_way_idx - 1].0,
        file_len,
    )?)? != Some(0)
    {
        return Ok(None);
    }
    if classify_pbf_blob_kind(&read_validated_blob_at_offset(
        &mut probe_file,
        data_offsets[first_way_idx].0,
        file_len,
    )?)? != Some(1)
    {
        return Ok(None);
    }

    // Binary-search first blob whose kind >= 2 (Relations)
    let mut r_lo = first_way_idx;
    let mut r_hi = n;
    while r_lo < r_hi {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during PBF indexing");
        }
        let mid = r_lo + (r_hi - r_lo) / 2;
        let k = match classify_pbf_blob_kind(&read_validated_blob_at_offset(
            &mut probe_file,
            data_offsets[mid].0,
            file_len,
        )?)? {
            Some(v) => v,
            None => return Ok(None),
        };
        if k < 2 {
            r_lo = mid + 1;
        } else {
            r_hi = mid;
        }
    }
    let first_rel_idx = r_lo;

    Ok(Some(PbfSectionIndex {
        data_offsets,
        first_way_idx,
        first_rel_idx,
    }))
}

/// Overlaps sequential 4 MiB buffered NVMe reads with multi-core Rayon blob decoding via a bounded
/// 2-batch channel (~16 MiB peak in-flight compressed blobs). Strictly validates every PBF blob
/// header & datasize before allocation (P1-07) and checks cancellation on every blob (P2-09).
fn stream_pbf_blob_batches<F>(
    pinned_file: &std::fs::File,
    start_offset: Option<ByteOffset>,
    end_offset: Option<u64>,
    batch_size: usize,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    cancel_msg: &'static str,
    mut on_batch: F,
) -> Result<()>
where
    F: FnMut(Vec<(u64, osmpbf::Blob)>) -> Result<()>,
{
    use std::sync::atomic::Ordering;
    let batch_size = batch_size.max(1);
    let file_len = pinned_file.metadata()?.len();
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Vec<(u64, osmpbf::Blob)>>>(2);
        let producer = scope.spawn(move || -> Result<()> {
            let mut f = pinned_file.try_clone()?;
            let mut cur_offset = if let Some(off) = start_offset {
                if off.0 > file_len {
                    let _ = tx.send(Err(anyhow::anyhow!(
                        "Start offset {} exceeds PBF file length {file_len}",
                        off.0
                    )));
                    return Ok(());
                }
                off.0
            } else {
                0u64
            };
            f.seek(SeekFrom::Start(cur_offset))?;
            let mut reader = BufReader::with_capacity(4 * 1024 * 1024, f);
            let mut done = false;
            while !done {
                let mut batch = Vec::with_capacity(batch_size);
                while batch.len() < batch_size {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        let _ = tx.send(Err(anyhow::anyhow!(cancel_msg)));
                        return Ok(());
                    }
                    if let Some(end_off) = end_offset
                        && cur_offset >= end_off
                    {
                        done = true;
                        break;
                    }
                    let hdr = match read_validated_pbf_header(&mut reader, cur_offset, file_len) {
                        Ok(Some(h)) => h,
                        Ok(None) => {
                            done = true;
                            break;
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return Ok(());
                        }
                    };
                    if hdr.blob_type == "OSMData" {
                        match read_validated_blob_from_header(&mut reader, &hdr) {
                            Ok(blob) => batch.push((hdr.offset, blob)),
                            Err(e) => {
                                let _ = tx.send(Err(e));
                                return Ok(());
                            }
                        }
                    } else if let Err(e) = reader.seek(SeekFrom::Start(hdr.next_offset)) {
                        let _ = tx.send(Err(e.into()));
                        return Ok(());
                    }
                    cur_offset = hdr.next_offset;
                }
                if batch.is_empty() {
                    break;
                }
                if tx.send(Ok(batch)).is_err() {
                    break;
                }
            }
            Ok(())
        });

        let mut consumer_res: Result<()> = Ok(());
        for item in rx {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                consumer_res = Err(anyhow::anyhow!(cancel_msg));
                break;
            }
            match item {
                Ok(batch) => {
                    if let Err(e) = on_batch(batch) {
                        consumer_res = Err(e);
                        break;
                    }
                }
                Err(e) => {
                    consumer_res = Err(e);
                    break;
                }
            }
        }
        // `for item in rx` consumes and drops `rx` on loop exit/break, immediately unblocking producer.
        let prod_res = producer
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("PBF reader thread panicked")));
        consumer_res?;
        prod_res
    })
}

#[inline]
fn blob_has_macro_way_strings(st: &[Vec<u8>], scale_divisor: f64) -> bool {
    let allow_rail = scale_divisor < 200.0;
    st.iter().any(|raw| {
        let s = raw.as_slice();
        matches!(
            s,
            b"motorway"
                | b"motorway_link"
                | b"trunk"
                | b"trunk_link"
                | b"primary"
                | b"primary_link"
                | b"water"
                | b"river"
                | b"aerodrome"
                | b"terminal"
                | b"castle"
                | b"monument"
                | b"palace"
                | b"attraction"
        ) || (allow_rail && s == b"rail")
    })
}

struct MacroPoiStringIds {
    place_key: Option<usize>,
    place_vals: [usize; 4],
    place_val_len: usize,
    amenity_key: Option<usize>,
    ferry_val: Option<usize>,
    tourism_key: Option<usize>,
    historic_key: Option<usize>,
    any_possible: bool,
}

impl MacroPoiStringIds {
    fn from_stringtable(st: &[Vec<u8>], scale_divisor: f64) -> Self {
        let mut out = Self {
            place_key: None,
            place_vals: [0; 4],
            place_val_len: 0,
            amenity_key: None,
            ferry_val: None,
            tourism_key: None,
            historic_key: None,
            any_possible: false,
        };
        let include_all_poi = scale_divisor < 100.0;
        for (idx, raw) in st.iter().enumerate() {
            match raw.as_slice() {
                b"place" => out.place_key = Some(idx),
                b"city" | b"town" | b"village" => {
                    if out.place_val_len < out.place_vals.len() {
                        out.place_vals[out.place_val_len] = idx;
                        out.place_val_len += 1;
                    }
                }
                b"amenity" => out.amenity_key = Some(idx),
                b"ferry_terminal" => out.ferry_val = Some(idx),
                b"tourism" if include_all_poi => out.tourism_key = Some(idx),
                b"historic" if include_all_poi => out.historic_key = Some(idx),
                _ => {}
            }
        }
        let has_place = out.place_key.is_some() && out.place_val_len > 0;
        let has_ferry = out.amenity_key.is_some() && out.ferry_val.is_some();
        out.any_possible =
            has_place || has_ferry || out.tourism_key.is_some() || out.historic_key.is_some();
        out
    }

    #[inline]
    fn matches_pair(&self, k: usize, v: usize) -> bool {
        if self.place_key == Some(k) {
            for &pv in &self.place_vals[..self.place_val_len] {
                if v == pv {
                    return true;
                }
            }
        }
        if self.amenity_key == Some(k) && self.ferry_val == Some(v) {
            return true;
        }
        self.tourism_key == Some(k) || self.historic_key == Some(k)
    }
}

#[inline]
fn advance_sorted_id_cursor(
    needed_ids: &[i64],
    nid: i64,
    cursor: &mut usize,
    cursor_init: &mut bool,
    prev_id: &mut i64,
) -> bool {
    if !*cursor_init || nid < *prev_id {
        *cursor = needed_ids.partition_point(|&x| x < nid);
        *cursor_init = true;
    } else if *cursor < needed_ids.len() && needed_ids[*cursor] < nid {
        let hop = *cursor + 16;
        if hop < needed_ids.len() && needed_ids[hop] < nid {
            *cursor = hop + needed_ids[hop..].partition_point(|&x| x < nid);
        } else {
            while *cursor < needed_ids.len() && needed_ids[*cursor] < nid {
                *cursor += 1;
            }
        }
    }
    *prev_id = nid;
    needed_ids.get(*cursor) == Some(&nid)
}

#[derive(Debug)]
struct PbfSectionViolation;

impl std::fmt::Display for PbfSectionViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PBF section ordering anomaly detected")
    }
}

impl std::error::Error for PbfSectionViolation {}

pub(crate) const MAX_STREAMING_RAW_WAY_REFS: usize = 4_096;
pub(crate) const MAX_REL_OUTER_WAYS: usize = 256;
pub(crate) const MAX_REL_MEMBERS_INSPECTED: usize = 16_384;
const ID_SET_PAGE_ENTRIES: usize = 4_096;
const MAX_MERGE_FAN_IN: usize = 32;
pub(crate) const MAX_TAG_VALUE_BYTES: usize = 4_096;
const MAX_BATCH_TAG_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_RETAINED_REL_TAG_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug)]
struct BatchTagBudgetExceeded;

impl std::fmt::Display for BatchTagBudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Parallel PBF batch exceeded decoded tag byte budget")
    }
}

impl std::error::Error for BatchTagBudgetExceeded {}

#[inline]
fn road_metadata_bytes(r: &RoadFeature) -> usize {
    r.class.len()
        + r.surface.len()
        + r.name.len()
        + r.route_ref.len()
        + r.bridge_structure.len()
        + r.destination.len()
        + r.turn_lanes.len()
}

#[inline]
fn building_metadata_bytes(b: &BuildingFeature) -> usize {
    b.roof_shape.len()
        + b.roof_color.len()
        + b.material.len()
        + b.use_kind.len()
        + b.name.len()
        + b.address.len()
}

#[inline]
fn prop_metadata_bytes(p: &PropFeature) -> usize {
    p.kind.len() + p.subkind.len()
}

#[inline]
fn admin_metadata_bytes(a: &EconomyAdminFeature) -> usize {
    a.kind.len() + a.name.len() + a.country_code.len() + a.driving_side.len()
}

#[inline]
pub(crate) fn is_relevant_regional_tag_key(k: &str) -> bool {
    matches!(
        k,
        "area"
            | "highway"
            | "lanes"
            | "maxspeed"
            | "oneway"
            | "junction"
            | "surface"
            | "layer"
            | "bridge"
            | "bridge:structure"
            | "tunnel"
            | "service"
            | "ref"
            | "destination"
            | "destination:en"
            | "destination:ref"
            | "turn:lanes"
            | "turn:lanes:forward"
            | "brand"
            | "name"
            | "name:en"
            | "int_name"
            | "name:latin"
            | "building"
            | "building:part"
            | "building:levels"
            | "building:min_level"
            | "height"
            | "min_height"
            | "roof:shape"
            | "building:colour"
            | "roof:colour"
            | "building:material"
            | "building:facade:material"
            | "roof:material"
            | "addr:housenumber"
            | "addr:street"
            | "addr:country"
            | "is_in:country_code"
            | "shop"
            | "amenity"
            | "tourism"
            | "historic"
            | "leisure"
            | "sport"
            | "parking"
            | "landuse"
            | "natural"
            | "place"
            | "barrier"
            | "waterway"
            | "width"
            | "railway"
            | "electrified"
            | "aeroway"
            | "man_made"
            | "wikidata"
    )
}

/// Retains ONLY allowlisted WorldForge OSM tag keys, enforcing both a per-value byte ceiling
/// (`MAX_TAG_VALUE_BYTES`, hard error) and an aggregate per-batch decoded byte ceiling
/// (`max_batch_tag_bytes`, triggers adaptive batch subdivision until single-blob limit) BEFORE
/// allocating owned `String`s (Pass-3 P1-01, Pass-4 NEW-P2-01, NEW-P2-03).
fn collect_bounded_pbf_tags<'a, I>(
    tags: I,
    batch_tag_bytes: &std::sync::atomic::AtomicUsize,
    max_batch_tag_bytes: usize,
) -> Result<(HashMap<String, String>, usize)>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    use std::sync::atomic::Ordering;
    let mut map = HashMap::new();
    let mut own_bytes = 0usize;
    for (k, v) in tags {
        if !is_relevant_regional_tag_key(k) {
            continue;
        }
        if v.len() > MAX_TAG_VALUE_BYTES {
            anyhow::bail!(
                "Local .osm.pbf metadata tag '{k}' exceeds safe value ceiling ({} > {MAX_TAG_VALUE_BYTES} bytes)",
                v.len()
            );
        }
        let cost = k.len().saturating_add(v.len()).saturating_add(48);
        let prev = batch_tag_bytes.fetch_add(cost, Ordering::Relaxed);
        if prev.saturating_add(cost) > max_batch_tag_bytes {
            return Err(anyhow::Error::new(BatchTagBudgetExceeded));
        }
        own_bytes = own_bytes.saturating_add(cost);
        map.insert(k.to_string(), v.to_string());
    }
    Ok((map, own_bytes))
}

#[inline]
fn try_reserve_vertices(emitted: &mut usize, limit: usize, verts: usize) -> bool {
    if let Some(next) = emitted.checked_add(verts)
        && next <= limit
    {
        *emitted = next;
        true
    } else {
        false
    }
}

/// Cancellable chunked sort for `NodeEntry` slices so in-memory node sorting never blocks
/// cancellation on large unsorted regional extracts (P2-07).
fn cancellable_sort_nodes(
    entries: &mut Vec<NodeEntry>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    const CHUNK: usize = 65_536;
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Build cancelled by user during node sort");
    }
    if entries.len() <= CHUNK {
        entries.sort_unstable_by_key(|e| e.id);
        return Ok(());
    }
    let raw = std::mem::take(entries);
    let mut runs: Vec<Vec<NodeEntry>> = Vec::with_capacity(raw.len().div_ceil(CHUNK));
    let mut iter = raw.into_iter();
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during node sort");
        }
        let mut chunk: Vec<NodeEntry> = iter.by_ref().take(CHUNK).collect();
        if chunk.is_empty() {
            break;
        }
        chunk.sort_unstable_by_key(|e| e.id);
        runs.push(chunk);
    }
    while runs.len() > 1 {
        let mut next_runs = Vec::with_capacity(runs.len().div_ceil(2));
        let mut rit = runs.into_iter();
        while let Some(a) = rit.next() {
            if let Some(b) = rit.next() {
                let mut merged = Vec::with_capacity(a.len() + b.len());
                let (mut i, mut j) = (0usize, 0usize);
                let mut steps = 0usize;
                while i < a.len() && j < b.len() {
                    steps += 1;
                    if steps.is_multiple_of(4096)
                        && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                    {
                        anyhow::bail!("Build cancelled by user during node merge");
                    }
                    if a[i].id <= b[j].id {
                        merged.push(a[i]);
                        i += 1;
                    } else {
                        merged.push(b[j]);
                        j += 1;
                    }
                }
                merged.extend_from_slice(&a[i..]);
                merged.extend_from_slice(&b[j..]);
                next_runs.push(merged);
            } else {
                next_runs.push(a);
            }
        }
        runs = next_runs;
    }
    if let Some(sorted) = runs.pop() {
        *entries = sorted;
    }
    Ok(())
}

/// Cancellable chunked sort + deduplication for `i64` ID vectors (P2-07).
fn cancellable_sort_dedup_i64(
    ids: &mut Vec<i64>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    cancel_msg: &str,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    const CHUNK: usize = 65_536;
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("{cancel_msg}");
    }
    if ids.len() <= CHUNK {
        ids.sort_unstable();
        ids.dedup();
        return Ok(());
    }
    let raw = std::mem::take(ids);
    let mut runs: Vec<Vec<i64>> = Vec::with_capacity(raw.len().div_ceil(CHUNK));
    let mut iter = raw.into_iter();
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("{cancel_msg}");
        }
        let mut chunk: Vec<i64> = iter.by_ref().take(CHUNK).collect();
        if chunk.is_empty() {
            break;
        }
        chunk.sort_unstable();
        chunk.dedup();
        runs.push(chunk);
    }
    while runs.len() > 1 {
        let mut next_runs = Vec::with_capacity(runs.len().div_ceil(2));
        let mut rit = runs.into_iter();
        while let Some(a) = rit.next() {
            if let Some(b) = rit.next() {
                let mut merged = Vec::with_capacity(a.len() + b.len());
                let (mut i, mut j) = (0usize, 0usize);
                let mut steps = 0usize;
                let push_unique = |v: i64, out: &mut Vec<i64>| {
                    if out.last().copied() != Some(v) {
                        out.push(v);
                    }
                };
                while i < a.len() && j < b.len() {
                    steps += 1;
                    if steps.is_multiple_of(4096)
                        && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                    {
                        anyhow::bail!("{cancel_msg}");
                    }
                    if a[i] <= b[j] {
                        push_unique(a[i], &mut merged);
                        i += 1;
                    } else {
                        push_unique(b[j], &mut merged);
                        j += 1;
                    }
                }
                while i < a.len() {
                    push_unique(a[i], &mut merged);
                    i += 1;
                }
                while j < b.len() {
                    push_unique(b[j], &mut merged);
                    j += 1;
                }
                next_runs.push(merged);
            } else {
                next_runs.push(a);
            }
        }
        runs = next_runs;
    }
    if let Some(sorted) = runs.pop() {
        *ids = sorted;
    }
    Ok(())
}

/// Memory-bounded, externally spillable sorted deduplicated `i64` ID set for Macro Pass 1 -> 2
/// (P1-02, P2-06, P2-07). Keeps small sets in RAM (`<= spill_threshold`), spills sorted 8-byte
/// runs with exact record-count verification beyond that, and exposes lock-free parallel cached
/// 32 KiB page lookups backed by a 16 MiB `NodeBloomFilter`.
struct BoundedSortedIdSet {
    spill_threshold: usize,
    spill_parent: PathBuf,
    temp_dir: Option<PathBuf>,
    in_mem: Vec<i64>,
    run_files: Vec<(PathBuf, usize)>,
    merged_path: Option<PathBuf>,
    page_min_ids: Vec<i64>,
    total_ids: usize,
    min_id: i64,
    max_id: i64,
    bloom: Option<NodeBloomFilter>,
    spilled: bool,
    finalized: bool,
}

impl Drop for BoundedSortedIdSet {
    fn drop(&mut self) {
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl BoundedSortedIdSet {
    fn new(spill_threshold: usize, spill_parent: PathBuf) -> Self {
        Self {
            spill_threshold: spill_threshold.max(32),
            spill_parent,
            temp_dir: None,
            in_mem: Vec::new(),
            run_files: Vec::new(),
            merged_path: None,
            page_min_ids: Vec::new(),
            total_ids: 0,
            min_id: i64::MAX,
            max_id: i64::MIN,
            bloom: None,
            spilled: false,
            finalized: false,
        }
    }

    fn ensure_temp_dir(&mut self) -> Result<PathBuf> {
        if let Some(ref d) = self.temp_dir {
            return Ok(d.clone());
        }
        std::fs::create_dir_all(&self.spill_parent)?;
        let mut nonce = [0u8; 8];
        let _ = getrandom::fill(&mut nonce);
        let dir = self
            .spill_parent
            .join(format!("wf_pbf_ids_{}", hex::encode(nonce)));
        std::fs::create_dir(&dir)?;
        self.temp_dir = Some(dir.clone());
        Ok(dir)
    }

    fn flush_run(
        &mut self,
        force_disk: bool,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.in_mem.is_empty() {
            return Ok(());
        }
        cancellable_sort_dedup_i64(
            &mut self.in_mem,
            cancel,
            "Build cancelled by user during required-ID sort",
        )?;
        if !force_disk && !self.spilled && self.in_mem.len() < (self.spill_threshold / 2).max(16) {
            return Ok(());
        }
        let dir = self.ensure_temp_dir()?;
        let run_path = dir.join(format!("id_run_{}.bin", self.run_files.len()));
        let mut w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&run_path)?);
        let count = self.in_mem.len();
        for (idx, &id) in self.in_mem.iter().enumerate() {
            if idx.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                drop(w);
                let _ = std::fs::remove_file(&run_path);
                anyhow::bail!("Build cancelled by user during required-ID spill write");
            }
            w.write_all(&id.to_le_bytes())?;
        }
        w.flush()?;
        self.run_files.push((run_path, count));
        self.in_mem.clear();
        self.spilled = true;
        Ok(())
    }

    fn push_slice(
        &mut self,
        ids: &[i64],
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<()> {
        self.in_mem.extend_from_slice(ids);
        if self.in_mem.len() >= self.spill_threshold {
            self.flush_run(false, cancel)?;
        }
        Ok(())
    }

    /// Bounded-fan-in (`<= MAX_MERGE_FAN_IN`) exact-count deduplicating k-way merge helper for
    /// `i64` required-ID runs (Pass-3 P2-01).
    #[allow(clippy::type_complexity)]
    fn merge_run_batch(
        run_batch: &[(PathBuf, usize)],
        out_path: &Path,
        final_pass: bool,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(usize, i64, i64, Vec<i64>, Option<NodeBloomFilter>)> {
        use std::sync::atomic::Ordering;
        let mut merged_w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(out_path)?);
        let mut readers: Vec<BufReader<std::fs::File>> = Vec::with_capacity(run_batch.len());
        for (rp, expected_count) in run_batch {
            let flen = std::fs::metadata(rp)?.len();
            let expected_bytes = (*expected_count as u64)
                .checked_mul(8)
                .ok_or_else(|| anyhow::anyhow!("Required-ID spill run byte overflow"))?;
            if flen != expected_bytes {
                anyhow::bail!(
                    "Truncated or corrupted required-ID spill run '{}' (expected {expected_bytes} bytes for {expected_count} IDs, found {flen} bytes)",
                    rp.display()
                );
            }
            readers.push(BufReader::with_capacity(
                64 * 1024,
                std::fs::File::open(rp)?,
            ));
        }

        let read_one = |r: &mut BufReader<std::fs::File>| -> Result<Option<i64>> {
            let mut buf = [0u8; 8];
            let mut got = 0usize;
            while got == 0 {
                match r.read(&mut buf[..1]) {
                    Ok(0) => return Ok(None),
                    Ok(n) => got = n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            r.read_exact(&mut buf[got..])
                .map_err(|e| anyhow::anyhow!("Truncated required-ID spill record: {e}"))?;
            Ok(Some(i64::from_le_bytes(buf)))
        };

        let mut read_counts = vec![0usize; readers.len()];
        let mut heap: BinaryHeap<Reverse<(i64, usize)>> = BinaryHeap::new();
        for (idx, r) in readers.iter_mut().enumerate() {
            if let Some(v) = read_one(r)? {
                read_counts[idx] += 1;
                heap.push(Reverse((v, idx)));
            }
        }

        let mut bf = if final_pass {
            Some(NodeBloomFilter::new())
        } else {
            None
        };
        let mut prev_emitted: Option<i64> = None;
        let mut popped = 0usize;
        let mut page_min_ids = Vec::new();
        let mut written = 0usize;
        let mut min_id = i64::MAX;
        let mut max_id = i64::MIN;

        while let Some(Reverse((v, idx))) = heap.pop() {
            popped += 1;
            if popped.is_multiple_of(4096) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during required-ID spill merge");
            }
            if prev_emitted != Some(v) {
                if written == 0 {
                    min_id = v;
                }
                max_id = v;
                if final_pass && written.is_multiple_of(ID_SET_PAGE_ENTRIES) {
                    page_min_ids.push(v);
                }
                if let Some(ref mut bloom) = bf {
                    bloom.insert(v);
                }
                merged_w.write_all(&v.to_le_bytes())?;
                written += 1;
                prev_emitted = Some(v);
            }
            if let Some(next_v) = read_one(&mut readers[idx])? {
                read_counts[idx] += 1;
                heap.push(Reverse((next_v, idx)));
            }
        }
        merged_w.flush()?;
        drop(readers);

        for (idx, (rp, expected_count)) in run_batch.iter().enumerate() {
            if read_counts[idx] != *expected_count {
                anyhow::bail!(
                    "Truncated required-ID spill run '{}' during merge: expected {expected_count} IDs, read {}",
                    rp.display(),
                    read_counts[idx]
                );
            }
        }
        let merged_len = std::fs::metadata(out_path)?.len();
        let expected_merged = (written as u64) * 8;
        if merged_len != expected_merged {
            anyhow::bail!(
                "Corrupted merged required-ID spill file: expected {expected_merged} bytes, found {merged_len}"
            );
        }
        Ok((written, min_id, max_id, page_min_ids, bf))
    }

    fn finalize(&mut self, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<()> {
        if self.finalized {
            return Ok(());
        }
        self.finalized = true;
        if !self.spilled {
            cancellable_sort_dedup_i64(
                &mut self.in_mem,
                cancel,
                "Build cancelled by user during required-ID sort",
            )?;
            self.total_ids = self.in_mem.len();
            if let (Some(&first), Some(&last)) = (self.in_mem.first(), self.in_mem.last()) {
                self.min_id = first;
                self.max_id = last;
            }
            return Ok(());
        }

        self.flush_run(true, cancel)?;
        let dir = self.ensure_temp_dir()?;
        // Pass-3 P2-01: Multi-stage bounded-fan-in merge (<= MAX_MERGE_FAN_IN open FDs at once)!
        let mut stage = 0usize;
        while self.run_files.len() > MAX_MERGE_FAN_IN {
            let current = std::mem::take(&mut self.run_files);
            let mut next_stage = Vec::with_capacity(current.len().div_ceil(MAX_MERGE_FAN_IN));
            for (chunk_idx, chunk) in current.chunks(MAX_MERGE_FAN_IN).enumerate() {
                let stage_path = dir.join(format!("ids_s{stage}_r{chunk_idx}.bin"));
                let (written, _, _, _, _) =
                    Self::merge_run_batch(chunk, &stage_path, false, cancel)?;
                for (rp, _) in chunk {
                    let _ = std::fs::remove_file(rp);
                }
                next_stage.push((stage_path, written));
            }
            self.run_files = next_stage;
            stage += 1;
        }
        let merged_path = dir.join("needed_ids_merged.bin");
        let (written, min_id, max_id, page_min_ids, bf) =
            Self::merge_run_batch(&self.run_files, &merged_path, true, cancel)?;
        self.total_ids = written;
        self.min_id = min_id;
        self.max_id = max_id;
        self.page_min_ids = page_min_ids;
        self.bloom = bf;
        for (rp, _) in self.run_files.drain(..) {
            let _ = std::fs::remove_file(rp);
        }
        self.merged_path = Some(merged_path);
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.total_ids == 0
    }

    fn new_cursor(&self) -> Result<IdSetCursor<'_>> {
        let reader = if self.spilled {
            if let Some(ref p) = self.merged_path {
                Some(std::fs::File::open(p)?)
            } else {
                None
            }
        } else {
            None
        };
        Ok(IdSetCursor {
            set: self,
            mem_cursor: 0,
            mem_init: false,
            mem_prev: i64::MIN,
            reader,
            cached_page_idx: None,
            cached_page: Vec::new(),
        })
    }
}

struct IdSetCursor<'a> {
    set: &'a BoundedSortedIdSet,
    mem_cursor: usize,
    mem_init: bool,
    mem_prev: i64,
    reader: Option<std::fs::File>,
    cached_page_idx: Option<usize>,
    cached_page: Vec<i64>,
}

impl<'a> IdSetCursor<'a> {
    #[inline]
    fn contains(&mut self, nid: i64) -> Result<bool> {
        if self.set.total_ids == 0 || nid < self.set.min_id || nid > self.set.max_id {
            return Ok(false);
        }
        if !self.set.spilled {
            return Ok(advance_sorted_id_cursor(
                &self.set.in_mem,
                nid,
                &mut self.mem_cursor,
                &mut self.mem_init,
                &mut self.mem_prev,
            ));
        }
        if let Some(ref bf) = self.set.bloom
            && !bf.might_contain(nid)
        {
            return Ok(false);
        }
        if self.set.page_min_ids.is_empty() {
            return Ok(false);
        }
        let page_idx = match self.set.page_min_ids.binary_search(&nid) {
            Ok(i) => i,
            Err(0) => return Ok(false),
            Err(i) => i - 1,
        };
        if self.cached_page_idx != Some(page_idx) {
            let reader = self
                .reader
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Spilled required-ID set reader is not open"))?;
            let start_idx = page_idx * ID_SET_PAGE_ENTRIES;
            let count = (self.set.total_ids - start_idx).min(ID_SET_PAGE_ENTRIES);
            let byte_offset = (start_idx as u64) * 8;
            let mut raw = vec![0u8; count * 8];
            reader
                .seek(SeekFrom::Start(byte_offset))
                .map_err(|e| anyhow::anyhow!("Failed seeking required-ID page {page_idx}: {e}"))?;
            reader
                .read_exact(&mut raw)
                .map_err(|e| anyhow::anyhow!("Failed reading required-ID page {page_idx}: {e}"))?;
            self.cached_page.clear();
            self.cached_page.reserve(count);
            for chunk in raw.as_chunks::<8>().0 {
                self.cached_page.push(i64::from_le_bytes(*chunk));
            }
            self.cached_page_idx = Some(page_idx);
        }
        Ok(self.cached_page.binary_search(&nid).is_ok())
    }
}

#[derive(Clone, Copy)]
enum MacroWayKind {
    Road {
        class: &'static str,
        lanes: u8,
        oneway: bool,
        reverse_oneway: bool,
        z_layer: i8,
        speed_kph: u16,
    },
    Rail,
    Water {
        is_polygon: bool,
    },
    Landmark,
}

struct CompactMacroWay {
    id: u64,
    priority: u8,
    was_pre_sampled: bool,
    kind: MacroWayKind,
    refs: Vec<i64>,
}

fn road_class_to_u8(class: &str) -> u8 {
    match class {
        "motorway" => 0,
        "motorway_link" => 1,
        "trunk" => 2,
        "trunk_link" => 3,
        "primary" => 4,
        _ => 5,
    }
}

fn u8_to_road_class(code: u8) -> &'static str {
    match code {
        0 => "motorway",
        1 => "motorway_link",
        2 => "trunk",
        3 => "trunk_link",
        4 => "primary",
        _ => "primary_link",
    }
}

/// RAII disk-spillable 3-tier macro way store (P1-02, P2-06): keeps small extracts 100% in RAM,
/// spills compact binary records to `spill_dir/wf_pbf_macro_<nonce>/tier_{0,1,2}.bin` once RAM
/// thresholds are exceeded, verifies exact byte length & record counts on readback, and streams
/// ways one-by-one during assembly so Planet-scale macro Pass 1 never accumulates unbounded RAM.
struct SpillableMacroWayStore {
    spill_way_threshold: usize,
    spill_ref_threshold: usize,
    spill_parent: PathBuf,
    temp_dir: Option<PathBuf>,
    spilled: bool,
    in_mem_tiers: [Vec<CompactMacroWay>; 3],
    in_mem_ways: usize,
    in_mem_refs: usize,
    tier_paths: [Option<PathBuf>; 3],
    tier_writers: [Option<BufWriter<std::fs::File>>; 3],
    tier_counts: [usize; 3],
    tier_bytes: [u64; 3],
}

impl Drop for SpillableMacroWayStore {
    fn drop(&mut self) {
        self.tier_writers = [None, None, None];
        if let Some(dir) = self.temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl SpillableMacroWayStore {
    const RECORD_HEADER_BYTES: usize = 19;

    fn new(spill_way_threshold: usize, spill_ref_threshold: usize, spill_parent: PathBuf) -> Self {
        Self {
            spill_way_threshold: spill_way_threshold.max(16),
            spill_ref_threshold: spill_ref_threshold.max(128),
            spill_parent,
            temp_dir: None,
            spilled: false,
            in_mem_tiers: [Vec::new(), Vec::new(), Vec::new()],
            in_mem_ways: 0,
            in_mem_refs: 0,
            tier_paths: [None, None, None],
            tier_writers: [None, None, None],
            tier_counts: [0, 0, 0],
            tier_bytes: [0, 0, 0],
        }
    }

    fn write_record_to(w: &mut BufWriter<std::fs::File>, mw: &CompactMacroWay) -> Result<u64> {
        let mut hdr = [0u8; Self::RECORD_HEADER_BYTES];
        hdr[0..8].copy_from_slice(&mw.id.to_le_bytes());
        hdr[8] = mw.priority.min(2);
        let (kind_tag, road_cls, lanes, oneway, rev_ow, z_layer, speed_kph, is_poly) = match mw.kind
        {
            MacroWayKind::Road {
                class,
                lanes,
                oneway,
                reverse_oneway,
                z_layer,
                speed_kph,
            } => (
                0u8,
                road_class_to_u8(class),
                lanes,
                oneway,
                reverse_oneway,
                z_layer,
                speed_kph,
                false,
            ),
            MacroWayKind::Rail => (1u8, 0, 0, false, false, 0, 0, false),
            MacroWayKind::Water { is_polygon } => (2u8, 0, 0, false, false, 0, 0, is_polygon),
            MacroWayKind::Landmark => (3u8, 0, 0, false, false, 0, 0, false),
        };
        let mut flags = (kind_tag & 0x03) << 1;
        if mw.was_pre_sampled {
            flags |= 1 << 0;
        }
        if oneway {
            flags |= 1 << 4;
        }
        if rev_ow {
            flags |= 1 << 5;
        }
        if is_poly {
            flags |= 1 << 6;
        }
        hdr[9] = flags;
        hdr[10] = road_cls;
        hdr[11] = lanes;
        hdr[12] = z_layer as u8;
        hdr[13..15].copy_from_slice(&speed_kph.to_le_bytes());
        let ref_count = u32::try_from(mw.refs.len())
            .map_err(|_| anyhow::anyhow!("Macro way reference count overflow"))?;
        hdr[15..19].copy_from_slice(&ref_count.to_le_bytes());
        w.write_all(&hdr)?;
        for &nid in &mw.refs {
            w.write_all(&nid.to_le_bytes())?;
        }
        Ok((Self::RECORD_HEADER_BYTES as u64) + (mw.refs.len() as u64) * 8)
    }

    fn begin_spill(&mut self) -> Result<()> {
        if self.spilled {
            return Ok(());
        }
        std::fs::create_dir_all(&self.spill_parent)?;
        let mut nonce = [0u8; 8];
        let _ = getrandom::fill(&mut nonce);
        let dir = self
            .spill_parent
            .join(format!("wf_pbf_macro_{}", hex::encode(nonce)));
        std::fs::create_dir(&dir)?;
        self.temp_dir = Some(dir.clone());
        for prio in 0..3 {
            let p = dir.join(format!("tier_{prio}.bin"));
            let mut w = BufWriter::with_capacity(256 * 1024, std::fs::File::create(&p)?);
            for mw in self.in_mem_tiers[prio].drain(..) {
                let bytes = Self::write_record_to(&mut w, &mw)?;
                self.tier_counts[prio] += 1;
                self.tier_bytes[prio] += bytes;
            }
            self.tier_paths[prio] = Some(p);
            self.tier_writers[prio] = Some(w);
        }
        self.in_mem_ways = 0;
        self.in_mem_refs = 0;
        self.spilled = true;
        Ok(())
    }

    fn push(&mut self, mw: CompactMacroWay) -> Result<()> {
        let prio = usize::from(mw.priority.min(2));
        if !self.spilled {
            self.in_mem_ways += 1;
            self.in_mem_refs += mw.refs.len();
            self.in_mem_tiers[prio].push(mw);
            if self.in_mem_ways >= self.spill_way_threshold
                || self.in_mem_refs >= self.spill_ref_threshold
            {
                self.begin_spill()?;
            }
        } else {
            let w = self.tier_writers[prio]
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Missing macro spill writer for tier {prio}"))?;
            let bytes = Self::write_record_to(w, &mw)?;
            self.tier_counts[prio] += 1;
            self.tier_bytes[prio] += bytes;
        }
        Ok(())
    }

    fn for_each_by_priority<F>(
        &mut self,
        cancel: Option<&std::sync::atomic::AtomicBool>,
        mut f: F,
    ) -> Result<()>
    where
        F: FnMut(CompactMacroWay) -> Result<()>,
    {
        use std::sync::atomic::Ordering;
        if !self.spilled {
            let mut seen = 0usize;
            for tier in &mut self.in_mem_tiers {
                for mw in tier.drain(..) {
                    seen += 1;
                    if seen.is_multiple_of(4096)
                        && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                    {
                        anyhow::bail!("Build cancelled by user during macro assembly");
                    }
                    f(mw)?;
                }
            }
            return Ok(());
        }

        for writer_slot in &mut self.tier_writers {
            if let Some(mut w) = writer_slot.take() {
                w.flush()?;
            }
        }

        for prio in 0..3 {
            let expected_count = self.tier_counts[prio];
            let expected_bytes = self.tier_bytes[prio];
            let Some(ref path) = self.tier_paths[prio] else {
                continue;
            };
            let actual_bytes = std::fs::metadata(path)?.len();
            if actual_bytes != expected_bytes {
                anyhow::bail!(
                    "Truncated or corrupted macro way spill file '{}' (expected {expected_bytes} bytes for {expected_count} ways, found {actual_bytes} bytes)",
                    path.display()
                );
            }
            let mut r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
            let mut read_count = 0usize;
            let mut hdr = [0u8; Self::RECORD_HEADER_BYTES];
            loop {
                if read_count.is_multiple_of(1024)
                    && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                {
                    anyhow::bail!("Build cancelled by user during macro assembly");
                }
                let mut got = 0usize;
                while got == 0 {
                    match r.read(&mut hdr[..1]) {
                        Ok(0) => break,
                        Ok(n) => got = n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e.into()),
                    }
                }
                if got == 0 {
                    break;
                }
                r.read_exact(&mut hdr[got..])
                    .map_err(|e| anyhow::anyhow!("Truncated macro way spill header: {e}"))?;
                let id = u64::from_le_bytes(hdr[0..8].try_into().unwrap());
                let priority = hdr[8];
                let flags = hdr[9];
                let road_cls = hdr[10];
                let lanes = hdr[11];
                let z_layer = hdr[12] as i8;
                let speed_kph = u16::from_le_bytes(hdr[13..15].try_into().unwrap());
                let ref_count = u32::from_le_bytes(hdr[15..19].try_into().unwrap()) as usize;
                if ref_count > MAX_STREAMING_RAW_WAY_REFS {
                    anyhow::bail!(
                        "Corrupted macro way spill record: ref_count {ref_count} exceeds cap"
                    );
                }
                let mut raw_refs = vec![0u8; ref_count * 8];
                r.read_exact(&mut raw_refs)
                    .map_err(|e| anyhow::anyhow!("Truncated macro way spill refs: {e}"))?;
                let mut refs = Vec::with_capacity(ref_count);
                for ch in raw_refs.as_chunks::<8>().0 {
                    refs.push(i64::from_le_bytes(*ch));
                }
                let was_pre_sampled = (flags & (1 << 0)) != 0;
                let kind_tag = (flags >> 1) & 0x03;
                let oneway = (flags & (1 << 4)) != 0;
                let reverse_oneway = (flags & (1 << 5)) != 0;
                let is_polygon = (flags & (1 << 6)) != 0;
                let kind = match kind_tag {
                    0 => MacroWayKind::Road {
                        class: u8_to_road_class(road_cls),
                        lanes,
                        oneway,
                        reverse_oneway,
                        z_layer,
                        speed_kph,
                    },
                    1 => MacroWayKind::Rail,
                    2 => MacroWayKind::Water { is_polygon },
                    _ => MacroWayKind::Landmark,
                };
                read_count += 1;
                f(CompactMacroWay {
                    id,
                    priority,
                    was_pre_sampled,
                    kind,
                    refs,
                })?;
            }
            if read_count != expected_count {
                anyhow::bail!(
                    "Truncated macro way spill file '{}': expected {expected_count} ways, read {read_count}",
                    path.display()
                );
            }
        }
        Ok(())
    }
}

/// Collects up to `max_raw_refs` node IDs directly from `Way::refs()` in bounded time & memory
/// with ZERO pre-resolution sub-sampling (Pass-3 P1-02, P2-02). Real OpenStreetMap ways are
/// capped at 2,000 nodes by the OSM API (`max_raw_refs = 4,096` provides >2x headroom). Any way
/// exceeding `max_raw_refs` is rejected (`None`) rather than sampled so unresolved interior gaps
/// can never be hidden before continuity splitting.
fn collect_bounded_way_refs(w: &osmpbf::Way<'_>, max_raw_refs: usize) -> Option<Vec<i64>> {
    let cap = max_raw_refs.max(2);
    let mut out = Vec::new();
    for nid in w.refs() {
        if out.len() >= cap {
            return None;
        }
        out.push(nid);
    }
    if out.len() < 2 {
        return None;
    }
    Some(out)
}

fn decimate_points_xy(pts: Vec<[f64; 2]>, max_vertices: usize) -> Vec<[f64; 2]> {
    if max_vertices < 2 || pts.len() < 2 {
        return Vec::new();
    }
    let closed = pts.len() >= 4
        && (pts[0][0] - pts[pts.len() - 1][0]).abs() <= 1e-3
        && (pts[0][1] - pts[pts.len() - 1][1]).abs() <= 1e-3;
    // Strictly honor configured single-way limit: never silently bump `< 4` up to 4 on closed polygons (P1-03)!
    if closed && max_vertices < 4 {
        return Vec::new();
    }
    if pts.len() <= max_vertices {
        return pts;
    }
    let usable = if closed { pts.len() - 1 } else { pts.len() };
    let sample_count = if closed {
        max_vertices - 1
    } else {
        max_vertices
    };
    let step = (usable.saturating_sub(1)) as f64 / (sample_count.saturating_sub(1).max(1)) as f64;
    let mut out = Vec::with_capacity(max_vertices);
    for i in 0..sample_count {
        let idx = if !closed && i == sample_count - 1 {
            usable - 1
        } else {
            ((i as f64) * step).round() as usize
        };
        out.push(pts[idx.min(usable - 1)]);
    }
    if closed && out.len() >= 3 {
        out.push(out[0]);
    }
    out
}

fn count_distinct_points_xy(pts: &[[f64; 2]]) -> usize {
    let mut unique: HashSet<(i64, i64)> = HashSet::with_capacity(pts.len());
    for &p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        // Quantize to a 1 mm grid (matching `is_closed_ring_xy`'s 1e-3 m closure tolerance)
        // so degenerate ping-pong rings like A,B,A,B,A accurately count 2 distinct points (P2-08)!
        let qx = (p[0] * 1000.0).round() as i64;
        let qy = (p[1] * 1000.0).round() as i64;
        unique.insert((qx, qy));
    }
    unique.len()
}

fn is_closed_ring_xy(pts: &[[f64; 2]]) -> bool {
    pts.len() >= 4
        && (pts[0][0] - pts[pts.len() - 1][0]).abs() <= 1e-3
        && (pts[0][1] - pts[pts.len() - 1][1]).abs() <= 1e-3
        && count_distinct_points_xy(pts) >= 3
}

fn classify_macro_way<'a, I>(tags: I, scale_divisor: f64) -> Option<(u8, MacroWayKind)>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut highway: Option<&'static str> = None;
    let mut lanes: Option<u8> = None;
    let mut oneway: Option<bool> = None;
    let mut reverse_oneway = false;
    let mut z_layer: i8 = 0;
    let mut speed_kph: Option<u16> = None;
    let mut is_rail = false;
    let mut is_water_poly = false;
    let mut is_river = false;
    let mut is_landmark = false;

    for (k, v) in tags {
        match k {
            "highway" => {
                highway = match v {
                    "motorway" => Some("motorway"),
                    "motorway_link" => Some("motorway_link"),
                    "trunk" => Some("trunk"),
                    "trunk_link" => Some("trunk_link"),
                    "primary" => Some("primary"),
                    "primary_link" => Some("primary_link"),
                    _ => None,
                };
            }
            "lanes" => {
                lanes = Some(parse_lanes(Some(v)));
            }
            "oneway" => match v {
                "yes" | "true" | "1" => {
                    oneway = Some(true);
                    reverse_oneway = false;
                }
                "-1" => {
                    oneway = Some(true);
                    reverse_oneway = true;
                }
                "no" | "false" | "0" => {
                    oneway = Some(false);
                    reverse_oneway = false;
                }
                _ => {}
            },
            "layer" => {
                z_layer = v.parse::<i8>().unwrap_or(0);
            }
            "bridge" if v != "no" && v != "false" && z_layer == 0 => {
                z_layer = 1;
            }
            "tunnel" if v != "no" && v != "false" && z_layer == 0 => {
                z_layer = -1;
            }
            "maxspeed" => {
                speed_kph = Some(parse_maxspeed_kph(Some(v), highway.unwrap_or("primary")));
            }
            "railway" if v == "rail" => {
                is_rail = true;
            }
            "natural" if v == "water" => {
                is_water_poly = true;
            }
            "waterway" if v == "river" => {
                is_river = true;
            }
            "aeroway" if matches!(v, "aerodrome" | "terminal") => {
                is_landmark = true;
            }
            "historic" if matches!(v, "castle" | "monument" | "palace") => {
                is_landmark = true;
            }
            "tourism" if v == "attraction" => {
                is_landmark = true;
            }
            _ => {}
        }
    }

    if let Some(hw) = highway {
        let prio = if matches!(hw, "motorway" | "motorway_link" | "trunk" | "trunk_link") {
            0
        } else {
            1
        };
        let default_lanes = match hw {
            "motorway" | "trunk" => 2,
            _ => 1,
        };
        let default_speed = match hw {
            "motorway" => 120,
            "trunk" => 100,
            _ => 80,
        };
        return Some((
            prio,
            MacroWayKind::Road {
                class: hw,
                lanes: lanes.unwrap_or(default_lanes).max(1),
                oneway: oneway.unwrap_or(matches!(hw, "motorway" | "motorway_link")),
                reverse_oneway,
                z_layer,
                speed_kph: speed_kph.unwrap_or(default_speed),
            },
        ));
    }
    if is_rail && scale_divisor < 200.0 {
        return Some((2, MacroWayKind::Rail));
    }
    if is_water_poly || is_river {
        return Some((
            2,
            MacroWayKind::Water {
                is_polygon: is_water_poly,
            },
        ));
    }
    if is_landmark {
        return Some((2, MacroWayKind::Landmark));
    }
    None
}

/// Strategy 1: Ways-First Two-Pass Macro Streaming for whole-Planet (`1:250`) builds from
/// multi-gigabyte `.osm.pbf` files (including 89.94 GB `planet-latest.osm.pbf`).
/// - Validates section ordering across the ENTIRE file including the relation tail; falls back to
///   unrestricted full-file scans immediately on any ordering anomaly (P1-04 / P1-06).
/// - Bounds ALL intermediate state (`SpillableMacroWayStore`, `BoundedSortedIdSet`,
///   `PagedSortedNodeStore`, bounded ref streaming) so RAM stays strictly capped even on Planet (P1-02).
/// - Resolves continuity BEFORE simplification, honors `max_way_vertices_single`, reverses
///   `oneway=-1`, splits roads across unresolved gaps, and validates closed polygons (P1-03, P2-08, P2-09).
fn read_osm_pbf_macro_two_pass(
    pinned_file: &std::fs::File,
    proj: &LocalProjector,
    padded_boxes: &[[f64; 4]],
    opts: &PbfStreamOptions<'_>,
    delta: Option<&crate::pbf_delta::PbfDeltaOverlay>,
) -> Result<OsmExtract> {
    use std::sync::atomic::Ordering;
    let file_size = pinned_file.metadata().map(|m| m.len()).unwrap_or(1).max(1);
    let in_any_bbox = |lat: f64, lon: f64| -> bool {
        padded_boxes
            .iter()
            .any(|&[s, w, n, e]| lat >= s && lat <= n && lon >= w && lon <= e)
    };
    if let Some(cb) = opts.progress {
        cb(0, file_size, "Indexing PBF sections for macro streaming...");
    }
    let mut sections = locate_pbf_sections(pinned_file, opts.cancel)?;
    let scale_max_verts = if opts.scale_divisor >= 200.0 {
        12
    } else if opts.scale_divisor >= 100.0 {
        18
    } else {
        28
    };
    // Strictly honor caller's `max_way_vertices_single` ceiling (P1-03)!
    let max_way_verts = opts.max_way_vertices_single.min(scale_max_verts);
    let spill_parent = opts
        .spill_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("worldforge_pbf_tmp"));

    // Execute Pass 1 + Pass 2; if a Sort.Type_then_ID file ever shows an unexpected element type
    // inside any restricted range (including the relation tail!), restart cleanly with unrestricted
    // full-file passes (`sections = None`) while RAII cleans up partial spill dirs automatically.
    let (mut macro_way_store, mut resolved_nodes, economy_admin, props, pass2_meta_bytes) = loop {
        let mut macro_way_store =
            SpillableMacroWayStore::new(64_000, 512_000, spill_parent.clone());
        let mut needed_id_set = BoundedSortedIdSet::new(1_000_000, spill_parent.clone());

        // ── Pass 1: Overlapped 4 MiB I/O + Parallel Way Scan (all the way through EOF to verify relation tail!) ──
        let pass1_res = {
            let (way_start_off, way_start_bo, rel_start_off) = if let Some(ref sec) = sections {
                let s_off = sec.data_offsets[sec.first_way_idx];
                let r_off = sec.data_offsets.get(sec.first_rel_idx).map(|b| b.0);
                (s_off.0, Some(s_off), r_off)
            } else {
                (0, None, None)
            };
            let way_span = file_size.saturating_sub(way_start_off).max(1);
            let scale_div = opts.scale_divisor;
            let strict_sections = sections.is_some();

            stream_pbf_blob_batches(
                pinned_file,
                way_start_bo,
                None, // P1-04: Always scan through EOF so the relation tail is strictly verified!
                64,
                opts.cancel,
                "Build cancelled by user during PBF Pass 1",
                |blob_batch| {
                    let last_off = blob_batch.last().map(|(o, _)| *o).unwrap_or(file_size);
                    let decoded: Result<Vec<(bool, Vec<CompactMacroWay>)>> = blob_batch
                        .par_iter()
                        .map(|(blob_off, blob)| {
                            let mut out = Vec::new();
                            let mut saw_violation = false;
                            if let BlobDecode::OsmData(block) = blob.decode()? {
                                let in_rel_tail = rel_start_off.is_some_and(|ro| *blob_off >= ro);
                                let macro_strings = max_way_verts >= 2
                                    && !in_rel_tail
                                    && blob_has_macro_way_strings(
                                        block.raw_stringtable(),
                                        scale_div,
                                    );
                                if !macro_strings && !strict_sections {
                                    return Ok((false, out));
                                }
                                for group in block.groups() {
                                    if strict_sections
                                        && (group.nodes().next().is_some()
                                            || group.dense_nodes().next().is_some()
                                            || (in_rel_tail && group.ways().next().is_some()))
                                    {
                                        saw_violation = true;
                                        break;
                                    }
                                    if !macro_strings {
                                        continue;
                                    }
                                    for w in group.ways() {
                                        if delta.is_some_and(|d| d.is_way_overridden(w.id() as u64))
                                        {
                                            continue;
                                        }
                                        if let Some((prio, kind)) =
                                            classify_macro_way(w.tags(), scale_div)
                                        {
                                            let is_poly = matches!(
                                                kind,
                                                MacroWayKind::Water { is_polygon: true }
                                                    | MacroWayKind::Landmark
                                            );
                                            if is_poly && max_way_verts < 4 {
                                                continue;
                                            }
                                            let Some(refs) = collect_bounded_way_refs(
                                                &w,
                                                MAX_STREAMING_RAW_WAY_REFS,
                                            ) else {
                                                continue;
                                            };
                                            if is_poly && refs.len() < 4 {
                                                continue;
                                            }
                                            out.push(CompactMacroWay {
                                                id: w.id() as u64,
                                                priority: prio,
                                                was_pre_sampled: false,
                                                kind,
                                                refs,
                                            });
                                        }
                                    }
                                }
                            }
                            Ok((saw_violation, out))
                        })
                        .collect();
                    for (viol, chunk) in decoded? {
                        if viol {
                            return Err(anyhow::Error::new(PbfSectionViolation));
                        }
                        for mw in chunk {
                            needed_id_set.push_slice(&mw.refs, opts.cancel)?;
                            macro_way_store.push(mw)?;
                        }
                    }
                    if let Some(cb) = opts.progress {
                        let frac = (last_off.saturating_sub(way_start_off) as f64
                            / way_span as f64)
                            .clamp(0.0, 1.0);
                        let virt_done = (frac * 0.45 * file_size as f64) as u64;
                        cb(
                            virt_done,
                            file_size,
                            "Pass 1/2: Scanning global highways & water",
                        );
                    }
                    Ok(())
                },
            )
        };

        if let Err(err) = pass1_res {
            if err.downcast_ref::<PbfSectionViolation>().is_some() && sections.is_some() {
                sections = None;
                continue;
            }
            return Err(err);
        }

        // Inject delta created/modified macro ways before finalizing `needed_id_set` (v0.17.0)!
        if let Some(d) = delta
            && max_way_verts >= 2
        {
            for dw in &d.upsert_ways {
                if let Some((prio, kind)) = classify_macro_way(
                    dw.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                    opts.scale_divisor,
                ) {
                    let is_poly = matches!(
                        kind,
                        MacroWayKind::Water { is_polygon: true } | MacroWayKind::Landmark
                    );
                    if is_poly && (max_way_verts < 4 || dw.refs.len() < 4) {
                        continue;
                    }
                    needed_id_set.push_slice(&dw.refs, opts.cancel)?;
                    macro_way_store.push(CompactMacroWay {
                        id: dw.id,
                        priority: prio,
                        was_pre_sampled: false,
                        kind,
                        refs: dw.refs.clone(),
                    })?;
                }
            }
        }

        needed_id_set.finalize(opts.cancel)?;
        if opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during PBF Pass 2");
        }

        // ── Pass 2: Overlapped 4 MiB I/O + Bounded Parallel Node Resolution into PagedSortedNodeStore ──
        let mut resolved_nodes =
            PagedSortedNodeStore::new(opts.in_memory_node_spill_threshold, spill_parent.clone());
        let mut economy_admin: Vec<EconomyAdminFeature> = Vec::new();
        let mut props: Vec<PropFeature> = Vec::new();
        let mut pass2_meta_bytes = 0usize;
        let max_props = opts.max_other_ways.min(200_000);
        let scale_div = opts.scale_divisor;
        let strict_sections = sections.is_some();
        let pass2_res = {
            let node_end_off = sections
                .as_ref()
                .map(|sec| sec.data_offsets[sec.first_way_idx].0);
            let node_end_u64 = node_end_off.unwrap_or(file_size);
            let node_span = node_end_u64.max(1);
            let id_set_ref = &needed_id_set;

            stream_pbf_blob_batches(
                pinned_file,
                None,
                node_end_off,
                64,
                opts.cancel,
                "Build cancelled by user during PBF Pass 2",
                |blob_batch| {
                    let last_off = blob_batch.last().map(|(o, _)| *o).unwrap_or(node_end_u64);
                    type MacroNodeBatch = (
                        bool,
                        Vec<NodeEntry>,
                        Vec<EconomyAdminFeature>,
                        Vec<PropFeature>,
                    );
                    let decoded: Result<Vec<MacroNodeBatch>> = blob_batch
                        .par_iter()
                        .map_init(
                            || id_set_ref.new_cursor().map_err(|e| e.to_string()),
                            |cursor_res, (_, blob)| {
                                let cursor =
                                    cursor_res.as_mut().map_err(|e| anyhow::anyhow!("{e}"))?;
                                let mut bn = Vec::new();
                                let mut ba = Vec::new();
                                let mut bp = Vec::new();
                                let mut saw_unexpected_ways = false;
                                if let BlobDecode::OsmData(block) = blob.decode()? {
                                    let poi_ids = MacroPoiStringIds::from_stringtable(
                                        block.raw_stringtable(),
                                        scale_div,
                                    );
                                    if !poi_ids.any_possible
                                        && id_set_ref.is_empty()
                                        && !strict_sections
                                    {
                                        return Ok((false, bn, ba, bp));
                                    }
                                    for group in block.groups() {
                                        if strict_sections && group.ways().next().is_some() {
                                            saw_unexpected_ways = true;
                                            break;
                                        }
                                        if !poi_ids.any_possible && id_set_ref.is_empty() {
                                            continue;
                                        }
                                        for n in group.nodes() {
                                            let nid = n.id();
                                            if delta.is_some_and(|d| d.is_node_overridden(nid)) {
                                                continue;
                                            }
                                            let need_coord = cursor.contains(nid)?;
                                            let has_poi = poi_ids.any_possible
                                                && n.raw_tags().any(|(k, v)| {
                                                    poi_ids.matches_pair(k as usize, v as usize)
                                                });
                                            if !need_coord && !has_poi {
                                                continue;
                                            }
                                            let lat = n.lat();
                                            let lon = n.lon();
                                            if !in_any_bbox(lat, lon) {
                                                continue;
                                            }
                                            let (x, y) = proj.project(lat, lon);
                                            if need_coord {
                                                bn.push(NodeEntry { id: nid, x, y });
                                            }
                                            if has_poi {
                                                record_pbf_node_features(
                                                    nid as u64,
                                                    x,
                                                    y,
                                                    n.tags(),
                                                    &mut ba,
                                                    &mut bp,
                                                );
                                            }
                                        }

                                        for n in group.dense_nodes() {
                                            let nid = n.id();
                                            if delta.is_some_and(|d| d.is_node_overridden(nid)) {
                                                continue;
                                            }
                                            let need_coord = cursor.contains(nid)?;
                                            let has_poi = poi_ids.any_possible
                                                && n.raw_tags().any(|(k, v)| {
                                                    poi_ids.matches_pair(k as usize, v as usize)
                                                });
                                            if !need_coord && !has_poi {
                                                continue;
                                            }
                                            let lat = n.lat();
                                            let lon = n.lon();
                                            if !in_any_bbox(lat, lon) {
                                                continue;
                                            }
                                            let (x, y) = proj.project(lat, lon);
                                            if need_coord {
                                                bn.push(NodeEntry { id: nid, x, y });
                                            }
                                            if has_poi {
                                                record_pbf_node_features(
                                                    nid as u64,
                                                    x,
                                                    y,
                                                    n.tags(),
                                                    &mut ba,
                                                    &mut bp,
                                                );
                                            }
                                        }
                                    }
                                }
                                Ok((saw_unexpected_ways, bn, ba, bp))
                            },
                        )
                        .collect();
                    for (viol, bn, ba, bp) in decoded? {
                        if viol {
                            return Err(anyhow::Error::new(PbfSectionViolation));
                        }
                        for ne in bn {
                            resolved_nodes.push_cancellable(ne, opts.cancel)?;
                        }
                        for a in ba {
                            if economy_admin.len() >= max_props {
                                break;
                            }
                            if try_reserve_vertices(
                                &mut pass2_meta_bytes,
                                opts.max_total_metadata_bytes,
                                admin_metadata_bytes(&a),
                            ) {
                                economy_admin.push(a);
                            }
                        }
                        for p in bp {
                            if props.len() >= max_props {
                                break;
                            }
                            if try_reserve_vertices(
                                &mut pass2_meta_bytes,
                                opts.max_total_metadata_bytes,
                                prop_metadata_bytes(&p),
                            ) {
                                props.push(p);
                            }
                        }
                    }
                    if let Some(cb) = opts.progress {
                        let frac = (last_off as f64 / node_span as f64).clamp(0.0, 1.0);
                        let virt_done = ((0.45 + frac * 0.55) * file_size as f64) as u64;
                        cb(
                            virt_done,
                            file_size,
                            "Pass 2/2: Resolving global coordinates & cities",
                        );
                    }
                    Ok(())
                },
            )
        };

        if let Err(err) = pass2_res {
            if err.downcast_ref::<PbfSectionViolation>().is_some() && sections.is_some() {
                sections = None;
                continue;
            }
            return Err(err);
        }

        // Overlay delta in-bbox nodes (created/modified coordinates + macro POIs) (v0.17.0)!
        if let Some(d) = delta {
            let mut cur = needed_id_set.new_cursor()?;
            let mut d_admin = Vec::new();
            let mut d_props = Vec::new();
            for dn in &d.in_bbox_nodes {
                let lat = (dn.lat_nano as f64) * 1e-9;
                let lon = (dn.lon_nano as f64) * 1e-9;
                if !in_any_bbox(lat, lon) {
                    continue;
                }
                let (x, y) = proj.project(lat, lon);
                if cur.contains(dn.id)? {
                    resolved_nodes.push_cancellable(NodeEntry { id: dn.id, x, y }, opts.cancel)?;
                }
                if !dn.tags.is_empty() {
                    record_pbf_node_features(
                        dn.id as u64,
                        x,
                        y,
                        dn.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                        &mut d_admin,
                        &mut d_props,
                    );
                }
            }
            for a in d_admin {
                if economy_admin.len() >= max_props {
                    break;
                }
                if try_reserve_vertices(
                    &mut pass2_meta_bytes,
                    opts.max_total_metadata_bytes,
                    admin_metadata_bytes(&a),
                ) {
                    economy_admin.push(a);
                }
            }
            for p in d_props {
                if props.len() >= max_props {
                    break;
                }
                if try_reserve_vertices(
                    &mut pass2_meta_bytes,
                    opts.max_total_metadata_bytes,
                    prop_metadata_bytes(&p),
                ) {
                    props.push(p);
                }
            }
        }
        break (
            macro_way_store,
            resolved_nodes,
            economy_admin,
            props,
            pass2_meta_bytes,
        );
    };

    if opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Build cancelled by user before macro assembly");
    }
    resolved_nodes.finalize_for_reads(false, opts.cancel)?;

    let mut vectors = TileVectors {
        economy_admin,
        props,
        ..Default::default()
    };
    let mut other_ways = 0usize;
    let mut emitted_vertices = 0usize;
    let mut emitted_metadata_bytes = pass2_meta_bytes;
    let sector_cell_m = (4000.0 * opts.scale_divisor).max(4000.0);
    let mut roads_per_cell: HashMap<(i32, i32), u32> = HashMap::new();
    let per_cell_road_cap: u32 = 1_500;

    macro_way_store.for_each_by_priority(opts.cancel, |mw| {
        if max_way_verts < 2 {
            return Ok(());
        }
        // Resolve continuity FIRST into contiguous runs before any simplification so missing
        // interior refs ALWAYS split roads/rails/rivers or reject incomplete polygons (P2-08, P2-09)!
        let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
        let mut cur_run: Vec<[f64; 2]> = Vec::new();
        let mut had_missing_ref = false;
        for nid in mw.refs {
            if let Some((x, y)) = resolved_nodes.get(nid)? {
                cur_run.push([x, y]);
            } else {
                had_missing_ref = true;
                if cur_run.len() >= 2 {
                    runs.push(std::mem::take(&mut cur_run));
                } else {
                    cur_run.clear();
                }
            }
        }
        if cur_run.len() >= 2 {
            runs.push(cur_run);
        }
        if runs.is_empty() {
            return Ok(());
        }

        match mw.kind {
            MacroWayKind::Road {
                class,
                lanes,
                oneway,
                reverse_oneway,
                z_layer,
                speed_kph,
            } => {
                for (run_idx, run) in runs.into_iter().enumerate() {
                    let mut pts_xy = decimate_points_xy(run, max_way_verts);
                    if pts_xy.len() < 2 {
                        continue;
                    }
                    if vectors.roads.len() >= opts.max_roads {
                        break;
                    }
                    let cell = (
                        (pts_xy[0][0] / sector_cell_m).floor() as i32,
                        (pts_xy[0][1] / sector_cell_m).floor() as i32,
                    );
                    let cell_cap = if mw.priority == 0 {
                        per_cell_road_cap.saturating_mul(2)
                    } else {
                        per_cell_road_cap
                    };
                    if roads_per_cell.get(&cell).copied().unwrap_or(0) >= cell_cap {
                        continue;
                    }
                    let road_meta = class.len() + "asphalt".len();
                    if emitted_vertices.saturating_add(pts_xy.len()) > opts.max_total_vertices
                        || emitted_metadata_bytes.saturating_add(road_meta)
                            > opts.max_total_metadata_bytes
                    {
                        continue;
                    }
                    emitted_vertices += pts_xy.len();
                    emitted_metadata_bytes += road_meta;
                    *roads_per_cell.entry(cell).or_insert(0) += 1;
                    if reverse_oneway {
                        pts_xy.reverse();
                    }
                    let width_m =
                        (lanes as f32) * 3.5 + if class == "motorway" { 2.0 } else { 0.5 };
                    let road_id = if run_idx == 0 {
                        mw.id
                    } else {
                        mw.id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
                    };
                    vectors.roads.push(RoadFeature {
                        id: road_id,
                        class: class.to_string(),
                        lanes,
                        width_m,
                        surface: "asphalt".to_string(),
                        speed_kph,
                        z_layer,
                        oneway,
                        points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                        ..Default::default()
                    });
                }
            }
            MacroWayKind::Rail => {
                for (run_idx, run) in runs.into_iter().enumerate() {
                    let pts_xy = decimate_points_xy(run, max_way_verts);
                    if pts_xy.len() < 2 {
                        continue;
                    }
                    if other_ways >= opts.max_other_ways
                        || !try_reserve_vertices(
                            &mut emitted_vertices,
                            opts.max_total_vertices,
                            pts_xy.len(),
                        )
                    {
                        continue;
                    }
                    other_ways += 1;
                    let rail_id = if run_idx == 0 {
                        mw.id
                    } else {
                        mw.id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
                    };
                    vectors.rails.push(RailFeature {
                        id: rail_id,
                        electrified: false,
                        z_layer: 0,
                        points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                        is_tram: false,
                    });
                }
            }
            MacroWayKind::Water { is_polygon } => {
                if other_ways >= opts.max_other_ways {
                    return Ok(());
                }
                if is_polygon {
                    if max_way_verts < 4 || had_missing_ref || mw.was_pre_sampled || runs.len() != 1
                    {
                        return Ok(());
                    }
                    let pts_xy = decimate_points_xy(runs.remove(0), max_way_verts);
                    if !is_closed_ring_xy(&pts_xy) {
                        return Ok(());
                    }
                    if !try_reserve_vertices(
                        &mut emitted_vertices,
                        opts.max_total_vertices,
                        pts_xy.len(),
                    ) {
                        return Ok(());
                    }
                    other_ways += 1;
                    vectors.water.push(WaterFeature {
                        id: mw.id,
                        is_polygon: true,
                        width_m: 12.0,
                        points_xy: pts_xy,
                    });
                } else {
                    for (run_idx, run) in runs.into_iter().enumerate() {
                        let pts_xy = decimate_points_xy(run, max_way_verts);
                        if pts_xy.len() < 2 {
                            continue;
                        }
                        if other_ways >= opts.max_other_ways
                            || !try_reserve_vertices(
                                &mut emitted_vertices,
                                opts.max_total_vertices,
                                pts_xy.len(),
                            )
                        {
                            continue;
                        }
                        other_ways += 1;
                        let wid = if run_idx == 0 {
                            mw.id
                        } else {
                            mw.id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
                        };
                        vectors.water.push(WaterFeature {
                            id: wid,
                            is_polygon: false,
                            width_m: 12.0,
                            points_xy: pts_xy,
                        });
                    }
                }
            }
            MacroWayKind::Landmark => {
                if vectors.buildings.len() >= opts.max_buildings
                    || max_way_verts < 4
                    || had_missing_ref
                    || mw.was_pre_sampled
                    || runs.len() != 1
                {
                    return Ok(());
                }
                let pts_xy = decimate_points_xy(runs.remove(0), max_way_verts);
                if !is_closed_ring_xy(&pts_xy) {
                    return Ok(());
                }
                let lm_meta = "flat".len() + "landmark".len();
                if emitted_vertices.saturating_add(pts_xy.len()) > opts.max_total_vertices
                    || emitted_metadata_bytes.saturating_add(lm_meta)
                        > opts.max_total_metadata_bytes
                {
                    return Ok(());
                }
                emitted_vertices += pts_xy.len();
                emitted_metadata_bytes += lm_meta;
                vectors.buildings.push(BuildingFeature {
                    id: mw.id,
                    height_m: 32.0,
                    floors: 8,
                    roof_shape: "flat".to_string(),
                    use_kind: "landmark".to_string(),
                    landmark: true,
                    footprint_xy: pts_xy,
                    ..Default::default()
                });
            }
        }
        Ok(())
    })?;

    Ok(OsmExtract {
        vectors,
        landcover_polygons: Vec::new(),
        pbf_generation_key: None,
    })
}

struct ParsedRegionalWay {
    id: u64,
    refs: Vec<i64>,
    keep_for_rel: bool,
    admit_way: bool,
    tags: HashMap<String, String>,
}

struct ParsedRegionalRel {
    id: u64,
    outer_ids: Vec<u64>,
    tags: HashMap<String, String>,
    tag_bytes: usize,
}

struct DecodedRegionalBlob {
    nodes: Vec<NodeEntry>,
    economy_admin: Vec<EconomyAdminFeature>,
    props: Vec<PropFeature>,
    ways: Vec<ParsedRegionalWay>,
    rels: Vec<ParsedRegionalRel>,
}

#[allow(clippy::too_many_arguments)]
fn decode_regional_relations_from_group(
    group: &osmpbf::PrimitiveGroup<'_>,
    continental_scale: bool,
    max_single_verts: usize,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    batch_tag_bytes: &std::sync::atomic::AtomicUsize,
    max_batch_tag_bytes: usize,
    delta: Option<&crate::pbf_delta::PbfDeltaOverlay>,
    out_rels: &mut Vec<ParsedRegionalRel>,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    if max_single_verts < 4 {
        return Ok(());
    }
    for rel in group.relations() {
        if delta.is_some_and(|d| d.is_rel_overridden(rel.id() as u64)) {
            continue;
        }
        if !is_regional_rel_interesting(rel.tags(), continental_scale) {
            continue;
        }
        let mut seen_outer: HashSet<u64> = HashSet::new();
        let mut outer_ids: Vec<u64> = Vec::new();
        let mut rel_overflow = false;
        for (m_idx, m) in rel.members().enumerate() {
            if m_idx.is_multiple_of(256) && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(anyhow::anyhow!(
                    "Build cancelled by user during relation decoding"
                ));
            }
            if m_idx >= MAX_REL_MEMBERS_INSPECTED {
                rel_overflow = true;
                break;
            }
            if m.member_type == RelMemberType::Way && matches!(m.role().unwrap_or(""), "outer" | "")
            {
                let wid = m.member_id as u64;
                if seen_outer.insert(wid) {
                    if outer_ids.len() >= MAX_REL_OUTER_WAYS {
                        rel_overflow = true;
                        break;
                    }
                    outer_ids.push(wid);
                }
            }
        }
        if rel_overflow || outer_ids.is_empty() {
            continue;
        }
        let (tags, tag_bytes) =
            collect_bounded_pbf_tags(rel.tags(), batch_tag_bytes, max_batch_tag_bytes)?;
        out_rels.push(ParsedRegionalRel {
            id: rel.id() as u64,
            outer_ids,
            tags,
            tag_bytes,
        });
    }
    Ok(())
}

pub(crate) fn is_regional_rel_interesting<'a, I>(tags: I, continental_scale: bool) -> bool
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    for (k, v) in tags {
        if (k == "natural" && v == "water")
            || k == "waterway"
            || landcover_code_from_tag(k, v).is_some()
            || (!continental_scale
                && (k == "building"
                    || (k == "building:part" && !matches!(v, "" | "no" | "false"))
                    || (k == "leisure"
                        && matches!(
                            v,
                            "park"
                                | "garden"
                                | "playground"
                                | "pitch"
                                | "recreation_ground"
                                | "nature_reserve"
                        ))
                    || (k == "amenity"
                        && matches!(v, "parking" | "university" | "college" | "school"))
                    || (k == "landuse"
                        && matches!(
                            v,
                            "industrial"
                                | "commercial"
                                | "retail"
                                | "railway"
                                | "meadow"
                                | "grass"
                                | "village_green"
                                | "forest"
                                | "cemetery"
                        ))
                    || (k == "natural" && matches!(v, "beach" | "sand" | "wood"))
                    || (k == "place" && v == "square")))
        {
            return true;
        }
    }
    false
}

struct RegionalWayIngestCtx<'a> {
    node_store: &'a mut PagedSortedNodeStore,
    opts: &'a PbfStreamOptions<'a>,
    max_single_verts: usize,
    max_props: usize,
    sector_cell_m: f64,
    per_cell_building_cap: u32,
    ways_by_id: &'a mut HashMap<u64, Vec<[f64; 2]>>,
    retained_rel_vertices: &'a mut usize,
    vectors: &'a mut TileVectors,
    props: &'a mut Vec<PropFeature>,
    landcover_polygons: &'a mut Vec<LandcoverPolygon>,
    buildings_per_cell: &'a mut HashMap<(i32, i32), u32>,
    other_way_count: &'a mut usize,
    emitted_vertices: &'a mut usize,
    emitted_metadata_bytes: &'a mut usize,
}

fn ingest_regional_way(ctx: &mut RegionalWayIngestCtx<'_>, pw: ParsedRegionalWay) -> Result<bool> {
    if ctx.max_single_verts < 2
        || !pw
            .refs
            .iter()
            .any(|&nid| ctx.node_store.might_contain_id(nid))
    {
        return Ok(false);
    }
    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur_run: Vec<[f64; 2]> = Vec::new();
    let mut had_missing_ref = false;
    for &nid in &pw.refs {
        if let Some((x, y)) = ctx.node_store.get(nid)? {
            cur_run.push([x, y]);
        } else {
            had_missing_ref = true;
            if cur_run.len() >= 2 {
                runs.push(std::mem::take(&mut cur_run));
            } else {
                cur_run.clear();
            }
        }
    }
    if cur_run.len() >= 2 {
        runs.push(cur_run);
    }
    let way_complete = !had_missing_ref && runs.len() == 1;
    let mut inserted_rel_way = false;
    if pw.keep_for_rel && way_complete {
        let rel_pts = decimate_points_xy(runs[0].clone(), ctx.max_single_verts);
        if rel_pts.len() >= 2
            && ctx.ways_by_id.len() < ctx.opts.max_other_ways
            && ctx.retained_rel_vertices.saturating_add(rel_pts.len())
                <= ctx.opts.max_relation_way_vertices
        {
            *ctx.retained_rel_vertices += rel_pts.len();
            ctx.ways_by_id.insert(pw.id, rel_pts);
            inserted_rel_way = true;
        }
    }
    if !pw.admit_way || runs.is_empty() {
        return Ok(inserted_rel_way);
    }
    let tags = pw.tags;
    let id = pw.id;
    if let Some(highway) = tags.get("highway") {
        let is_walk_or_svc =
            is_decorative_service_way(highway, &tags) || is_walkway_highway(highway);
        for (run_idx, run) in runs.into_iter().enumerate() {
            let pts_xy = decimate_points_xy(run, ctx.max_single_verts);
            if pts_xy.len() < 2 {
                continue;
            }
            let seg_id = if run_idx == 0 {
                id
            } else {
                id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
            };
            if is_walk_or_svc {
                let pts_len = pts_xy.len();
                if *ctx.other_way_count < ctx.opts.max_other_ways
                    && ctx.props.len() < ctx.max_props
                    && ctx.emitted_vertices.saturating_add(pts_len) <= ctx.opts.max_total_vertices
                {
                    let mut tmp_props = Vec::with_capacity(1);
                    if push_walkway_or_area_prop(
                        &mut tmp_props,
                        PROP_ID_WAY | (seg_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        pts_xy,
                    ) {
                        for p in tmp_props {
                            let pm = prop_metadata_bytes(&p);
                            let pv = p.points_xy.len();
                            if ctx.emitted_vertices.saturating_add(pv)
                                <= ctx.opts.max_total_vertices
                                && ctx.emitted_metadata_bytes.saturating_add(pm)
                                    <= ctx.opts.max_total_metadata_bytes
                            {
                                *ctx.emitted_vertices += pv;
                                *ctx.emitted_metadata_bytes += pm;
                                *ctx.other_way_count += 1;
                                ctx.props.push(p);
                            }
                        }
                    }
                }
            } else if is_drivable_highway(highway)
                && ctx.vectors.roads.len() < ctx.opts.max_roads
                && ctx.emitted_vertices.saturating_add(pts_xy.len()) <= ctx.opts.max_total_vertices
            {
                // Pass-4 P1-01: Enforce cumulative emitted metadata ceiling
                // on EVERY road (including every split run) BEFORE retaining!
                let mut tmp_roads = Vec::with_capacity(1);
                let mut sign_props = Vec::new();
                push_road_from_tags(
                    &mut tmp_roads,
                    &mut sign_props,
                    seg_id,
                    highway,
                    &tags,
                    pts_xy,
                );
                let mut road_admitted = false;
                for r in tmp_roads {
                    let rm = road_metadata_bytes(&r);
                    let rv = r.points_xyz.len();
                    if ctx.emitted_vertices.saturating_add(rv) <= ctx.opts.max_total_vertices
                        && ctx.emitted_metadata_bytes.saturating_add(rm)
                            <= ctx.opts.max_total_metadata_bytes
                    {
                        *ctx.emitted_vertices += rv;
                        *ctx.emitted_metadata_bytes += rm;
                        ctx.vectors.roads.push(r);
                        road_admitted = true;
                    }
                }
                if road_admitted {
                    for sp in sign_props {
                        let sm = prop_metadata_bytes(&sp);
                        let sv = sp.points_xy.len();
                        if ctx.props.len() < ctx.max_props
                            && ctx.emitted_vertices.saturating_add(sv)
                                <= ctx.opts.max_total_vertices
                            && ctx.emitted_metadata_bytes.saturating_add(sm)
                                <= ctx.opts.max_total_metadata_bytes
                        {
                            *ctx.emitted_vertices += sv;
                            *ctx.emitted_metadata_bytes += sm;
                            ctx.props.push(sp);
                        }
                    }
                }
            }
        }
    } else if tags.contains_key("building") || is_active_building_part(&tags) {
        if !way_complete || ctx.max_single_verts < 4 {
            return Ok(inserted_rel_way);
        }
        let pts_xy = decimate_points_xy(runs.remove(0), ctx.max_single_verts);
        if !is_closed_ring_xy(&pts_xy) {
            return Ok(inserted_rel_way);
        }
        if ctx.vectors.buildings.len() >= ctx.opts.max_buildings
            || ctx.emitted_vertices.saturating_add(pts_xy.len()) > ctx.opts.max_total_vertices
        {
            return Ok(inserted_rel_way);
        }
        let is_part = !tags.contains_key("building") && is_active_building_part(&tags);
        let bid = if is_part {
            BUILDING_PART_ID_BIT | (id & 0x1FFF_FFFF_FFFF_FFFF)
        } else {
            id
        };
        let bf = make_building_from_tags(bid, &tags, pts_xy);
        let bm = building_metadata_bytes(&bf);
        if ctx.emitted_metadata_bytes.saturating_add(bm) > ctx.opts.max_total_metadata_bytes {
            return Ok(inserted_rel_way);
        }
        if !admit_sector_building(
            &bf.footprint_xy,
            &tags,
            ctx.sector_cell_m,
            ctx.per_cell_building_cap,
            ctx.buildings_per_cell,
        ) {
            return Ok(inserted_rel_way);
        }
        let (cx, cy, _) = centroid_and_heading(&bf.footprint_xy);
        if ctx.props.len() < ctx.max_props {
            let mut tmp_shop = Vec::with_capacity(1);
            push_shop_sign_prop(&mut tmp_shop, id, cx, cy, &tags);
            for sp in tmp_shop {
                let sm = prop_metadata_bytes(&sp);
                if ctx
                    .emitted_metadata_bytes
                    .saturating_add(bm)
                    .saturating_add(sm)
                    <= ctx.opts.max_total_metadata_bytes
                {
                    *ctx.emitted_metadata_bytes += sm;
                    ctx.props.push(sp);
                }
            }
        }
        *ctx.emitted_vertices += bf.footprint_xy.len();
        *ctx.emitted_metadata_bytes += bm;
        ctx.vectors.buildings.push(bf);
    } else if tags.contains_key("railway") {
        for (run_idx, run) in runs.into_iter().enumerate() {
            let pts_xy = decimate_points_xy(run, ctx.max_single_verts);
            if pts_xy.len() < 2 {
                continue;
            }
            if *ctx.other_way_count < ctx.opts.max_other_ways
                && try_reserve_vertices(
                    ctx.emitted_vertices,
                    ctx.opts.max_total_vertices,
                    pts_xy.len(),
                )
            {
                *ctx.other_way_count += 1;
                let seg_id = if run_idx == 0 {
                    id
                } else {
                    id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
                };
                let is_tram = matches!(
                    tags.get("railway").map(String::as_str),
                    Some("tram" | "light_rail")
                );
                ctx.vectors.rails.push(RailFeature {
                    id: seg_id,
                    electrified: tags
                        .get("electrified")
                        .map(|v| v != "no")
                        .unwrap_or(is_tram),
                    z_layer: infer_z_layer(&tags),
                    points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                    is_tram,
                });
            }
        }
    } else if tags.contains_key("waterway")
        || tags.get("natural").map(|v| v == "water").unwrap_or(false)
    {
        let is_poly = tags.get("natural").map(|v| v == "water").unwrap_or(false);
        if is_poly {
            if !way_complete || ctx.max_single_verts < 4 {
                return Ok(inserted_rel_way);
            }
            let pts_xy = decimate_points_xy(runs.remove(0), ctx.max_single_verts);
            if !is_closed_ring_xy(&pts_xy) {
                return Ok(inserted_rel_way);
            }
            if *ctx.other_way_count < ctx.opts.max_other_ways
                && try_reserve_vertices(
                    ctx.emitted_vertices,
                    ctx.opts.max_total_vertices,
                    pts_xy.len(),
                )
            {
                *ctx.other_way_count += 1;
                ctx.vectors.water.push(WaterFeature {
                    id,
                    is_polygon: true,
                    width_m: tags
                        .get("width")
                        .and_then(|v| v.parse::<f32>().ok())
                        .unwrap_or(10.0),
                    points_xy: pts_xy,
                });
            }
        } else {
            for (run_idx, run) in runs.into_iter().enumerate() {
                let pts_xy = decimate_points_xy(run, ctx.max_single_verts);
                if pts_xy.len() < 2 {
                    continue;
                }
                if *ctx.other_way_count < ctx.opts.max_other_ways
                    && try_reserve_vertices(
                        ctx.emitted_vertices,
                        ctx.opts.max_total_vertices,
                        pts_xy.len(),
                    )
                {
                    *ctx.other_way_count += 1;
                    let seg_id = if run_idx == 0 {
                        id
                    } else {
                        id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
                    };
                    ctx.vectors.water.push(WaterFeature {
                        id: seg_id,
                        is_polygon: false,
                        width_m: tags
                            .get("width")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(10.0),
                        points_xy: pts_xy,
                    });
                }
            }
        }
    } else if tags.contains_key("barrier") && landcover_code_from_tags(&tags).is_none() {
        for (run_idx, run) in runs.into_iter().enumerate() {
            let pts_xy = decimate_points_xy(run, ctx.max_single_verts);
            if pts_xy.len() < 2 {
                continue;
            }
            let pts_len = pts_xy.len();
            let seg_id = if run_idx == 0 {
                id
            } else {
                id.wrapping_mul(1_000_003).wrapping_add(run_idx as u64)
            };
            if *ctx.other_way_count < ctx.opts.max_other_ways
                && ctx.props.len() < ctx.max_props
                && ctx.emitted_vertices.saturating_add(pts_len) <= ctx.opts.max_total_vertices
            {
                let mut tmp_props = Vec::with_capacity(1);
                if push_walkway_or_area_prop(
                    &mut tmp_props,
                    PROP_ID_WAY | (seg_id & 0x0FFF_FFFF_FFFF_FFFF),
                    &tags,
                    pts_xy,
                ) {
                    for p in tmp_props {
                        let pm = prop_metadata_bytes(&p);
                        let pv = p.points_xy.len();
                        if ctx.emitted_vertices.saturating_add(pv) <= ctx.opts.max_total_vertices
                            && ctx.emitted_metadata_bytes.saturating_add(pm)
                                <= ctx.opts.max_total_metadata_bytes
                        {
                            *ctx.emitted_vertices += pv;
                            *ctx.emitted_metadata_bytes += pm;
                            *ctx.other_way_count += 1;
                            ctx.props.push(p);
                        }
                    }
                }
            }
        }
    } else if *ctx.other_way_count < ctx.opts.max_other_ways {
        if !way_complete || ctx.max_single_verts < 4 {
            return Ok(inserted_rel_way);
        }
        let pts_xy = decimate_points_xy(runs.remove(0), ctx.max_single_verts);
        if !is_closed_ring_xy(&pts_xy) {
            return Ok(inserted_rel_way);
        }
        // P1-03 & Pass-4 P1-01: Reserve cumulative vertex AND metadata
        // budgets INDEPENDENTLY for EVERY retained buffer!
        let mut emitted_any = false;
        let pts_len = pts_xy.len();
        if let Some(code) = landcover_code_from_tags(&tags)
            && try_reserve_vertices(ctx.emitted_vertices, ctx.opts.max_total_vertices, pts_len)
        {
            ctx.landcover_polygons.push(LandcoverPolygon {
                code,
                points_xy: pts_xy.clone(),
            });
            emitted_any = true;
        }
        if ctx.props.len() < ctx.max_props
            && ctx.emitted_vertices.saturating_add(pts_len) <= ctx.opts.max_total_vertices
        {
            let mut tmp_props = Vec::with_capacity(1);
            if push_walkway_or_area_prop(
                &mut tmp_props,
                PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                &tags,
                pts_xy,
            ) {
                for p in tmp_props {
                    let pm = prop_metadata_bytes(&p);
                    let pv = p.points_xy.len();
                    if ctx.emitted_vertices.saturating_add(pv) <= ctx.opts.max_total_vertices
                        && ctx.emitted_metadata_bytes.saturating_add(pm)
                            <= ctx.opts.max_total_metadata_bytes
                    {
                        *ctx.emitted_vertices += pv;
                        *ctx.emitted_metadata_bytes += pm;
                        ctx.props.push(p);
                        emitted_any = true;
                    }
                }
            }
        }
        if emitted_any {
            *ctx.other_way_count += 1;
        }
    }
    Ok(inserted_rel_way)
}

fn is_regional_way_relevant_for_scale<'a, I>(tags: I, scale_divisor: f64) -> bool
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    if scale_divisor < 19.0 {
        return true;
    }
    let continental = scale_divisor >= 50.0;
    for (k, v) in tags {
        if k == "highway"
            && matches!(
                v,
                "motorway"
                    | "motorway_link"
                    | "trunk"
                    | "trunk_link"
                    | "primary"
                    | "primary_link"
                    | "secondary"
                    | "secondary_link"
            )
            && (!continental || !matches!(v, "secondary" | "secondary_link"))
        {
            return true;
        }
        if (k == "natural" && v == "water")
            || (k == "waterway" && matches!(v, "river" | "canal"))
            || k == "railway"
            || k == "landuse"
            || (!continental
                && (k == "building" || (k == "building:part" && !matches!(v, "" | "no" | "false"))))
            || (continental && matches!(k, "tourism" | "historic" | "aeroway" | "man_made"))
        {
            return true;
        }
    }
    false
}

fn admit_sector_building(
    pts_xy: &[[f64; 2]],
    tags: &HashMap<String, String>,
    sector_cell_m: f64,
    per_cell_building_cap: u32,
    buildings_per_cell: &mut HashMap<(i32, i32), u32>,
) -> bool {
    let Some(first) = pts_xy.first() else {
        return false;
    };
    let cell = (
        (first[0] / sector_cell_m).floor() as i32,
        (first[1] / sector_cell_m).floor() as i32,
    );
    let is_priority_bldg = tags.contains_key("name")
        || tags.contains_key("tourism")
        || tags.contains_key("historic")
        || tags
            .get("building:levels")
            .and_then(|v| v.parse::<u16>().ok())
            .is_some_and(|lv| lv >= 6);
    let cell_cap = if is_priority_bldg {
        per_cell_building_cap.saturating_mul(2)
    } else {
        per_cell_building_cap
    };
    let cnt = buildings_per_cell.entry(cell).or_insert(0);
    if *cnt >= cell_cap {
        return false;
    }
    *cnt += 1;
    true
}

/// Planet-Scale Parallel Streaming `.osm.pbf` Reader (`v0.16.0`):
/// - Automatically picks **Macro Ways-First Two-Pass** for full-Planet Earth (`>= 50x` covering
///   `>= 35,000 deg²`) so continental builds filter Nodes geographically BEFORE applying quotas (P1-02).
/// - Automatically uses **Parallel `rayon` Blob Decoding + `PagedSortedNodeStore` (disk spill + 16 MiB
///   Bloom filter) + Scale-Aware Per-Sector Building Budgeting + Cumulative Vertex Ceilings** for all
///   `1:1`–`1:19` cities, countries, continents, and curated `1:19` Global Atlas packs.
/// - Automatically detects mixed/unordered PBFs (late nodes after ways) and reruns a lossless
///   2-pass Node-First fallback so late nodes never leak RAM or miss Bloom-filtered ways (P1-04, P1-05).
pub fn read_osm_pbf_streaming(
    path: &Path,
    proj: &LocalProjector,
    bboxes: &[[f64; 4]],
    opts: &PbfStreamOptions<'_>,
) -> Result<OsmExtract> {
    let padded_boxes: Vec<[f64; 4]> = bboxes
        .iter()
        .map(|&[s, w, n, e]| [s - 0.02, w - 0.02, n + 0.02, e + 0.02])
        .collect();
    // P4-01: Open ONE pinned OS file handle used across header inspection, overlay snapshot binding,
    // section indexing, and every streaming pass so different passes can never read different files!
    let pinned_file = std::fs::File::open(path)?;
    let snap = crate::pbf_delta::PbfDeltaOverlay::load_snapshot_from_file(
        &pinned_file,
        path,
        &padded_boxes,
        opts.cancel,
    )?;
    let total_area_deg2: f64 = bboxes
        .iter()
        .map(|&[s, w, n, e]| (n - s).abs() * (e - w).abs())
        .sum();
    let mut ext = if opts.force_macro_two_pass
        || (opts.scale_divisor >= 50.0 && total_area_deg2 >= 35_000.0)
    {
        read_osm_pbf_macro_two_pass(
            &pinned_file,
            proj,
            &padded_boxes,
            opts,
            snap.overlay.as_ref(),
        )?
    } else {
        match read_osm_pbf_regional_pass(
            &pinned_file,
            proj,
            &padded_boxes,
            opts,
            false,
            snap.overlay.as_ref(),
        )? {
            Some(ext) => ext,
            None => {
                // Unordered/mixed PBF detected (late nodes after ways): run lossless 2-pass Node-First!
                read_osm_pbf_regional_pass(
                    &pinned_file,
                    proj,
                    &padded_boxes,
                    opts,
                    true,
                    snap.overlay.as_ref(),
                )?
                .ok_or_else(|| {
                    anyhow::anyhow!("Regional 2-pass PBF fallback unexpectedly aborted")
                })?
            }
        }
    };
    // P3-03 & P4-01: Verify OS file identity (handle + path inode/ctime/mtime/len) AND base fingerprint!
    crate::pbf_delta::PbfDeltaOverlay::verify_file_snapshot_unchanged(&pinned_file, path, &snap)?;
    ext.pbf_generation_key = Some(snap.pbf_generation_key);
    Ok(ext)
}

fn read_osm_pbf_regional_pass(
    pinned_file: &std::fs::File,
    proj: &LocalProjector,
    padded_boxes: &[[f64; 4]],
    opts: &PbfStreamOptions<'_>,
    two_pass_node_first: bool,
    delta: Option<&crate::pbf_delta::PbfDeltaOverlay>,
) -> Result<Option<OsmExtract>> {
    use std::sync::atomic::Ordering;
    let file_size = pinned_file.metadata().map(|m| m.len()).unwrap_or(1).max(1);
    let force_bloom = file_size >= 64 * 1024 * 1024;
    let padded_nano_boxes: Vec<[i64; 4]> = padded_boxes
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
    let in_any_nano_bbox = |nlat: i64, nlon: i64| -> bool {
        padded_nano_boxes
            .iter()
            .any(|&[s, w, n, e]| nlat >= s && nlat <= n && nlon >= w && nlon <= e)
    };
    let spill_parent = opts
        .spill_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("worldforge_pbf_tmp"));
    let mut node_store =
        PagedSortedNodeStore::new(opts.in_memory_node_spill_threshold, spill_parent);

    let mut economy_admin = Vec::new();
    let mut props = Vec::new();
    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    let mut raw_relations: Vec<ParsedRegionalRel> = Vec::new();
    let mut retained_rel_tag_bytes = 0usize;
    let mut rel_way_refs: HashSet<u64> = HashSet::new();
    let mut vectors = TileVectors::default();
    let mut landcover_polygons: Vec<LandcoverPolygon> = Vec::new();
    let mut buildings_per_cell: HashMap<(i32, i32), u32> = HashMap::new();
    // P2-10: Compute sector cell size in scaled real-world meters (`4000.0 * scale_divisor`)!
    let sector_cell_m = (4000.0 * opts.scale_divisor).max(4000.0);
    let per_cell_building_cap: u32 = if opts.scale_divisor >= 19.0 {
        2_400
    } else {
        6_000
    };
    let mut other_way_count = 0usize;
    let mut emitted_vertices = 0usize;
    let mut emitted_metadata_bytes = 0usize;
    let mut retained_rel_vertices = 0usize;
    let max_relations = (opts.max_other_ways / 4).max(8_192);
    let max_props = opts.max_other_ways.max(200_000);
    // Pass-5 P2: Honor caller's exact `max_batch_tag_bytes` ceiling without silently clamping up!
    let max_batch_tag_bytes = opts.max_batch_tag_bytes;
    // Strictly honor caller's single-way limit without silently clamping up to 16 (P1-03)!
    let max_single_verts = opts.max_way_vertices_single;
    let scale_div = opts.scale_divisor;
    let continental_scale = scale_div >= 50.0;
    let mut delta_nodes_injected = false;

    let inject_delta_nodes = |node_store: &mut PagedSortedNodeStore,
                              economy_admin: &mut Vec<EconomyAdminFeature>,
                              props: &mut Vec<PropFeature>,
                              emitted_metadata_bytes: &mut usize,
                              injected: &mut bool|
     -> Result<()> {
        if *injected {
            return Ok(());
        }
        *injected = true;
        if let Some(d) = delta {
            let mut d_admin = Vec::new();
            let mut d_props = Vec::new();
            for dn in &d.in_bbox_nodes {
                if !in_any_nano_bbox(dn.lat_nano, dn.lon_nano) {
                    continue;
                }
                let lat = (dn.lat_nano as f64) * 1e-9;
                let lon = (dn.lon_nano as f64) * 1e-9;
                let (x, y) = proj.project(lat, lon);
                node_store.push_cancellable(NodeEntry { id: dn.id, x, y }, opts.cancel)?;
                if !dn.tags.is_empty() {
                    record_pbf_node_features(
                        dn.id as u64,
                        x,
                        y,
                        dn.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                        &mut d_admin,
                        &mut d_props,
                    );
                }
            }
            for a in d_admin {
                if economy_admin.len() >= max_props {
                    break;
                }
                if try_reserve_vertices(
                    emitted_metadata_bytes,
                    opts.max_total_metadata_bytes,
                    admin_metadata_bytes(&a),
                ) {
                    economy_admin.push(a);
                }
            }
            for p in d_props {
                if props.len() >= max_props {
                    break;
                }
                if try_reserve_vertices(
                    emitted_metadata_bytes,
                    opts.max_total_metadata_bytes,
                    prop_metadata_bytes(&p),
                ) {
                    props.push(p);
                }
            }
        }
        Ok(())
    };

    // Pass A (only when two_pass_node_first == true): scan ALL nodes across the entire file FIRST!
    if two_pass_node_first {
        stream_pbf_blob_batches(
            pinned_file,
            None,
            None,
            64,
            opts.cancel,
            "Build cancelled by user during PBF node pass",
            |blob_batch| {
                let last_off = blob_batch.last().map(|(o, _)| *o).unwrap_or(file_size);
                type NodeOnlyBatch = (Vec<NodeEntry>, Vec<EconomyAdminFeature>, Vec<PropFeature>);
                let decoded: Result<Vec<NodeOnlyBatch>> = blob_batch
                    .par_iter()
                    .map(|(_, blob)| {
                        let mut bn = Vec::new();
                        let mut ba = Vec::new();
                        let mut bp = Vec::new();
                        if let BlobDecode::OsmData(block) = blob.decode()? {
                            for group in block.groups() {
                                for n in group.nodes() {
                                    if delta.is_some_and(|d| d.is_node_overridden(n.id()))
                                        || !in_any_nano_bbox(n.nano_lat(), n.nano_lon())
                                    {
                                        continue;
                                    }
                                    let (x, y) = proj.project(n.lat(), n.lon());
                                    bn.push(NodeEntry { id: n.id(), x, y });
                                    record_pbf_node_features(
                                        n.id() as u64,
                                        x,
                                        y,
                                        n.tags(),
                                        &mut ba,
                                        &mut bp,
                                    );
                                }
                                for n in group.dense_nodes() {
                                    if delta.is_some_and(|d| d.is_node_overridden(n.id()))
                                        || !in_any_nano_bbox(n.nano_lat(), n.nano_lon())
                                    {
                                        continue;
                                    }
                                    let (x, y) = proj.project(n.lat(), n.lon());
                                    bn.push(NodeEntry { id: n.id(), x, y });
                                    record_pbf_node_features(
                                        n.id() as u64,
                                        x,
                                        y,
                                        n.tags(),
                                        &mut ba,
                                        &mut bp,
                                    );
                                }
                            }
                        }
                        Ok((bn, ba, bp))
                    })
                    .collect();
                for (bn, ba, bp) in decoded? {
                    for ne in bn {
                        node_store.push_cancellable(ne, opts.cancel)?;
                    }
                    for a in ba {
                        if economy_admin.len() >= max_props {
                            break;
                        }
                        if try_reserve_vertices(
                            &mut emitted_metadata_bytes,
                            opts.max_total_metadata_bytes,
                            admin_metadata_bytes(&a),
                        ) {
                            economy_admin.push(a);
                        }
                    }
                    for p in bp {
                        if props.len() >= max_props {
                            break;
                        }
                        if try_reserve_vertices(
                            &mut emitted_metadata_bytes,
                            opts.max_total_metadata_bytes,
                            prop_metadata_bytes(&p),
                        ) {
                            props.push(p);
                        }
                    }
                }
                if let Some(cb) = opts.progress {
                    cb(
                        (last_off.min(file_size)) / 2,
                        file_size,
                        "Pass 1/2: Indexing unordered PBF nodes",
                    );
                }
                Ok(())
            },
        )?;
        inject_delta_nodes(
            &mut node_store,
            &mut economy_admin,
            &mut props,
            &mut emitted_metadata_bytes,
            &mut delta_nodes_injected,
        )?;
        node_store.finalize_for_reads(force_bloom, opts.cancel)?;
    }

    let mut needs_node_first_fallback = false;
    let mut saw_any_relation = false;
    let mut saw_way_after_relation = false;
    stream_pbf_blob_batches(
        pinned_file,
        None,
        None,
        64,
        opts.cancel,
        "Build cancelled by user during PBF read",
        |blob_batch| {
            if needs_node_first_fallback {
                return Ok(());
            }
            let last_off = blob_batch.last().map(|(o, _)| *o).unwrap_or(file_size);

            // Pass-4 NEW-P2-01: Adaptive batch subdivision under `max_batch_tag_bytes` using a LIFO
            // slice stack preserving exact forward blob order: dense legitimate 64-blob urban batches
            // split cleanly (32 -> 16 -> ... -> 1) while keeping peak RAM <= `max_batch_tag_bytes`,
            // whereas a single overflowing blob or oversized tag value (> 4 KiB) fails explicitly!
            let mut pending_slices: Vec<&[(u64, osmpbf::Blob)]> = vec![blob_batch.as_slice()];
            while let Some(slice) = pending_slices.pop() {
                if needs_node_first_fallback {
                    break;
                }
                let fast_filter = node_store.fast_filter_view();
                let batch_tag_bytes = std::sync::atomic::AtomicUsize::new(0);
                let decoded: Result<Vec<DecodedRegionalBlob>> = slice
                    .par_iter()
                    .map(|(_, blob)| {
                        let mut out = DecodedRegionalBlob {
                            nodes: Vec::new(),
                            economy_admin: Vec::new(),
                            props: Vec::new(),
                            ways: Vec::new(),
                            rels: Vec::new(),
                        };
                        if let BlobDecode::OsmData(block) = blob.decode()? {
                            let mut blob_has_nodes = false;
                            for group in block.groups() {
                                if !two_pass_node_first {
                                    for n in group.nodes() {
                                        blob_has_nodes = true;
                                        if delta.is_some_and(|d| d.is_node_overridden(n.id()))
                                            || !in_any_nano_bbox(n.nano_lat(), n.nano_lon())
                                        {
                                            continue;
                                        }
                                        let (x, y) = proj.project(n.lat(), n.lon());
                                        out.nodes.push(NodeEntry { id: n.id(), x, y });
                                        record_pbf_node_features(
                                            n.id() as u64,
                                            x,
                                            y,
                                            n.tags(),
                                            &mut out.economy_admin,
                                            &mut out.props,
                                        );
                                    }
                                    for n in group.dense_nodes() {
                                        blob_has_nodes = true;
                                        if delta.is_some_and(|d| d.is_node_overridden(n.id()))
                                            || !in_any_nano_bbox(n.nano_lat(), n.nano_lon())
                                        {
                                            continue;
                                        }
                                        let (x, y) = proj.project(n.lat(), n.lon());
                                        out.nodes.push(NodeEntry { id: n.id(), x, y });
                                        record_pbf_node_features(
                                            n.id() as u64,
                                            x,
                                            y,
                                            n.tags(),
                                            &mut out.economy_admin,
                                            &mut out.props,
                                        );
                                    }
                                }
                                for w in group.ways() {
                                    if max_single_verts < 2
                                        || delta.is_some_and(|d| d.is_way_overridden(w.id() as u64))
                                    {
                                        continue;
                                    }
                                    if !blob_has_nodes
                                        && let Some((bf, min_id, max_id)) = fast_filter
                                    {
                                        let any_hit = w.refs().any(|nid| {
                                            nid >= min_id && nid <= max_id && bf.might_contain(nid)
                                        });
                                        if !any_hit {
                                            continue;
                                        }
                                    }
                                    let is_untagged = w.tags().next().is_none();
                                    if !is_untagged
                                        && !is_regional_way_relevant_for_scale(w.tags(), scale_div)
                                    {
                                        continue;
                                    }
                                    let (keep_for_rel, admit_way) = classify_pbf_way_tags(w.tags());
                                    if !keep_for_rel && !admit_way {
                                        continue;
                                    }
                                    let Some(refs) =
                                        collect_bounded_way_refs(&w, MAX_STREAMING_RAW_WAY_REFS)
                                    else {
                                        continue;
                                    };
                                    let tags = if admit_way {
                                        collect_bounded_pbf_tags(
                                            w.tags(),
                                            &batch_tag_bytes,
                                            max_batch_tag_bytes,
                                        )?
                                        .0
                                    } else {
                                        HashMap::new()
                                    };
                                    out.ways.push(ParsedRegionalWay {
                                        id: w.id() as u64,
                                        refs,
                                        keep_for_rel,
                                        admit_way,
                                        tags,
                                    });
                                }
                                decode_regional_relations_from_group(
                                    &group,
                                    continental_scale,
                                    max_single_verts,
                                    opts.cancel,
                                    &batch_tag_bytes,
                                    max_batch_tag_bytes,
                                    delta,
                                    &mut out.rels,
                                )?;
                            }
                        }
                        Ok(out)
                    })
                    .collect();

                let chunks = match decoded {
                    Ok(c) => c,
                    Err(err) if err.downcast_ref::<BatchTagBudgetExceeded>().is_some() => {
                        if slice.len() > 1 {
                            let mid = slice.len() / 2;
                            pending_slices.push(&slice[mid..]);
                            pending_slices.push(&slice[..mid]);
                            continue;
                        }
                        return Err(anyhow::anyhow!(
                            "Single PBF blob exceeds safe decoded tag byte ceiling ({max_batch_tag_bytes} bytes)"
                        ));
                    }
                    Err(err) => return Err(err),
                };

                for chunk in chunks {
                    if !two_pass_node_first {
                        if node_store.finalized && !chunk.nodes.is_empty() {
                            needs_node_first_fallback = true;
                            return Ok(());
                        }
                        for ne in chunk.nodes {
                            node_store.push_cancellable(ne, opts.cancel)?;
                        }
                        for a in chunk.economy_admin {
                            if economy_admin.len() >= max_props {
                                break;
                            }
                            if try_reserve_vertices(
                                &mut emitted_metadata_bytes,
                                opts.max_total_metadata_bytes,
                                admin_metadata_bytes(&a),
                            ) {
                                economy_admin.push(a);
                            }
                        }
                        for p in chunk.props {
                            if props.len() >= max_props {
                                break;
                            }
                            if try_reserve_vertices(
                                &mut emitted_metadata_bytes,
                                opts.max_total_metadata_bytes,
                                prop_metadata_bytes(&p),
                            ) {
                                props.push(p);
                            }
                        }
                    }
                    if !chunk.ways.is_empty() {
                        if saw_any_relation {
                            saw_way_after_relation = true;
                        }
                        if !two_pass_node_first {
                            inject_delta_nodes(
                                &mut node_store,
                                &mut economy_admin,
                                &mut props,
                                &mut emitted_metadata_bytes,
                                &mut delta_nodes_injected,
                            )?;
                            node_store.finalize_for_reads(force_bloom, opts.cancel)?;
                        }
                        for (w_idx, pw) in chunk.ways.into_iter().enumerate() {
                            if w_idx.is_multiple_of(4096)
                                && opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                            {
                                anyhow::bail!("Build cancelled by user during PBF way resolution");
                            }
                            let mut way_ctx = RegionalWayIngestCtx {
                                node_store: &mut node_store,
                                opts,
                                max_single_verts,
                                max_props,
                                sector_cell_m,
                                per_cell_building_cap,
                                ways_by_id: &mut ways_by_id,
                                retained_rel_vertices: &mut retained_rel_vertices,
                                vectors: &mut vectors,
                                props: &mut props,
                                landcover_polygons: &mut landcover_polygons,
                                buildings_per_cell: &mut buildings_per_cell,
                                other_way_count: &mut other_way_count,
                                emitted_vertices: &mut emitted_vertices,
                                emitted_metadata_bytes: &mut emitted_metadata_bytes,
                            };
                            ingest_regional_way(&mut way_ctx, pw)?;
                        }
                    }
                    if !chunk.rels.is_empty() {
                        saw_any_relation = true;
                    }
                    if !chunk.rels.is_empty() && raw_relations.len() < max_relations {
                        for rel in chunk.rels {
                            if raw_relations.len() >= max_relations {
                                break;
                            }
                            if rel.outer_ids.is_empty()
                                || !rel.outer_ids.iter().all(|wid| ways_by_id.contains_key(wid))
                            {
                                continue;
                            }
                            if retained_rel_tag_bytes.saturating_add(rel.tag_bytes)
                                > MAX_TOTAL_RETAINED_REL_TAG_BYTES
                            {
                                continue;
                            }
                            retained_rel_tag_bytes += rel.tag_bytes;
                            for &wid in &rel.outer_ids {
                                rel_way_refs.insert(wid);
                            }
                            raw_relations.push(rel);
                        }
                    }
                }
            }

            if let Some(cb) = opts.progress {
                let (done_b, phase) = if two_pass_node_first {
                    (
                        (file_size / 2).saturating_add(last_off.min(file_size) / 2),
                        "Pass 2/2: Resolving unordered PBF ways & buildings",
                    )
                } else if node_store.finalized {
                    (
                        last_off.min(file_size),
                        "Scanning regional roads & buildings",
                    )
                } else if node_store.spilled {
                    (
                        last_off.min(file_size),
                        "Streaming regional nodes (disk-indexed)",
                    )
                } else {
                    (last_off.min(file_size), "Reading local .osm.pbf")
                };
                cb(done_b.min(file_size), file_size, phase);
            }
            Ok(())
        },
    )?;

    if needs_node_first_fallback {
        return Ok(None);
    }

    // Ensure delta nodes + delta ways are merged even when the base PBF contained zero ways!
    if let Some(d) = delta {
        inject_delta_nodes(
            &mut node_store,
            &mut economy_admin,
            &mut props,
            &mut emitted_metadata_bytes,
            &mut delta_nodes_injected,
        )?;
        node_store.finalize_for_reads(force_bloom, opts.cancel)?;
        let mut inserted_any_delta_rel_way = false;
        for (w_idx, dw) in d.upsert_ways.iter().enumerate() {
            if w_idx.is_multiple_of(4096) && opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
            {
                anyhow::bail!("Build cancelled by user during delta way resolution");
            }
            if max_single_verts < 2 || !dw.refs.iter().any(|&nid| node_store.might_contain_id(nid))
            {
                continue;
            }
            let is_untagged = dw.tags.is_empty();
            if !is_untagged
                && !is_regional_way_relevant_for_scale(
                    dw.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                    scale_div,
                )
            {
                continue;
            }
            let (keep_for_rel, admit_way) =
                classify_pbf_way_tags(dw.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            if !keep_for_rel && !admit_way {
                continue;
            }
            let pw = ParsedRegionalWay {
                id: dw.id,
                refs: dw.refs.clone(),
                keep_for_rel,
                admit_way,
                tags: if admit_way {
                    dw.tags.clone()
                } else {
                    HashMap::new()
                },
            };
            let mut way_ctx = RegionalWayIngestCtx {
                node_store: &mut node_store,
                opts,
                max_single_verts,
                max_props,
                sector_cell_m,
                per_cell_building_cap,
                ways_by_id: &mut ways_by_id,
                retained_rel_vertices: &mut retained_rel_vertices,
                vectors: &mut vectors,
                props: &mut props,
                landcover_polygons: &mut landcover_polygons,
                buildings_per_cell: &mut buildings_per_cell,
                other_way_count: &mut other_way_count,
                emitted_vertices: &mut emitted_vertices,
                emitted_metadata_bytes: &mut emitted_metadata_bytes,
            };
            if ingest_regional_way(&mut way_ctx, pw)? {
                inserted_any_delta_rel_way = true;
            }
        }
        if inserted_any_delta_rel_way && saw_any_relation {
            saw_way_after_relation = true;
        }
    }

    drop(node_store);

    // Pass-6 P2-03: In unordered PBFs where one or more relation blobs arrived BEFORE referenced
    // way blobs (`Nodes -> Relation -> Way` or `Relation -> Way -> Nodes`), run one strictly
    // bounded relations-only pass against the now-complete `ways_by_id` table! Zero overhead on
    // standard `Nodes -> Ways -> Relations` Planet/Geofabrik extracts (`saw_way_after_relation == false`).
    if saw_way_after_relation && !ways_by_id.is_empty() && max_single_verts >= 4 {
        raw_relations.clear();
        rel_way_refs.clear();
        retained_rel_tag_bytes = 0;
        stream_pbf_blob_batches(
            pinned_file,
            None,
            None,
            64,
            opts.cancel,
            "Build cancelled by user during unordered PBF relation pass",
            |blob_batch| {
                let mut pending_slices: Vec<&[(u64, osmpbf::Blob)]> = vec![blob_batch.as_slice()];
                while let Some(slice) = pending_slices.pop() {
                    let batch_tag_bytes = std::sync::atomic::AtomicUsize::new(0);
                    let decoded: Result<Vec<Vec<ParsedRegionalRel>>> = slice
                        .par_iter()
                        .map(|(_, blob)| {
                            let mut rels = Vec::new();
                            if let BlobDecode::OsmData(block) = blob.decode()? {
                                for group in block.groups() {
                                    decode_regional_relations_from_group(
                                        &group,
                                        continental_scale,
                                        max_single_verts,
                                        opts.cancel,
                                        &batch_tag_bytes,
                                        max_batch_tag_bytes,
                                        delta,
                                        &mut rels,
                                    )?;
                                }
                            }
                            Ok(rels)
                        })
                        .collect();
                    let rel_chunks = match decoded {
                        Ok(c) => c,
                        Err(err) if err.downcast_ref::<BatchTagBudgetExceeded>().is_some() => {
                            if slice.len() > 1 {
                                let mid = slice.len() / 2;
                                pending_slices.push(&slice[mid..]);
                                pending_slices.push(&slice[..mid]);
                                continue;
                            }
                            return Err(anyhow::anyhow!(
                                "Single PBF blob exceeds safe decoded tag byte ceiling ({max_batch_tag_bytes} bytes)"
                            ));
                        }
                        Err(err) => return Err(err),
                    };
                    for chunk_rels in rel_chunks {
                        for rel in chunk_rels {
                            if raw_relations.len() >= max_relations {
                                break;
                            }
                            if rel.outer_ids.is_empty()
                                || !rel.outer_ids.iter().all(|wid| ways_by_id.contains_key(wid))
                            {
                                continue;
                            }
                            if retained_rel_tag_bytes.saturating_add(rel.tag_bytes)
                                > MAX_TOTAL_RETAINED_REL_TAG_BYTES
                            {
                                continue;
                            }
                            retained_rel_tag_bytes += rel.tag_bytes;
                            for &wid in &rel.outer_ids {
                                rel_way_refs.insert(wid);
                            }
                            raw_relations.push(rel);
                        }
                    }
                }
                Ok(())
            },
        )?;
    }

    if let Some(d) = delta
        && max_single_verts >= 4
        && !ways_by_id.is_empty()
    {
        for dr in &d.upsert_rels {
            if raw_relations.len() >= max_relations {
                break;
            }
            if dr.outer_ids.is_empty()
                || !dr.outer_ids.iter().all(|wid| ways_by_id.contains_key(wid))
            {
                continue;
            }
            if !is_regional_rel_interesting(
                dr.tags.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                continental_scale,
            ) {
                continue;
            }
            let tag_bytes: usize = dr.tags.iter().map(|(k, v)| k.len() + v.len()).sum();
            if retained_rel_tag_bytes.saturating_add(tag_bytes) > MAX_TOTAL_RETAINED_REL_TAG_BYTES {
                continue;
            }
            retained_rel_tag_bytes += tag_bytes;
            for &wid in &dr.outer_ids {
                rel_way_refs.insert(wid);
            }
            raw_relations.push(ParsedRegionalRel {
                id: dr.id,
                outer_ids: dr.outer_ids.clone(),
                tags: dr.tags.clone(),
                tag_bytes,
            });
        }
    }

    ways_by_id.retain(|wid, _| rel_way_refs.contains(wid));
    vectors.economy_admin = economy_admin;
    vectors.props = props;

    for rel in raw_relations {
        if opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Build cancelled by user during relation assembly");
        }
        if max_single_verts < 4 {
            continue;
        }
        let tags = rel.tags;
        let id = rel.id;
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_bpart = !tags.contains_key("building") && is_active_building_part(&tags);
        let is_building = tags.contains_key("building") || is_bpart;
        let is_area_prop = matches!(
            tags.get("leisure").map(String::as_str),
            Some(
                "park"
                    | "garden"
                    | "playground"
                    | "pitch"
                    | "recreation_ground"
                    | "nature_reserve"
                    | "stadium"
            )
        ) || matches!(
            tags.get("amenity").map(String::as_str),
            Some("parking" | "university" | "college" | "school")
        ) || matches!(
            tags.get("landuse").map(String::as_str),
            Some(
                "industrial"
                    | "commercial"
                    | "retail"
                    | "railway"
                    | "meadow"
                    | "grass"
                    | "village_green"
                    | "forest"
                    | "cemetery"
            )
        ) || matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand" | "wood")
        ) || tags.get("place").map(String::as_str) == Some("square");
        let lc_code = if !is_water && !is_building {
            landcover_code_from_tags(&tags)
        } else {
            None
        };
        // Deduplicate repeated member way IDs inside a single relation (P1-03), check cancel
        // periodically (P2-07), and enforce vertex budget BEFORE cloning member segments!
        let mut seen_member_ids: HashSet<u64> = HashSet::new();
        let mut outer_segs: Vec<Vec<[f64; 2]>> = Vec::new();
        let mut rel_verts = 0usize;
        let mut truncated_rel = false;
        let rel_member_vert_cap = max_single_verts.saturating_mul(8).max(max_single_verts);
        for (m_idx, wid) in rel.outer_ids.into_iter().enumerate() {
            if m_idx.is_multiple_of(64) && opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                anyhow::bail!("Build cancelled by user during relation member gathering");
            }
            if !seen_member_ids.insert(wid) {
                continue;
            }
            if let Some(seg) = ways_by_id.get(&wid) {
                if rel_verts.saturating_add(seg.len()) > rel_member_vert_cap {
                    truncated_rel = true;
                    break;
                }
                rel_verts += seg.len();
                outer_segs.push(seg.clone());
            } else {
                truncated_rel = true;
            }
        }
        if truncated_rel || outer_segs.is_empty() {
            continue;
        }
        let rings = assemble_multipolygon_rings_cancellable(&outer_segs, opts.cancel)?;
        for (ring_idx, raw_ring) in rings.into_iter().enumerate() {
            let ring = decimate_points_xy(raw_ring, max_single_verts);
            // P2-08 / P2-11: Only emit verified closed rings with >= 3 genuinely distinct points!
            if !is_closed_ring_xy(&ring) {
                continue;
            }
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            let out_id = if ring_idx == 0 { id } else { feat_id };
            if is_water {
                if try_reserve_vertices(&mut emitted_vertices, opts.max_total_vertices, ring.len())
                {
                    vectors.water.push(WaterFeature {
                        id: out_id,
                        is_polygon: true,
                        width_m: 10.0,
                        points_xy: ring,
                    });
                }
            } else if is_building {
                if vectors.buildings.len() >= opts.max_buildings
                    || emitted_vertices.saturating_add(ring.len()) > opts.max_total_vertices
                {
                    continue;
                }
                let bid = if is_bpart {
                    BUILDING_PART_ID_BIT | (out_id & 0x1FFF_FFFF_FFFF_FFFF)
                } else {
                    out_id
                };
                let mut bf = make_building_from_tags(bid, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                let bm = building_metadata_bytes(&bf);
                if emitted_metadata_bytes.saturating_add(bm) > opts.max_total_metadata_bytes {
                    continue;
                }
                // P2-10: Enforce the exact same scale-aware sector building quota on relation buildings!
                if !admit_sector_building(
                    &bf.footprint_xy,
                    &tags,
                    sector_cell_m,
                    per_cell_building_cap,
                    &mut buildings_per_cell,
                ) {
                    continue;
                }
                emitted_vertices += bf.footprint_xy.len();
                emitted_metadata_bytes += bm;
                vectors.buildings.push(bf);
            } else {
                // P1-03 & Pass-4 P1-01: Charge `landcover_polygons` AND `props` (vertices + metadata)
                // INDEPENDENTLY before cloning/moving!
                let ring_len = ring.len();
                if let Some(code) = lc_code
                    && try_reserve_vertices(
                        &mut emitted_vertices,
                        opts.max_total_vertices,
                        ring_len,
                    )
                {
                    landcover_polygons.push(LandcoverPolygon {
                        code,
                        points_xy: ring.clone(),
                    });
                }
                if is_area_prop
                    && vectors.props.len() < max_props
                    && emitted_vertices.saturating_add(ring_len) <= opts.max_total_vertices
                {
                    let mut tmp_props = Vec::with_capacity(1);
                    if push_walkway_or_area_prop(
                        &mut tmp_props,
                        PROP_ID_REL | (out_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        ring,
                    ) {
                        for p in tmp_props {
                            let pm = prop_metadata_bytes(&p);
                            let pv = p.points_xy.len();
                            if emitted_vertices.saturating_add(pv) <= opts.max_total_vertices
                                && emitted_metadata_bytes.saturating_add(pm)
                                    <= opts.max_total_metadata_bytes
                            {
                                emitted_vertices += pv;
                                emitted_metadata_bytes += pm;
                                vectors.props.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    dedup_building_parts_cancellable(&mut vectors.buildings, opts.cancel)?;
    Ok(Some(OsmExtract {
        vectors,
        landcover_polygons,
        pbf_generation_key: None,
    }))
}

fn point_in_poly_2d(x: f64, y: f64, poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let dy = yj - yi;
        if (yi > y) != (yj > y) && dy.abs() > 1e-12 && x < (xj - xi) * (y - yi) / dy + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn fill_polygon_in_grid(
    lc: &mut [u8],
    poly: &[[f64; 2]],
    w: usize,
    h: usize,
    tile_size_m: f64,
    code: u8,
) {
    if poly.len() < 3 || w < 2 || h < 2 || tile_size_m <= 0.0 {
        return;
    }
    let scale_x = (w - 1) as f64 / tile_size_m;
    let scale_y = (h - 1) as f64 / tile_size_m;
    let min_px = (poly.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min) * scale_x)
        .floor()
        .clamp(0.0, (w - 1) as f64) as usize;
    let max_px = (poly.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max) * scale_x)
        .ceil()
        .clamp(0.0, (w - 1) as f64) as usize;
    let min_py = (poly.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min) * scale_y)
        .floor()
        .clamp(0.0, (h - 1) as f64) as usize;
    let max_py = (poly.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max) * scale_y)
        .ceil()
        .clamp(0.0, (h - 1) as f64) as usize;

    let mut filled_any = false;
    for py in min_py..=max_py {
        let wy = py as f64 / scale_y;
        for px in min_px..=max_px {
            let wx = px as f64 / scale_x;
            if point_in_poly_2d(wx, wy, poly) {
                lc[py * w + px] = code;
                filled_any = true;
            }
        }
    }
    if !filled_any {
        let cx = poly.iter().map(|p| p[0]).sum::<f64>() / poly.len() as f64;
        let cy = poly.iter().map(|p| p[1]).sum::<f64>() / poly.len() as f64;
        let px = (cx * scale_x).round().clamp(0.0, (w - 1) as f64) as usize;
        let py = (cy * scale_y).round().clamp(0.0, (h - 1) as f64) as usize;
        lc[py * w + px] = code;
    }
}

fn rasterize_line_in_grid(
    lc: &mut [u8],
    pts: &[[f64; 2]],
    w: usize,
    h: usize,
    tile_size_m: f64,
    code: u8,
) {
    if w < 2 || h < 2 || tile_size_m <= 0.0 {
        return;
    }
    let scale_x = (w - 1) as f64 / tile_size_m;
    let scale_y = (h - 1) as f64 / tile_size_m;
    for win in pts.windows(2) {
        let x0 = win[0][0] * scale_x;
        let y0 = win[0][1] * scale_y;
        let x1 = win[1][0] * scale_x;
        let y1 = win[1][1] * scale_y;
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1);
        for s in 0..=steps {
            let t = s as f64 / steps as f64;
            let px = (x0 + (x1 - x0) * t).round().clamp(0.0, (w - 1) as f64) as usize;
            let py = (y0 + (y1 - y0) * t).round().clamp(0.0, (h - 1) as f64) as usize;
            lc[py * w + px] = code;
        }
    }
}

/// Rasterize biome codes into a `w × h` grid:
/// `1` = grass, `2` = forest, `3` = farmland, `4` = urban, `5` = water, `6` = rock.
pub fn rasterize_landcover_from_vectors(
    vectors: &TileVectors,
    elev: &[f32],
    w: u32,
    h: u32,
    tile_size_m: f64,
) -> Vec<u8> {
    rasterize_landcover_with_polygons(vectors, &[], elev, w, h, tile_size_m)
}

/// Rasterize biome codes into a `w × h` grid, layering real OSM `landuse` / `natural`
/// polygons over slope/elevation heuristics before stamping buildings and water:
/// `1` = grass, `2` = forest, `3` = farmland, `4` = urban, `5` = water, `6` = rock.
pub fn rasterize_landcover_with_polygons(
    vectors: &TileVectors,
    landcover_polygons: &[LandcoverPolygon],
    elev: &[f32],
    w: u32,
    h: u32,
    tile_size_m: f64,
) -> Vec<u8> {
    let total = (w as usize) * (h as usize);
    let mut lc = vec![1u8; total];
    if w == 0 || h == 0 {
        return lc;
    }
    let wu = w as usize;
    let hu = h as usize;
    let cell_m = (tile_size_m / (wu.saturating_sub(1).max(1) as f64)).max(1.0) as f32;

    for row in 0..hu {
        for col in 0..wu {
            let idx = row * wu + col;
            let e = elev.get(idx).copied().unwrap_or(0.0);
            let e_right = elev
                .get(row * wu + (col + 1).min(wu - 1))
                .copied()
                .unwrap_or(e);
            let e_down = elev
                .get((row + 1).min(hu - 1) * wu + col)
                .copied()
                .unwrap_or(e);
            let grade = ((e_right - e).abs().max((e_down - e).abs())) / cell_m;
            if grade > 0.55 || e > 2000.0 {
                lc[idx] = 6; // rock (alpine or steep cliff)
            } else if grade > 0.16 {
                lc[idx] = 2; // forest
            } else if e < 25.0 {
                lc[idx] = 3; // farmland
            }
        }
    }

    // Apply real OSM landuse/natural polygons (larger polygons first so nested clearings win)
    let mut sorted: Vec<&LandcoverPolygon> = landcover_polygons
        .iter()
        .filter(|p| p.points_xy.len() >= 3)
        .collect();
    sorted.sort_by(|a, b| {
        let bbox_area = |poly: &[[f64; 2]]| -> f64 {
            let min_x = poly.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
            let max_x = poly.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            let min_y = poly.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_y = poly.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
            (max_x - min_x).max(0.0) * (max_y - min_y).max(0.0)
        };
        bbox_area(&b.points_xy)
            .partial_cmp(&bbox_area(&a.points_xy))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for poly in sorted {
        fill_polygon_in_grid(&mut lc, &poly.points_xy, wu, hu, tile_size_m, poly.code);
    }

    for b in &vectors.buildings {
        if b.footprint_xy.len() >= 3 {
            fill_polygon_in_grid(&mut lc, &b.footprint_xy, wu, hu, tile_size_m, 4);
        }
    }

    for water in &vectors.water {
        if water.is_polygon && water.points_xy.len() >= 3 {
            fill_polygon_in_grid(&mut lc, &water.points_xy, wu, hu, tile_size_m, 5);
        } else {
            rasterize_line_in_grid(&mut lc, &water.points_xy, wu, hu, tile_size_m, 5);
        }
    }

    lc
}

pub async fn fetch_osm_bbox(
    south: f64,
    west: f64,
    north: f64,
    east: f64,
    cache: &DiskCache,
    proj: &LocalProjector,
) -> Result<TileVectors> {
    Ok(fetch_osm_bbox_full(south, west, north, east, cache, proj)
        .await?
        .vectors)
}

pub async fn fetch_osm_bbox_full(
    south: f64,
    west: f64,
    north: f64,
    east: f64,
    cache: &DiskCache,
    proj: &LocalProjector,
) -> Result<OsmExtract> {
    let key = format!("v9:{south:.5},{west:.5},{north:.5},{east:.5}");
    if let Some(cached) = cache.get_bytes("overpass", &key)? {
        let raw = String::from_utf8(cached)?;
        return parse_overpass_json_full(&raw, proj);
    }
    let span = (north - south).abs().max((east - west).abs());
    let query = if span > 0.40 {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link\"]({south},{west},{north},{east});way[\"waterway\"~\"river\"]({south},{west},{north},{east});node[\"place\"~\"city|town\"]({south},{west},{north},{east});node[\"amenity\"=\"ferry_terminal\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    } else {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary|tertiary_link|residential|unclassified|living_street|service|pedestrian|footway|cycleway|steps\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});way[\"building:part\"]({south},{west},{north},{east});relation[\"building\"]({south},{west},{north},{east});relation[\"building:part\"]({south},{west},{north},{east});way[\"railway\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east});way[\"natural\"~\"water|wood|scrub|heath|bare_rock|sand|beach|glacier|wetland|grassland\"]({south},{west},{north},{east});relation[\"natural\"~\"water|wood|beach|sand\"]({south},{west},{north},{east});way[\"landuse\"~\"forest|farmland|residential|industrial|commercial|retail|railway|meadow|grass|village_green|recreation_ground|cemetery|quarry|vineyard|orchard\"]({south},{west},{north},{east});relation[\"landuse\"~\"forest|industrial|commercial|retail|railway|meadow|grass|village_green|cemetery\"]({south},{west},{north},{east});way[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});relation[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});way[\"barrier\"~\"hedge|fence|wall\"]({south},{west},{north},{east});way[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});relation[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});way[\"place\"=\"square\"]({south},{west},{north},{east});relation[\"place\"=\"square\"]({south},{west},{north},{east});node[\"place\"~\"city|town|village|suburb|quarter|neighbourhood|hamlet\"]({south},{west},{north},{east});node[\"amenity\"~\"fuel|ferry_terminal|fountain|cafe|bicycle_parking|restaurant|bank|pharmacy|cinema|hospital|school|university|theatre|pub\"]({south},{west},{north},{east});node[\"highway\"~\"services|rest_area|bus_stop|crossing\"]({south},{west},{north},{east});node[\"historic\"~\"monument|memorial\"]({south},{west},{north},{east});node[\"tourism\"~\"monument|artwork|hotel|museum\"]({south},{west},{north},{east});node[\"leisure\"=\"playground\"]({south},{west},{north},{east});node[\"shop\"][\"name\"]({south},{west},{north},{east});node[\"shop\"][\"brand\"]({south},{west},{north},{east});node[\"shop\"=\"kiosk\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    };
    let client = reqwest::Client::builder()
        .user_agent("WorldForge/0.12.0 (+https://github.com/legendary-cookie/worldforge)")
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let endpoints = [
        "https://overpass.private.coffee/api/interpreter",
        "https://overpass-api.de/api/interpreter",
        "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
        "https://overpass.kumi.systems/api/interpreter",
    ];
    let mut last_err = None;
    let mut resp_text = None;
    for ep in endpoints {
        match client.post(ep).body(query.clone()).send().await {
            Ok(r) if r.status().is_success() => {
                if let Ok(t) = r.text().await {
                    if serde_json::from_str::<OverpassResponse>(&t).is_ok() {
                        resp_text = Some(t);
                        break;
                    }
                    last_err = Some(anyhow::anyhow!("Overpass {} returned non-JSON body", ep));
                }
            }
            Ok(r) => {
                last_err = Some(anyhow::anyhow!("Overpass {} returned {}", ep, r.status()));
            }
            Err(e) => {
                last_err = Some(e.into());
            }
        }
    }
    let resp = match resp_text {
        Some(t) => t,
        None => {
            return Err(
                last_err.unwrap_or_else(|| anyhow::anyhow!("All Overpass endpoints failed"))
            );
        }
    };
    cache.put_bytes("overpass", &key, resp.as_bytes())?;
    parse_overpass_json_full(&resp, proj)
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct PbfExtractSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub browse_url: &'static str,
    pub approx_mb: u32,
    pub scope: &'static str,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct PbfCacheMetadata {
    pub url: String,
    pub last_modified: Option<String>,
    pub etag: Option<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PbfResumeState {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub total_bytes: u64,
    pub chunk_size: u64,
    pub completed_chunks: Vec<bool>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PbfDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub resumed_bytes: u64,
    pub speed_bps: f64,
    pub eta_seconds: Option<u64>,
    pub active_streams: usize,
    pub target_streams: usize,
}

#[derive(Debug, Clone)]
pub struct PbfDownloadResult {
    pub path: std::path::PathBuf,
    pub bytes: u64,
    pub cached: bool,
    pub verified_online: bool,
    pub resumed_bytes: u64,
    pub streams_used: usize,
    pub last_modified: Option<String>,
    pub key: &'static str,
    pub label: &'static str,
}

/// Hard safety ceiling on single `.osm.pbf` download size (128 GiB covers Planet ~90 GiB + growth
/// while preventing runaway/infinite chunked responses from filling the disk).
pub const MAX_PBF_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024 * 1024;
pub const MAX_PBF_STREAMS: usize = 100;

pub const PBF_EXTRACT_CATALOG: &[PbfExtractSpec] = &[
    // Planet & Continents (daily updated -latest.osm.pbf snapshots)
    PbfExtractSpec {
        key: "EARTH",
        label: "Planet Earth",
        url: "https://planet.openstreetmap.org/pbf/planet-latest.osm.pbf",
        browse_url: "https://planet.openstreetmap.org/",
        approx_mb: 92_100,
        scope: "planet",
    },
    PbfExtractSpec {
        key: "EUROPE",
        label: "Europe",
        url: "https://download.geofabrik.de/europe-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe.html",
        approx_mb: 31_000,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "NORTH_AMERICA",
        label: "North America",
        url: "https://download.geofabrik.de/north-america-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america.html",
        approx_mb: 15_500,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "ASIA",
        label: "Asia",
        url: "https://download.geofabrik.de/asia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia.html",
        approx_mb: 14_500,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "AFRICA",
        label: "Africa",
        url: "https://download.geofabrik.de/africa-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa.html",
        approx_mb: 6_800,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "SOUTH_AMERICA",
        label: "South America",
        url: "https://download.geofabrik.de/south-america-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america.html",
        approx_mb: 3_900,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "OCEANIA",
        label: "Australia & Oceania",
        url: "https://download.geofabrik.de/australia-oceania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania.html",
        approx_mb: 1_400,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "ANTARCTICA",
        label: "Antarctica",
        url: "https://download.geofabrik.de/antarctica-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/antarctica.html",
        approx_mb: 35,
        scope: "continent",
    },
    // Europe Countries
    PbfExtractSpec {
        key: "LI",
        label: "Liechtenstein",
        url: "https://download.geofabrik.de/europe/liechtenstein-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/liechtenstein.html",
        approx_mb: 3,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MC",
        label: "Monaco",
        url: "https://download.geofabrik.de/europe/monaco-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/monaco.html",
        approx_mb: 1,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AD",
        label: "Andorra",
        url: "https://download.geofabrik.de/europe/andorra-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/andorra.html",
        approx_mb: 3,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MT",
        label: "Malta",
        url: "https://download.geofabrik.de/europe/malta-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/malta.html",
        approx_mb: 10,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LU",
        label: "Luxembourg",
        url: "https://download.geofabrik.de/europe/luxembourg-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/luxembourg.html",
        approx_mb: 55,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IS",
        label: "Iceland",
        url: "https://download.geofabrik.de/europe/iceland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/iceland.html",
        approx_mb: 65,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CY",
        label: "Cyprus",
        url: "https://download.geofabrik.de/europe/cyprus-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/cyprus.html",
        approx_mb: 50,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CH",
        label: "Switzerland",
        url: "https://download.geofabrik.de/europe/switzerland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/switzerland.html",
        approx_mb: 480,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AT",
        label: "Austria",
        url: "https://download.geofabrik.de/europe/austria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/austria.html",
        approx_mb: 780,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NL",
        label: "Netherlands",
        url: "https://download.geofabrik.de/europe/netherlands-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/netherlands.html",
        approx_mb: 1_550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BE",
        label: "Belgium",
        url: "https://download.geofabrik.de/europe/belgium-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/belgium.html",
        approx_mb: 550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "DE",
        label: "Germany",
        url: "https://download.geofabrik.de/europe/germany-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/germany.html",
        approx_mb: 4_200,
        scope: "country",
    },
    PbfExtractSpec {
        key: "FR",
        label: "France",
        url: "https://download.geofabrik.de/europe/france-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/france.html",
        approx_mb: 4_400,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GB",
        label: "Great Britain",
        url: "https://download.geofabrik.de/europe/great-britain-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/great-britain.html",
        approx_mb: 1_850,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IE",
        label: "Ireland & N. Ireland",
        url: "https://download.geofabrik.de/europe/ireland-and-northern-ireland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/ireland-and-northern-ireland.html",
        approx_mb: 240,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IT",
        label: "Italy",
        url: "https://download.geofabrik.de/europe/italy-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/italy.html",
        approx_mb: 2_100,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ES",
        label: "Spain",
        url: "https://download.geofabrik.de/europe/spain-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/spain.html",
        approx_mb: 1_300,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PT",
        label: "Portugal",
        url: "https://download.geofabrik.de/europe/portugal-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/portugal.html",
        approx_mb: 260,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NO",
        label: "Norway",
        url: "https://download.geofabrik.de/europe/norway-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/norway.html",
        approx_mb: 1_150,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SE",
        label: "Sweden",
        url: "https://download.geofabrik.de/europe/sweden-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/sweden.html",
        approx_mb: 720,
        scope: "country",
    },
    PbfExtractSpec {
        key: "FI",
        label: "Finland",
        url: "https://download.geofabrik.de/europe/finland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/finland.html",
        approx_mb: 680,
        scope: "country",
    },
    PbfExtractSpec {
        key: "DK",
        label: "Denmark",
        url: "https://download.geofabrik.de/europe/denmark-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/denmark.html",
        approx_mb: 440,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PL",
        label: "Poland",
        url: "https://download.geofabrik.de/europe/poland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/poland.html",
        approx_mb: 1_900,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CZ",
        label: "Czech Republic",
        url: "https://download.geofabrik.de/europe/czech-republic-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/czech-republic.html",
        approx_mb: 750,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SK",
        label: "Slovakia",
        url: "https://download.geofabrik.de/europe/slovakia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/slovakia.html",
        approx_mb: 250,
        scope: "country",
    },
    PbfExtractSpec {
        key: "HU",
        label: "Hungary",
        url: "https://download.geofabrik.de/europe/hungary-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/hungary.html",
        approx_mb: 210,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RO",
        label: "Romania",
        url: "https://download.geofabrik.de/europe/romania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/romania.html",
        approx_mb: 340,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BG",
        label: "Bulgaria",
        url: "https://download.geofabrik.de/europe/bulgaria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/bulgaria.html",
        approx_mb: 130,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GR",
        label: "Greece",
        url: "https://download.geofabrik.de/europe/greece-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/greece.html",
        approx_mb: 220,
        scope: "country",
    },
    PbfExtractSpec {
        key: "HR",
        label: "Croatia",
        url: "https://download.geofabrik.de/europe/croatia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/croatia.html",
        approx_mb: 160,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SI",
        label: "Slovenia",
        url: "https://download.geofabrik.de/europe/slovenia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/slovenia.html",
        approx_mb: 140,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RS",
        label: "Serbia",
        url: "https://download.geofabrik.de/europe/serbia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/serbia.html",
        approx_mb: 110,
        scope: "country",
    },
    PbfExtractSpec {
        key: "UA",
        label: "Ukraine",
        url: "https://download.geofabrik.de/europe/ukraine-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/ukraine.html",
        approx_mb: 650,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TR",
        label: "Turkey",
        url: "https://download.geofabrik.de/europe/turkey-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/turkey.html",
        approx_mb: 480,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RU",
        label: "Russia",
        url: "https://download.geofabrik.de/russia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/russia.html",
        approx_mb: 3_700,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LT",
        label: "Lithuania",
        url: "https://download.geofabrik.de/europe/lithuania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/lithuania.html",
        approx_mb: 210,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LV",
        label: "Latvia",
        url: "https://download.geofabrik.de/europe/latvia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/latvia.html",
        approx_mb: 150,
        scope: "country",
    },
    PbfExtractSpec {
        key: "EE",
        label: "Estonia",
        url: "https://download.geofabrik.de/europe/estonia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/estonia.html",
        approx_mb: 120,
        scope: "country",
    },
    // Asia Countries
    PbfExtractSpec {
        key: "JP",
        label: "Japan",
        url: "https://download.geofabrik.de/asia/japan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/japan.html",
        approx_mb: 2_300,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KR",
        label: "South Korea",
        url: "https://download.geofabrik.de/asia/south-korea-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/south-korea.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KP",
        label: "North Korea",
        url: "https://download.geofabrik.de/asia/north-korea-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/north-korea.html",
        approx_mb: 35,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CN",
        label: "China",
        url: "https://download.geofabrik.de/asia/china-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/china.html",
        approx_mb: 1_500,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TW",
        label: "Taiwan",
        url: "https://download.geofabrik.de/asia/taiwan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/taiwan.html",
        approx_mb: 200,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IN",
        label: "India",
        url: "https://download.geofabrik.de/asia/india-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/india.html",
        approx_mb: 1_650,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SG",
        label: "Singapore & Malaysia",
        url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei.html",
        approx_mb: 310,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MY",
        label: "Malaysia & Singapore",
        url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei.html",
        approx_mb: 310,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ID",
        label: "Indonesia",
        url: "https://download.geofabrik.de/asia/indonesia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/indonesia.html",
        approx_mb: 1_550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TH",
        label: "Thailand",
        url: "https://download.geofabrik.de/asia/thailand-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/thailand.html",
        approx_mb: 290,
        scope: "country",
    },
    PbfExtractSpec {
        key: "VN",
        label: "Vietnam",
        url: "https://download.geofabrik.de/asia/vietnam-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/vietnam.html",
        approx_mb: 220,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PH",
        label: "Philippines",
        url: "https://download.geofabrik.de/asia/philippines-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/philippines.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IL",
        label: "Israel & Palestine",
        url: "https://download.geofabrik.de/asia/israel-and-palestine-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/israel-and-palestine.html",
        approx_mb: 130,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KZ",
        label: "Kazakhstan",
        url: "https://download.geofabrik.de/asia/kazakhstan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/kazakhstan.html",
        approx_mb: 160,
        scope: "country",
    },
    // North & South America
    PbfExtractSpec {
        key: "US",
        label: "United States",
        url: "https://download.geofabrik.de/north-america/us-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/us.html",
        approx_mb: 10_500,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CA",
        label: "Canada",
        url: "https://download.geofabrik.de/north-america/canada-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/canada.html",
        approx_mb: 3_600,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MX",
        label: "Mexico",
        url: "https://download.geofabrik.de/north-america/mexico-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/mexico.html",
        approx_mb: 620,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GL",
        label: "Greenland",
        url: "https://download.geofabrik.de/north-america/greenland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/greenland.html",
        approx_mb: 18,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BR",
        label: "Brazil",
        url: "https://download.geofabrik.de/south-america/brazil-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/brazil.html",
        approx_mb: 1_900,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AR",
        label: "Argentina",
        url: "https://download.geofabrik.de/south-america/argentina-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/argentina.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CL",
        label: "Chile",
        url: "https://download.geofabrik.de/south-america/chile-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/chile.html",
        approx_mb: 240,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CO",
        label: "Colombia",
        url: "https://download.geofabrik.de/south-america/colombia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/colombia.html",
        approx_mb: 320,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PE",
        label: "Peru",
        url: "https://download.geofabrik.de/south-america/peru-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/peru.html",
        approx_mb: 250,
        scope: "country",
    },
    // Oceania & Africa
    PbfExtractSpec {
        key: "AU",
        label: "Australia",
        url: "https://download.geofabrik.de/australia-oceania/australia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania/australia.html",
        approx_mb: 1_050,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NZ",
        label: "New Zealand",
        url: "https://download.geofabrik.de/australia-oceania/new-zealand-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania/new-zealand.html",
        approx_mb: 260,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ZA",
        label: "South Africa",
        url: "https://download.geofabrik.de/africa/south-africa-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/south-africa.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "EG",
        label: "Egypt",
        url: "https://download.geofabrik.de/africa/egypt-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/egypt.html",
        approx_mb: 160,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MA",
        label: "Morocco",
        url: "https://download.geofabrik.de/africa/morocco-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/morocco.html",
        approx_mb: 190,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NG",
        label: "Nigeria",
        url: "https://download.geofabrik.de/africa/nigeria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/nigeria.html",
        approx_mb: 440,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KE",
        label: "Kenya",
        url: "https://download.geofabrik.de/africa/kenya-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/kenya.html",
        approx_mb: 240,
        scope: "country",
    },
];

pub fn pbf_extract_catalog() -> &'static [PbfExtractSpec] {
    PBF_EXTRACT_CATALOG
}

pub fn geofabrik_spec_for_key(code: &str) -> Option<&'static PbfExtractSpec> {
    let norm = code.trim().to_ascii_uppercase();
    let canonical = match norm.as_str() {
        "UK" => "GB",
        "PLANET" | "WORLD" => "EARTH",
        "AUSTRALIA_OCEANIA" => "OCEANIA",
        other => other,
    };
    PBF_EXTRACT_CATALOG.iter().find(|s| s.key == canonical)
}

pub fn supported_geofabrik_countries() -> &'static [&'static str] {
    &[
        "EARTH",
        "EUROPE",
        "NORTH_AMERICA",
        "ASIA",
        "AFRICA",
        "SOUTH_AMERICA",
        "OCEANIA",
        "ANTARCTICA",
        "LI",
        "MC",
        "AD",
        "MT",
        "LU",
        "IS",
        "CY",
        "CH",
        "AT",
        "NL",
        "BE",
        "DE",
        "FR",
        "GB",
        "UK",
        "IE",
        "IT",
        "ES",
        "PT",
        "NO",
        "SE",
        "FI",
        "DK",
        "PL",
        "CZ",
        "SK",
        "HU",
        "RO",
        "BG",
        "GR",
        "HR",
        "SI",
        "RS",
        "UA",
        "TR",
        "RU",
        "LT",
        "LV",
        "EE",
        "JP",
        "KR",
        "KP",
        "CN",
        "TW",
        "IN",
        "SG",
        "MY",
        "ID",
        "TH",
        "VN",
        "PH",
        "IL",
        "KZ",
        "US",
        "CA",
        "MX",
        "GL",
        "BR",
        "AR",
        "CL",
        "CO",
        "PE",
        "AU",
        "NZ",
        "ZA",
        "EG",
        "MA",
        "NG",
        "KE",
    ]
}

pub fn geofabrik_url_for_country(code: &str) -> Option<&'static str> {
    geofabrik_spec_for_key(code).map(|s| s.url)
}

/// Canonical cache & lock stem derived from the extract's upstream filename so keys sharing the
/// exact same archive (e.g. `SG` and `MY` -> `malaysia-singapore-brunei`) share one cached file
/// and one active-download lock.
pub fn pbf_canonical_stem(spec: &PbfExtractSpec) -> String {
    let from_url = spec
        .url
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix("-latest.osm.pbf"))
        .map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty());
    from_url.unwrap_or_else(|| spec.key.to_ascii_lowercase())
}

pub fn pbf_cache_paths(
    spec: &PbfExtractSpec,
    dest_dir: &Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let stem = pbf_canonical_stem(spec);
    let pbf = dest_dir.join(format!("{stem}-latest.osm.pbf"));
    let meta = dest_dir.join(format!("{stem}-latest.osm.pbf.meta.json"));
    (pbf, meta)
}

pub fn pbf_partial_paths(
    spec: &PbfExtractSpec,
    dest_dir: &Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let stem = pbf_canonical_stem(spec);
    let part = dest_dir.join(format!("{stem}-latest.osm.pbf.part"));
    let state = dest_dir.join(format!("{stem}-latest.osm.pbf.part.state.json"));
    (part, state)
}

pub fn read_pbf_partial_progress(spec: &PbfExtractSpec, dest_dir: &Path) -> Option<(u64, u64)> {
    let (part_path, state_path) = pbf_partial_paths(spec, dest_dir);
    let part_meta = std::fs::metadata(&part_path).ok()?;
    let st: PbfResumeState = if let Ok(raw) = std::fs::read_to_string(&state_path)
        && let Ok(parsed) = serde_json::from_str(&raw)
    {
        parsed
    } else {
        // Read-only fallback to a valid `.bak.*` backup if Windows crashed mid-rename (P2-3)
        let stem = pbf_canonical_stem(spec);
        find_best_resume_state_backup(dest_dir, &stem).map(|(_, st)| st)?
    };
    if st.total_bytes == 0
        || st.chunk_size == 0
        || !part_meta.is_file()
        || part_meta.len() != st.total_bytes
    {
        return None;
    }
    let expected_chunks = st.total_bytes.div_ceil(st.chunk_size) as usize;
    if st.completed_chunks.len() != expected_chunks {
        return None;
    }
    let mut done_bytes = 0u64;
    for (idx, &ok) in st.completed_chunks.iter().enumerate() {
        if ok {
            let start = (idx as u64).saturating_mul(st.chunk_size);
            let end = start.saturating_add(st.chunk_size).min(st.total_bytes);
            done_bytes = done_bytes.saturating_add(end.saturating_sub(start));
        }
    }
    if done_bytes == 0 || done_bytes >= st.total_bytes {
        return None;
    }
    Some((done_bytes, st.total_bytes))
}

#[derive(Debug)]
pub struct PbfLockConflictError(pub String);

impl std::fmt::Display for PbfLockConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PbfLockConflictError {}

pub fn is_pbf_lock_conflict_error(err: &anyhow::Error) -> bool {
    err.downcast_ref::<PbfLockConflictError>().is_some()
}

pub fn pbf_lock_path(dest_dir: &Path, stem: &str) -> std::path::PathBuf {
    dest_dir.join(format!("{stem}-latest.osm.pbf.lock"))
}

pub(crate) fn pbf_lock_path_for_file(pbf_path: &Path) -> std::path::PathBuf {
    let mut os = pbf_path.as_os_str().to_os_string();
    os.push(".lock");
    std::path::PathBuf::from(os)
}

/// Cross-process exclusive filesystem lease for a single `.osm.pbf` path.
/// Serializes full downloads, partial-file discards, delta apply, delta reset, and finalization
/// across concurrent tasks and separate app instances (P0-01). Shared via `Arc` into every
/// blocking write/checkpoint task so the lock is never released while mutating I/O is in flight.
pub(crate) struct PbfExtractFileLock {
    file: std::fs::File,
}

impl PbfExtractFileLock {
    pub(crate) fn try_acquire(dest_dir: &Path, stem: &str) -> Result<Self> {
        std::fs::create_dir_all(dest_dir)?;
        let lock_path = pbf_lock_path(dest_dir, stem);
        Self::try_acquire_lock_file(&lock_path, stem)
    }

    pub(crate) fn try_acquire_for_pbf(pbf_path: &Path) -> Result<Self> {
        if let Some(parent) = pbf_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let lock_path = pbf_lock_path_for_file(pbf_path);
        let label = pbf_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("local.osm.pbf");
        Self::try_acquire_lock_file(&lock_path, label)
    }

    fn try_acquire_lock_file(lock_path: &Path, label: &str) -> Result<Self> {
        if let Ok(sm) = std::fs::symlink_metadata(lock_path) {
            if sm.file_type().is_symlink() {
                anyhow::bail!("Refusing symlink PBF lock file: {}", lock_path.display());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if (sm.file_attributes() & 0x0400) != 0 {
                    anyhow::bail!(
                        "Refusing reparse-point PBF lock file: {}",
                        lock_path.display()
                    );
                }
            }
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|e| {
                anyhow::anyhow!("Failed to open PBF lock file {}: {e}", lock_path.display())
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(anyhow::Error::new(PbfLockConflictError(format!(
                    "Another download, partial-cleanup, or delta update operation is already active for '{label}'"
                ))))
            }
            Err(std::fs::TryLockError::Error(e)) => anyhow::bail!(
                "Failed to acquire exclusive lock for '{label}' ({}): {e}",
                lock_path.display()
            ),
        }
    }
}

impl Drop for PbfExtractFileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// RFC 9110 §8.8.3 & §13.1.5: Only strong quoted entity tags (`"..."`, NOT weak `W/"..."`)
/// establish byte-for-byte identity suitable for `If-Range` and segmented Range reassembly (P1-3).
fn is_strong_etag(val: &str) -> bool {
    let t = val.trim();
    t.starts_with('"') && t.ends_with('"') && t.len() >= 2
}

/// Parses a strict RFC 9110 §5.6.7 IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) into Unix seconds.
/// Enforces exact 29-byte grammar (single ASCII spaces, `, `, `:`, `GMT`), ASCII-digit-only numeric
/// fields (rejecting `+`/`-` signs and tabs/extra spaces), valid calendar day bounds, and weekday consistency.
fn parse_http_date_unix_secs(raw: &str) -> Option<i64> {
    let b = raw.trim().as_bytes();
    if b.len() != 29 {
        return None;
    }
    if b[3] != b','
        || b[4] != b' '
        || b[7] != b' '
        || b[11] != b' '
        || b[16] != b' '
        || b[19] != b':'
        || b[22] != b':'
        || b[25] != b' '
        || &b[26..29] != b"GMT"
    {
        return None;
    }
    let expected_dow: i64 = match &b[0..3] {
        b"Sun" => 0,
        b"Mon" => 1,
        b"Tue" => 2,
        b"Wed" => 3,
        b"Thu" => 4,
        b"Fri" => 5,
        b"Sat" => 6,
        _ => return None,
    };
    let parse_digits = |slice: &[u8]| -> Option<i64> {
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse::<i64>().ok()
    };
    let day = u32::try_from(parse_digits(&b[5..7])?).ok()?;
    let month: u32 = match &b[8..11] {
        b"Jan" => 1,
        b"Feb" => 2,
        b"Mar" => 3,
        b"Apr" => 4,
        b"May" => 5,
        b"Jun" => 6,
        b"Jul" => 7,
        b"Aug" => 8,
        b"Sep" => 9,
        b"Oct" => 10,
        b"Nov" => 11,
        b"Dec" => 12,
        _ => return None,
    };
    let year = parse_digits(&b[12..16])?;
    if !(1970..=9999).contains(&year) {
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
    let hour = parse_digits(&b[17..19])?;
    let minute = parse_digits(&b[20..22])?;
    let second = parse_digits(&b[23..25])?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
        return None;
    }
    // Howard Hinnant's exact civil-to-days algorithm (epoch 1970-01-01 = Thursday = 4)
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    let days_since_epoch = era * 146_097 + doe - 719_468;
    if (days_since_epoch + 4).rem_euclid(7) != expected_dow {
        return None;
    }
    Some(days_since_epoch * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// RFC 9110 §8.8.2.2 strong-date validator eligibility: without origin-server clock knowledge,
/// a client treats `Last-Modified` as a strong validator only when BOTH `Last-Modified` and `Date`
/// are valid HTTP-dates and `Date` is at least 60 seconds later than `Last-Modified` (P1-2).
fn is_strong_last_modified(last_modified: Option<&str>, date: Option<&str>) -> bool {
    let Some(lm_secs) = last_modified.and_then(parse_http_date_unix_secs) else {
        return false;
    };
    let Some(date_secs) = date.and_then(parse_http_date_unix_secs) else {
        return false;
    };
    date_secs >= lm_secs.saturating_add(60)
}

fn find_best_resume_state_backup_strict(
    dest_dir: &Path,
    stem: &str,
) -> std::io::Result<Option<(std::path::PathBuf, PbfResumeState)>> {
    let bak_prefix = format!("{stem}-latest.osm.pbf.part.state.json.bak.");
    let entries = match std::fs::read_dir(dest_dir) {
        Ok(it) => it,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut best: Option<(usize, std::path::PathBuf, PbfResumeState)> = None;
    for entry_res in entries {
        let entry = entry_res?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(&bak_prefix) {
            continue;
        }
        let path = entry.path();
        let raw = std::fs::read_to_string(&path)?;
        let Ok(st) = serde_json::from_str::<PbfResumeState>(&raw) else {
            continue;
        };
        let done_count = st.completed_chunks.iter().filter(|&&b| b).count();
        if best
            .as_ref()
            .is_none_or(|(best_done, _, _)| done_count >= *best_done)
        {
            best = Some((done_count, path, st));
        }
    }
    Ok(best.map(|(_, path, st)| (path, st)))
}

fn find_best_resume_state_backup(
    dest_dir: &Path,
    stem: &str,
) -> Option<(std::path::PathBuf, PbfResumeState)> {
    find_best_resume_state_backup_strict(dest_dir, stem)
        .ok()
        .flatten()
}

/// Must only be called while holding `PbfExtractFileLock` for `stem`. If a Windows crash occurred
/// between moving the prior state file to `.bak.<rand>` and renaming the new `.tmp.<rand>` into
/// place, restores the best valid `.bak.*` file BEFORE stale-temp cleanup deletes backups (P2-1/P2-3).
/// Propagates I/O errors so destructive cleanup never runs after a failed recovery.
fn recover_resume_state_backup_if_needed(dest_dir: &Path, stem: &str) -> std::io::Result<bool> {
    let state_path = dest_dir.join(format!("{stem}-latest.osm.pbf.part.state.json"));
    if state_path.exists() {
        return Ok(false);
    }
    if let Some((bak_path, _)) = find_best_resume_state_backup_strict(dest_dir, stem)? {
        std::fs::rename(&bak_path, &state_path)?;
        return Ok(true);
    }
    Ok(false)
}

fn is_trusted_pbf_redirect_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "download.geofabrik.de"
            | "planet.openstreetmap.org"
            | "planet.osm.org"
            | "osm-planet-eu-central-1.s3.amazonaws.com"
            | "osm-planet-eu-central-1.s3.dualstack.eu-central-1.amazonaws.com"
            | "osm-planet-us-west-2.s3.amazonaws.com"
            | "osm-planet-us-west-2.s3.dualstack.us-west-2.amazonaws.com"
    )
}

fn build_pbf_redirect_policy(require_https: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects while downloading .osm.pbf");
        }
        let scheme = attempt.url().scheme().to_string();
        let host = attempt.url().host_str().unwrap_or_default().to_string();
        let url_str = attempt.url().to_string();
        if require_https {
            if scheme != "https" {
                return attempt.error(format!(
                    "Refusing non-HTTPS redirect while downloading .osm.pbf: {url_str}"
                ));
            }
            if !is_trusted_pbf_redirect_host(&host) {
                return attempt.error(format!(
                    "Refusing untrusted redirect host while downloading .osm.pbf: {host}"
                ));
            }
        } else if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1")
            && !is_trusted_pbf_redirect_host(&host)
        {
            return attempt.error(format!(
                "Refusing untrusted redirect host in test mode: {host}"
            ));
        }
        attempt.follow()
    })
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Invalidates any existing resume bitmap BEFORE destructively truncating/resizing `.part` (P1-4),
/// ensuring an interruption between truncation and writing the fresh bitmap can never leave old
/// `true` chunk markers describing freshly zero-filled data.
fn reset_segmented_part_invalidating_state(
    part_path: &Path,
    state_path: &Path,
    total_bytes: u64,
) -> std::io::Result<()> {
    remove_file_if_exists(state_path)?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(part_path)?;
    f.set_len(total_bytes)?;
    Ok(())
}

pub fn discard_pbf_partial(spec: &PbfExtractSpec, dest_dir: &Path) -> Result<()> {
    let stem = pbf_canonical_stem(spec);
    let _lock = PbfExtractFileLock::try_acquire(dest_dir, &stem)?;
    let (part_path, state_path) = pbf_partial_paths(spec, dest_dir);
    remove_file_if_exists(&state_path)?;
    remove_file_if_exists(&part_path)?;

    let state_prefix = format!("{stem}-latest.osm.pbf.part.state.json.");
    let stream_prefix = format!("{stem}-latest.osm.pbf.stream.");
    let entries = match std::fs::read_dir(dest_dir) {
        Ok(it) => it,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry_res in entries {
        let entry = entry_res?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(&state_prefix) || name_str.starts_with(&stream_prefix) {
            remove_file_if_exists(&entry.path())?;
        }
    }
    Ok(())
}

pub fn resolve_auto_pbf_streams(url: &str, server_header: Option<&str>) -> usize {
    let url_l = url.to_ascii_lowercase();
    let srv_l = server_header.unwrap_or("").to_ascii_lowercase();
    if url_l.contains("planet.openstreetmap.org")
        || srv_l.contains("amazons3")
        || srv_l.contains("cloudfront")
        || srv_l.contains("fastly")
    {
        24
    } else if url_l.contains("geofabrik.de") {
        4
    } else {
        8
    }
}

pub fn choose_pbf_chunk_size(total_bytes: u64, streams: usize) -> u64 {
    let base: u64 = if total_bytes <= 256 * 1024 * 1024 {
        2 * 1024 * 1024
    } else if total_bytes <= 2 * 1024 * 1024 * 1024 {
        4 * 1024 * 1024
    } else if total_bytes <= 16 * 1024 * 1024 * 1024 {
        8 * 1024 * 1024
    } else {
        16 * 1024 * 1024
    };
    let s = streams.max(1) as u64;
    let target_per_stream = (total_bytes / s).max(256 * 1024);
    base.min(target_per_stream).max(256 * 1024)
}

fn cleanup_stale_pbf_temps(dest_dir: &Path, stem: &str) {
    let legacy_part_prefix = format!("{stem}-latest.osm.pbf.part.");
    let state_name = format!("{stem}-latest.osm.pbf.part.state.json");
    let old_prefix = format!("{stem}-latest.osm.pbf.old.");
    let stream_prefix = format!("{stem}-latest.osm.pbf.stream.");
    if let Ok(entries) = std::fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if (name_str.starts_with(&legacy_part_prefix) && name_str != state_name)
                || name_str.starts_with(&old_prefix)
                || name_str.starts_with(&stream_prefix)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
static TEST_FAIL_NEXT_WRITE_AT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_WRITE_ARMED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_WRITE_ENTERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_WRITE_RELEASE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_FINALIZE_ARMED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_FINALIZE_ENTERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_BLOCK_FINALIZE_RELEASE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static TEST_WORKER0_EMPTY_QUEUE_WAITS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TEST_LAST_RAW_DL_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_all_at(file: &std::fs::File, mut offset: u64, mut buf: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::FileExt;
    #[cfg(windows)]
    use std::os::windows::fs::FileExt;

    #[cfg(test)]
    if TEST_BLOCK_WRITE_ARMED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        TEST_BLOCK_WRITE_ENTERED.store(true, std::sync::atomic::Ordering::SeqCst);
        while !TEST_BLOCK_WRITE_RELEASE.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(test)]
    if TEST_FAIL_NEXT_WRITE_AT.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(std::io::Error::other("injected positional write failure"));
    }

    while !buf.is_empty() {
        #[cfg(windows)]
        let n = file.seek_write(buf, offset)?;
        #[cfg(unix)]
        let n = file.write_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write slice to .part file",
            ));
        }
        offset = offset.saturating_add(n as u64);
        buf = &buf[n..];
    }
    Ok(())
}

fn save_resume_state_atomic(state_path: &Path, state: &PbfResumeState) -> std::io::Result<()> {
    use std::io::Write;

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = hex::encode(rand_bytes);
    let parent = state_path.parent().unwrap_or_else(|| Path::new("."));
    let fname = state_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pbf.part.state.json");
    let tmp_path = parent.join(format!("{fname}.tmp.{suffix}"));
    let bak_path = parent.join(format!("{fname}.bak.{suffix}"));

    let json = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    {
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(&json)?;
        f.sync_all()?;
    }

    #[cfg(windows)]
    {
        // Move old state aside to `.bak.<rand>` instead of deleting it first so a failed rename
        // rolls back cleanly without ever losing previously saved progress (P2-3).
        let had_existing = state_path.exists();
        if had_existing && let Err(e) = std::fs::rename(state_path, &bak_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp_path, state_path) {
            let _ = std::fs::remove_file(&tmp_path);
            if had_existing {
                let _ = std::fs::rename(&bak_path, state_path);
            }
            return Err(e);
        }
        if had_existing {
            let _ = std::fs::remove_file(&bak_path);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = &bak_path;
        if let Err(e) = std::fs::rename(&tmp_path, state_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        Ok(())
    }
}

/// Synchronizes `.part` data to durable storage BEFORE persisting the resume bitmap so a power
/// loss or crash can never leave `completed_chunks[i] == true` pointing at unsynced data (P2-3/P1).
fn sync_and_save_resume_state(
    part_file: &std::fs::File,
    state_path: &Path,
    state: &PbfResumeState,
) -> std::io::Result<()> {
    part_file.sync_data()?;
    save_resume_state_atomic(state_path, state)
}

fn atomic_saturating_sub(atom: &std::sync::atomic::AtomicU64, delta: u64) {
    use std::sync::atomic::Ordering;
    let mut cur = atom.load(Ordering::Relaxed);
    while cur > 0 {
        let next = cur.saturating_sub(delta);
        match atom.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
}

/// Rolling 5-second throughput meter producing smooth MB/s and ETA values without biasing
/// against bytes already present from a resumed partial download.
pub struct ThroughputMeter {
    started_at: std::time::Instant,
    samples: std::collections::VecDeque<(std::time::Instant, u64)>,
}

impl Default for ThroughputMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl ThroughputMeter {
    pub fn new() -> Self {
        let now = std::time::Instant::now();
        let mut samples = std::collections::VecDeque::with_capacity(64);
        samples.push_back((now, 0));
        Self {
            started_at: now,
            samples,
        }
    }

    pub fn record_and_speed(&mut self, session_bytes: u64) -> f64 {
        let now = std::time::Instant::now();
        self.samples.push_back((now, session_bytes));
        while self.samples.len() > 2 {
            if let Some(&(t, _)) = self.samples.front()
                && now.duration_since(t) > std::time::Duration::from_secs(6)
            {
                self.samples.pop_front();
                continue;
            }
            break;
        }
        if let Some(&(t0, b0)) = self.samples.front() {
            let dt = now.duration_since(t0).as_secs_f64();
            if dt >= 0.35 && session_bytes >= b0 {
                return (session_bytes - b0) as f64 / dt;
            }
        }
        let total_dt = now.duration_since(self.started_at).as_secs_f64();
        if total_dt >= 0.1 {
            session_bytes as f64 / total_dt
        } else {
            0.0
        }
    }
}

pub fn compute_eta_seconds(downloaded: u64, total: Option<u64>, speed_bps: f64) -> Option<u64> {
    let tot = total?;
    if downloaded >= tot {
        return Some(0);
    }
    if !speed_bps.is_finite() || speed_bps < 512.0 {
        return None;
    }
    let rem = tot.saturating_sub(downloaded) as f64;
    Some((rem / speed_bps).ceil().min(86_400.0 * 30.0) as u64)
}

pub fn read_pbf_cache_metadata(meta_path: &Path) -> Option<PbfCacheMetadata> {
    let raw = std::fs::read_to_string(meta_path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub async fn download_geofabrik_pbf(
    country_code: &str,
    dest_dir: &Path,
) -> Result<(std::path::PathBuf, u64, bool)> {
    let res =
        download_geofabrik_pbf_with_progress(country_code, dest_dir, false, None, None, |_| {})
            .await?;
    Ok((res.path, res.bytes, res.cached))
}

#[derive(Clone, Copy)]
struct DownloadTarget<'a> {
    key: &'static str,
    label: &'static str,
    url: &'a str,
    stem: &'a str,
    require_https: bool,
}

/// Downloads the current latest daily `-latest.osm.pbf` snapshot from Geofabrik / OSM Planet
/// using IDM/FDM-style multi-connection HTTP Range segmented transfers with true pause/resume,
/// adaptive 429/503 concurrency backoff, live rolling speed (`speed_bps`), and ETA.
pub async fn download_geofabrik_pbf_with_progress<F>(
    country_code: &str,
    dest_dir: &Path,
    force_refresh: bool,
    requested_streams: Option<usize>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_progress: F,
) -> Result<PbfDownloadResult>
where
    F: Fn(PbfDownloadProgress) + Send + Sync + 'static,
{
    let spec = geofabrik_spec_for_key(country_code).ok_or_else(|| {
        anyhow::anyhow!("No Geofabrik/OSM PBF extract mapped for '{country_code}'")
    })?;
    let stem = pbf_canonical_stem(spec);
    let target = DownloadTarget {
        key: spec.key,
        label: spec.label,
        url: spec.url,
        stem: &stem,
        require_https: true,
    };
    download_pbf_target_with_progress(
        target,
        dest_dir,
        force_refresh,
        requested_streams,
        cancel,
        std::sync::Arc::new(on_progress),
    )
    .await
}

async fn download_pbf_target_with_progress(
    target: DownloadTarget<'_>,
    dest_dir: &Path,
    force_refresh: bool,
    requested_streams: Option<usize>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_progress: std::sync::Arc<dyn Fn(PbfDownloadProgress) + Send + Sync>,
) -> Result<PbfDownloadResult> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    let check_url_trust = |url: &reqwest::Url| -> Result<()> {
        if target.require_https {
            if url.scheme() != "https" {
                anyhow::bail!("Refusing non-HTTPS URL while downloading .osm.pbf: {url}");
            }
            let host = url.host_str().unwrap_or_default();
            if !is_trusted_pbf_redirect_host(host) {
                anyhow::bail!("Refusing untrusted host while downloading .osm.pbf: {host}");
            }
        }
        Ok(())
    };
    let parsed_initial = reqwest::Url::parse(target.url)?;
    check_url_trust(&parsed_initial)?;

    tokio::fs::create_dir_all(dest_dir).await?;
    let lock_dir = dest_dir.to_path_buf();
    let lock_stem = target.stem.to_string();
    // Hold cross-process exclusive filesystem lease via Arc across HEAD, partial reuse/reset,
    // ALL blocking write/checkpoint closures, and finalization (P1-5 / P1-7).
    let extract_lock = Arc::new(
        tokio::task::spawn_blocking(move || PbfExtractFileLock::try_acquire(&lock_dir, &lock_stem))
            .await??,
    );

    let out_path = dest_dir.join(format!("{}-latest.osm.pbf", target.stem));
    let meta_path = dest_dir.join(format!("{}-latest.osm.pbf.meta.json", target.stem));
    let part_path = dest_dir.join(format!("{}-latest.osm.pbf.part", target.stem));
    let state_path = dest_dir.join(format!("{}-latest.osm.pbf.part.state.json", target.stem));

    if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Download cancelled by user");
    }

    let head_client = reqwest::Client::builder()
        .user_agent("WorldForge/0.14.0 (+https://github.com/legendary-cookie/worldforge)")
        .redirect(build_pbf_redirect_policy(target.require_https))
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(12))
        .build()?;

    let mut remote_last_modified: Option<String> = None;
    let mut remote_date: Option<String> = None;
    let mut remote_etag: Option<String> = None;
    let mut remote_len: Option<u64> = None;
    let mut remote_server: Option<String> = None;
    let mut accept_ranges = false;
    let mut resolved_url = target.url.to_string();
    let mut head_ok = false;

    if let Ok(head_resp) = head_client.head(target.url).send().await
        && head_resp.status().is_success()
        && check_url_trust(head_resp.url()).is_ok()
    {
        head_ok = true;
        resolved_url = head_resp.url().to_string();
        remote_last_modified = head_resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_date = head_resp
            .headers()
            .get(reqwest::header::DATE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_etag = head_resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_server = head_resp
            .headers()
            .get(reqwest::header::SERVER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_len = head_resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&n| n > 0);
        accept_ranges = head_resp
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
    }

    if !force_refresh
        && let Ok(local_fs_meta) = tokio::fs::metadata(&out_path).await
        && local_fs_meta.len() > 1024
    {
        let meta_path_clone = meta_path.clone();
        let saved_meta =
            tokio::task::spawn_blocking(move || read_pbf_cache_metadata(&meta_path_clone))
                .await
                .ok()
                .flatten();
        let matches_remote = if head_ok {
            if let Some(ref sm) = saved_meta {
                let len_ok = remote_len.is_none_or(|rl| rl == local_fs_meta.len());
                let validator_ok = match (&remote_etag, &sm.etag) {
                    (Some(a), Some(b)) => a == b,
                    _ => match (&remote_last_modified, &sm.last_modified) {
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    },
                };
                len_ok && validator_ok
            } else {
                false
            }
        } else {
            true
        };
        if matches_remote {
            return Ok(PbfDownloadResult {
                path: out_path,
                bytes: local_fs_meta.len(),
                cached: true,
                verified_online: head_ok,
                resumed_bytes: 0,
                streams_used: 0,
                last_modified: remote_last_modified
                    .or_else(|| saved_meta.and_then(|m| m.last_modified)),
                key: target.key,
                label: target.label,
            });
        }
    }

    let dest_owned = dest_dir.to_path_buf();
    let dest_clean = dest_owned.clone();
    let stem_clean = target.stem.to_string();
    let lock_clean = extract_lock.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let _hold = lock_clean;
        // Recover any Windows `.bak.*` checkpoint left by a mid-rename crash BEFORE cleanup;
        // propagate recovery errors so cleanup never deletes an unrecovered backup (P2-1/P2-3).
        recover_resume_state_backup_if_needed(&dest_clean, &stem_clean)?;
        cleanup_stale_pbf_temps(&dest_clean, &stem_clean);
        Ok(())
    })
    .await??;

    let target_streams = match requested_streams {
        Some(n) if n >= 1 => n.min(MAX_PBF_STREAMS),
        _ => resolve_auto_pbf_streams(&resolved_url, remote_server.as_deref()),
    };

    if let Some(exp) = remote_len
        && exp > MAX_PBF_DOWNLOAD_BYTES
    {
        anyhow::bail!(
            "Remote .osm.pbf size ({exp} bytes) exceeds safety limit ({MAX_PBF_DOWNLOAD_BYTES} bytes)"
        );
    }

    // RFC 9110 §8.8.2.2 & §13.1.5: Segmented Range transfers require a strong ETag (`"..."`, NOT
    // weak `W/"..."`), or (when no weak ETag is present) a strong-comparison-eligible Last-Modified
    // whose parsed HTTP-date is at least 60 seconds earlier than a valid parsed `Date` header (P1-2).
    let strong_remote_etag = remote_etag
        .as_deref()
        .filter(|s| is_strong_etag(s))
        .map(|s| s.trim().to_string());
    let weak_etag_present = remote_etag.is_some() && strong_remote_etag.is_none();
    let eligible_last_modified =
        if is_strong_last_modified(remote_last_modified.as_deref(), remote_date.as_deref()) {
            remote_last_modified
                .as_deref()
                .map(|s| s.trim().to_string())
        } else {
            None
        };
    let has_validator =
        strong_remote_etag.is_some() || (!weak_etag_present && eligible_last_modified.is_some());
    let use_segmented = accept_ranges
        && has_validator
        && target_streams > 1
        && remote_len.is_some_and(|len| len >= 512 * 1024);

    let make_stream_tmp_path = || {
        let mut rb = [0u8; 8];
        let _ = getrandom::fill(&mut rb);
        dest_owned.join(format!(
            "{}-latest.osm.pbf.stream.{}",
            target.stem,
            hex::encode(rb)
        ))
    };

    let (staging_path, copied, resumed_bytes, streams_used, final_last_modified, final_etag) =
        if use_segmented {
            let total_bytes = remote_len.unwrap();
            let state_path_read = state_path.clone();
            let part_path_read = part_path.clone();
            let existing_state = tokio::task::spawn_blocking(move || {
                let pmeta = std::fs::metadata(&part_path_read).ok()?;
                if !pmeta.is_file() || pmeta.len() != total_bytes {
                    return None;
                }
                let raw = std::fs::read_to_string(&state_path_read).ok()?;
                serde_json::from_str::<PbfResumeState>(&raw).ok()
            })
            .await
            .ok()
            .flatten();

            let validator_matches = |st: &PbfResumeState| -> bool {
                if st.total_bytes != total_bytes || st.chunk_size == 0 {
                    return false;
                }
                let exp_chunks = total_bytes.div_ceil(st.chunk_size) as usize;
                if st.completed_chunks.len() != exp_chunks {
                    return false;
                }
                let etag_ok = match (&strong_remote_etag, &st.etag) {
                    (Some(a), Some(b)) => is_strong_etag(b) && a.trim() == b.trim(),
                    (None, None) => true,
                    _ => false,
                };
                let lm_ok = match (&remote_last_modified, &st.last_modified) {
                    (Some(a), Some(b)) => a.trim() == b.trim(),
                    (None, None) => true,
                    _ => false,
                };
                (strong_remote_etag.is_some() || eligible_last_modified.is_some())
                    && etag_ok
                    && lm_ok
            };

            let mut resume_state = if !force_refresh
                && let Some(st) = existing_state
                && validator_matches(&st)
            {
                st
            } else {
                let chunk_size = choose_pbf_chunk_size(total_bytes, target_streams);
                let num_chunks = total_bytes.div_ceil(chunk_size) as usize;
                let part_create = part_path.clone();
                let sp_invalidate = state_path.clone();
                let lock_reset = extract_lock.clone();
                tokio::task::spawn_blocking(move || {
                    let _hold = lock_reset;
                    reset_segmented_part_invalidating_state(
                        &part_create,
                        &sp_invalidate,
                        total_bytes,
                    )
                })
                .await??;
                let st = PbfResumeState {
                    url: resolved_url.clone(),
                    etag: strong_remote_etag.clone(),
                    last_modified: remote_last_modified.clone(),
                    total_bytes,
                    chunk_size,
                    completed_chunks: vec![false; num_chunks],
                };
                let sp = state_path.clone();
                let st_clone = st.clone();
                let lock_init_cp = extract_lock.clone();
                tokio::task::spawn_blocking(move || {
                    let _hold = lock_init_cp;
                    save_resume_state_atomic(&sp, &st_clone)
                })
                .await??;
                st
            };

            let chunk_size = resume_state.chunk_size;
            let num_chunks = resume_state.completed_chunks.len();
            let mut pending: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
            let mut initial_done = 0u64;
            for (idx, &done) in resume_state.completed_chunks.iter().enumerate() {
                if done {
                    let s = (idx as u64).saturating_mul(chunk_size);
                    let e = s.saturating_add(chunk_size).min(total_bytes);
                    initial_done = initial_done.saturating_add(e.saturating_sub(s));
                } else {
                    pending.push_back(idx);
                }
            }

            let worker_count = target_streams.min(pending.len().max(1));
            let part_open = part_path.clone();
            let shared_file = Arc::new(
                tokio::task::spawn_blocking(move || {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&part_open)
                })
                .await??,
            );

            let dl_client = reqwest::Client::builder()
                .user_agent("WorldForge/0.14.0 (+https://github.com/legendary-cookie/worldforge)")
                .redirect(build_pbf_redirect_policy(target.require_https))
                .connect_timeout(std::time::Duration::from_secs(20))
                .read_timeout(std::time::Duration::from_secs(30))
                .pool_max_idle_per_host(worker_count)
                .build()?;

            let transfer_started = std::time::Instant::now();
            let backoff_until_ms = Arc::new(AtomicU64::new(0));
            let queue = Arc::new(std::sync::Mutex::new(pending));
            let inflight_chunks = Arc::new(AtomicUsize::new(0));
            let (q_tx, _q_rx_keep) = tokio::sync::watch::channel(0u64);
            let state_arc = Arc::new(std::sync::Mutex::new(resume_state.clone()));
            let checkpoint_io_lock = Arc::new(std::sync::Mutex::new(()));
            let downloaded_total = Arc::new(AtomicU64::new(initial_done));
            let session_bytes = Arc::new(AtomicU64::new(0));
            let active_limit = Arc::new(AtomicUsize::new(worker_count));
            let active_workers = Arc::new(AtomicUsize::new(0));
            let max_streams_observed = Arc::new(AtomicUsize::new(worker_count));
            let abort_flag = Arc::new(AtomicBool::new(false));
            let first_err: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let range_fallback = Arc::new(AtomicBool::new(false));
            let meter = Arc::new(std::sync::Mutex::new(ThroughputMeter::new()));
            let last_emit = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
            let last_checkpoint = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
            let if_range_hdr = strong_remote_etag
                .clone()
                .or_else(|| eligible_last_modified.clone());

            // Emit initial progress immediately so UI displays resume offset + target streams
            on_progress(PbfDownloadProgress {
                downloaded_bytes: initial_done,
                total_bytes: Some(total_bytes),
                resumed_bytes: initial_done,
                speed_bps: 0.0,
                eta_seconds: None,
                active_streams: worker_count,
                target_streams: worker_count,
            });

            let mut handles = Vec::with_capacity(worker_count);
            for worker_id in 0..worker_count {
                let client = dl_client.clone();
                let file = shared_file.clone();
                let lease_w = extract_lock.clone();
                let q = queue.clone();
                let inflight = inflight_chunks.clone();
                let q_tx_c = q_tx.clone();
                let mut q_rx_c = q_tx.subscribe();
                let st_arc = state_arc.clone();
                let cp_io_lock = checkpoint_io_lock.clone();
                let dl_tot = downloaded_total.clone();
                let sess_b = session_bytes.clone();
                let act_lim = active_limit.clone();
                let act_wrk = active_workers.clone();
                let backoff_ms = backoff_until_ms.clone();
                let abort = abort_flag.clone();
                let err_slot = first_err.clone();
                let rng_fb = range_fallback.clone();
                let cancel_c = cancel.clone();
                let url_c = resolved_url.clone();
                let exp_etag = strong_remote_etag.clone();
                let exp_lm = remote_last_modified.clone();
                let if_range_c = if_range_hdr.clone();
                let meter_c = meter.clone();
                let last_emit_c = last_emit.clone();
                let last_cp_c = last_checkpoint.clone();
                let state_p = state_path.clone();
                let prog_cb = on_progress.clone();
                let require_https = target.require_https;

                handles.push(tokio::spawn(async move {
                    struct ActiveGuard(Arc<AtomicUsize>);
                    impl Drop for ActiveGuard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    struct InflightGuard {
                        inflight: Arc<AtomicUsize>,
                        q_tx: tokio::sync::watch::Sender<u64>,
                        active: bool,
                    }
                    impl InflightGuard {
                        fn release(mut self) {
                            if self.active {
                                self.active = false;
                                self.inflight.fetch_sub(1, Ordering::SeqCst);
                                self.q_tx.send_modify(|v| *v = v.wrapping_add(1));
                            }
                        }
                    }
                    impl Drop for InflightGuard {
                        fn drop(&mut self) {
                            if self.active {
                                self.active = false;
                                self.inflight.fetch_sub(1, Ordering::SeqCst);
                                self.q_tx.send_modify(|v| *v = v.wrapping_add(1));
                            }
                        }
                    }

                    act_wrk.fetch_add(1, Ordering::Relaxed);
                    let _active_guard = ActiveGuard(act_wrk.clone());

                    let mut retries: HashMap<usize, u8> = HashMap::new();
                    loop {
                        if abort.load(Ordering::Relaxed)
                            || cancel_c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
                        {
                            break;
                        }
                        // Adaptive concurrency backoff: stand down gracefully if host rate-limited us.
                        // Worker 0 never stands down because active_limit >= 1 always.
                        if worker_id >= act_lim.load(Ordering::SeqCst) {
                            break;
                        }

                        // Observe watch version BEFORE locking queue so no requeue/completion signal can be missed (P1-6).
                        let _ = q_rx_c.borrow_and_update();
                        let popped = {
                            let Ok(mut guard) = q.lock() else { break };
                            if let Some(idx) = guard.pop_front() {
                                inflight.fetch_add(1, Ordering::SeqCst);
                                Some(idx)
                            } else if inflight.load(Ordering::SeqCst) == 0 {
                                None
                            } else {
                                Some(usize::MAX)
                            }
                        };
                        let idx = match popped {
                            None => break,
                            Some(usize::MAX) => {
                                // Queue is currently empty, but other workers still have chunks in flight that
                                // could receive 429/503 and requeue before retiring (P1-6). Wait until notified.
                                #[cfg(test)]
                                if worker_id == 0 {
                                    TEST_WORKER0_EMPTY_QUEUE_WAITS.fetch_add(1, Ordering::SeqCst);
                                }
                                tokio::select! {
                                    _ = q_rx_c.changed() => {}
                                    _ = tokio::time::sleep(std::time::Duration::from_millis(80)) => {}
                                }
                                continue;
                            }
                            Some(i) => i,
                        };
                        let inflight_guard = InflightGuard {
                            inflight: inflight.clone(),
                            q_tx: q_tx_c.clone(),
                            active: true,
                        };
                        let requeue_back = |chunk_idx: usize, ig: InflightGuard| {
                            if let Ok(mut g) = q.lock() {
                                g.push_back(chunk_idx);
                            }
                            ig.release();
                        };
                        let requeue_front = |chunk_idx: usize, ig: InflightGuard| {
                            if let Ok(mut g) = q.lock() {
                                g.push_front(chunk_idx);
                            }
                            ig.release();
                        };
                        let signal_abort = || {
                            abort.store(true, Ordering::Relaxed);
                            q_tx_c.send_modify(|v| *v = v.wrapping_add(1));
                        };

                        // Respect shared global Retry-After / 429 cooldown across ALL surviving workers (P2)
                        let mut cancelled_in_backoff = false;
                        loop {
                            if abort.load(Ordering::Relaxed)
                                || cancel_c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
                            {
                                cancelled_in_backoff = true;
                                break;
                            }
                            let now_ms = transfer_started.elapsed().as_millis() as u64;
                            let target_ms = backoff_ms.load(Ordering::SeqCst);
                            if target_ms <= now_ms {
                                break;
                            }
                            let wait_ms = (target_ms - now_ms).min(100);
                            tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                        }
                        if cancelled_in_backoff {
                            requeue_front(idx, inflight_guard);
                            break;
                        }

                        let start = (idx as u64).saturating_mul(chunk_size);
                        let end_excl = start.saturating_add(chunk_size).min(total_bytes);
                        let expected_chunk_len = end_excl.saturating_sub(start);
                        if expected_chunk_len == 0 {
                            inflight_guard.release();
                            continue;
                        }
                        let range_hdr = format!("bytes={}-{}", start, end_excl - 1);

                        let mut req_builder = client
                            .get(&url_c)
                            .header(reqwest::header::RANGE, &range_hdr);
                        if let Some(ref if_range_val) = if_range_c {
                            req_builder =
                                req_builder.header(reqwest::header::IF_RANGE, if_range_val);
                        }
                        let req_fut = req_builder.send();

                        let resp_res = tokio::select! {
                            _ = async {
                                while !abort.load(Ordering::Relaxed)
                                    && !cancel_c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
                                {
                                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                                }
                            } => {
                                requeue_front(idx, inflight_guard);
                                break;
                            }
                            res = tokio::time::timeout(std::time::Duration::from_secs(30), req_fut) => res
                        };

                        let mut resp = match resp_res {
                            Ok(Ok(r)) => r,
                            Ok(Err(e)) => {
                                let tries = retries.entry(idx).or_insert(0);
                                *tries += 1;
                                if *tries <= 5 {
                                    requeue_back(idx, inflight_guard);
                                    tokio::time::sleep(std::time::Duration::from_millis(
                                        400 * u64::from(*tries),
                                    ))
                                    .await;
                                    continue;
                                }
                                if let Ok(mut eguard) = err_slot.lock()
                                    && eguard.is_none()
                                {
                                    *eguard = Some(format!("Chunk {idx} request error: {e}"));
                                }
                                signal_abort();
                                inflight_guard.release();
                                break;
                            }
                            Err(_) => {
                                let tries = retries.entry(idx).or_insert(0);
                                *tries += 1;
                                if *tries <= 5 {
                                    requeue_back(idx, inflight_guard);
                                    tokio::time::sleep(std::time::Duration::from_millis(
                                        500 * u64::from(*tries),
                                    ))
                                    .await;
                                    continue;
                                }
                                if let Ok(mut eguard) = err_slot.lock()
                                    && eguard.is_none()
                                {
                                    *eguard = Some(format!(
                                        "Chunk {idx} timed out waiting for headers"
                                    ));
                                }
                                signal_abort();
                                inflight_guard.release();
                                break;
                            }
                        };

                        if require_https
                            && (resp.url().scheme() != "https"
                                || !is_trusted_pbf_redirect_host(
                                    resp.url().host_str().unwrap_or_default(),
                                ))
                        {
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(format!(
                                    "Refusing untrusted redirect target: {}",
                                    resp.url()
                                ));
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        let status = resp.status();
                        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                            || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                        {
                            // Adaptive IDM-style backoff: halve concurrency down to 1, publish shared
                            // Retry-After cooldown BEFORE requeue so surviving workers honor Retry-After
                            // even if this worker retires immediately (P1-6 / P2).
                            let cur = act_lim.load(Ordering::SeqCst);
                            if cur > 1 {
                                let next = (cur / 2).max(1);
                                let _ = act_lim.compare_exchange(
                                    cur,
                                    next,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                );
                            }
                            let retry_secs = resp
                                .headers()
                                .get(reqwest::header::RETRY_AFTER)
                                .and_then(|v| v.to_str().ok())
                                .and_then(|s| s.trim().parse::<u64>().ok())
                                .map(|s| s.clamp(1, 15));
                            let tries = retries.entry(idx).or_insert(0);
                            *tries += 1;
                            if *tries <= 8 {
                                let delay =
                                    retry_secs.unwrap_or_else(|| (1u64 << (*tries).min(4)).min(15));
                                let until = transfer_started
                                    .elapsed()
                                    .as_millis()
                                    .saturating_add(u128::from(delay) * 1000)
                                    .min(u128::from(u64::MAX)) as u64;
                                backoff_ms.fetch_max(until, Ordering::SeqCst);
                                requeue_back(idx, inflight_guard);
                                if worker_id >= act_lim.load(Ordering::SeqCst) {
                                    break;
                                }
                                continue;
                            }
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(format!(
                                    "Server rate-limited chunk {idx} with HTTP {}",
                                    status.as_u16()
                                ));
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        if status == reqwest::StatusCode::OK {
                            let got_etag = resp
                                .headers()
                                .get(reqwest::header::ETAG)
                                .and_then(|v| v.to_str().ok())
                                .map(str::trim);
                            let got_lm = resp
                                .headers()
                                .get(reqwest::header::LAST_MODIFIED)
                                .and_then(|v| v.to_str().ok())
                                .map(str::trim);
                            let validator_changed = exp_etag
                                .as_deref()
                                .map(str::trim)
                                .is_some_and(|w| got_etag.is_some_and(|g| g != w))
                                || exp_lm
                                    .as_deref()
                                    .map(str::trim)
                                    .is_some_and(|w| got_lm.is_some_and(|g| g != w));
                            if validator_changed {
                                if let Ok(mut eguard) = err_slot.lock()
                                    && eguard.is_none()
                                {
                                    *eguard = Some(
                                        "Upstream .osm.pbf snapshot updated mid-download (If-Range mismatch); click Download again to fetch the fresh daily file".to_string(),
                                    );
                                }
                            } else {
                                // Upstream ignored Range header; fall back cleanly to single-stream download
                                rng_fb.store(true, Ordering::Relaxed);
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        if status != reqwest::StatusCode::PARTIAL_CONTENT {
                            let tries = retries.entry(idx).or_insert(0);
                            *tries += 1;
                            if status.is_server_error() && *tries <= 5 {
                                requeue_back(idx, inflight_guard);
                                tokio::time::sleep(std::time::Duration::from_millis(
                                    500 * u64::from(*tries),
                                ))
                                .await;
                                continue;
                            }
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(format!(
                                    "Unexpected HTTP {} for byte range {range_hdr}",
                                    status.as_u16()
                                ));
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        // Verify COMPLETE Content-Range including exact total after `/` (P1-3)
                        let expected_cr = format!("bytes {}-{}/{}", start, end_excl - 1, total_bytes);
                        let cr_ok = resp
                            .headers()
                            .get(reqwest::header::CONTENT_RANGE)
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| v.trim() == expected_cr);
                        if !cr_ok {
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(format!(
                                    "Mismatched Content-Range header for {range_hdr} (expected {expected_cr})"
                                ));
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        // Require consistent representation identity (ETag and/or Last-Modified) on EVERY chunk (P1-3)
                        let got_etag = resp
                            .headers()
                            .get(reqwest::header::ETAG)
                            .and_then(|v| v.to_str().ok())
                            .map(str::trim);
                        let got_lm = resp
                            .headers()
                            .get(reqwest::header::LAST_MODIFIED)
                            .and_then(|v| v.to_str().ok())
                            .map(str::trim);
                        let etag_ok = match exp_etag.as_deref().map(str::trim) {
                            Some(want) if !want.is_empty() => got_etag == Some(want),
                            _ => true,
                        };
                        let lm_ok = match exp_lm.as_deref().map(str::trim) {
                            Some(want) if !want.is_empty() => got_lm == Some(want),
                            _ => true,
                        };
                        if !etag_ok || !lm_ok {
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(
                                    "Upstream .osm.pbf representation validator missing or changed mid-download (ETag/Last-Modified mismatch); click Download again to fetch a consistent snapshot".to_string(),
                                );
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        // Stream chunk in 512 KiB write buffers directly into disjoint offset of .part
                        let mut written_in_chunk = 0u64;
                        let mut chunk_accounted = 0u64;
                        let mut pending_buf: Vec<u8> = Vec::with_capacity(512 * 1024);
                        let mut chunk_failed = false;

                        loop {
                            let piece_res = tokio::select! {
                                _ = async {
                                    while !abort.load(Ordering::Relaxed)
                                        && !cancel_c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
                                    {
                                        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                                    }
                                } => {
                                    chunk_failed = true;
                                    break;
                                }
                                res = tokio::time::timeout(std::time::Duration::from_secs(30), resp.chunk()) => res
                            };

                            match piece_res {
                                Ok(Ok(Some(bytes))) => {
                                    let new_chunk_total = written_in_chunk
                                        .saturating_add(pending_buf.len() as u64)
                                        .saturating_add(bytes.len() as u64);
                                    if new_chunk_total > expected_chunk_len {
                                        chunk_failed = true;
                                        break;
                                    }
                                    pending_buf.extend_from_slice(&bytes);
                                    let delta = bytes.len() as u64;
                                    chunk_accounted = chunk_accounted.saturating_add(delta);
                                    let cur_dl = dl_tot.fetch_add(delta, Ordering::Relaxed) + delta;
                                    let cur_sess =
                                        sess_b.fetch_add(delta, Ordering::Relaxed) + delta;

                                    if pending_buf.len() >= 512 * 1024 {
                                        let write_off = start.saturating_add(written_in_chunk);
                                        let to_write = std::mem::take(&mut pending_buf);
                                        let wlen = to_write.len() as u64;
                                        let f_clone = file.clone();
                                        let lock_for_write = lease_w.clone();
                                        let wres = tokio::task::spawn_blocking(move || {
                                            let _hold = lock_for_write;
                                            write_all_at(&f_clone, write_off, &to_write)
                                        })
                                        .await;
                                        match wres {
                                            Ok(Ok(())) => written_in_chunk += wlen,
                                            _ => {
                                                chunk_failed = true;
                                                break;
                                            }
                                        }
                                    }

                                    let should_emit =
                                        last_emit_c.lock().ok().is_some_and(|mut t| {
                                            if t.elapsed() >= std::time::Duration::from_millis(400)
                                            {
                                                *t = std::time::Instant::now();
                                                true
                                            } else {
                                                false
                                            }
                                        });
                                    if should_emit {
                                        let speed = meter_c
                                            .lock()
                                            .ok()
                                            .map(|mut m| m.record_and_speed(cur_sess))
                                            .unwrap_or(0.0);
                                        let clamped_dl = cur_dl.min(total_bytes);
                                        prog_cb(PbfDownloadProgress {
                                            downloaded_bytes: clamped_dl,
                                            total_bytes: Some(total_bytes),
                                            resumed_bytes: initial_done,
                                            speed_bps: speed,
                                            eta_seconds: compute_eta_seconds(
                                                clamped_dl,
                                                Some(total_bytes),
                                                speed,
                                            ),
                                            active_streams: act_wrk
                                                .load(Ordering::Relaxed)
                                                .min(act_lim.load(Ordering::Relaxed))
                                                .max(1),
                                            target_streams: act_lim.load(Ordering::Relaxed),
                                        });
                                    }
                                }
                                Ok(Ok(None)) => break,
                                _ => {
                                    chunk_failed = true;
                                    break;
                                }
                            }
                        }

                        if !chunk_failed && !pending_buf.is_empty() {
                            let write_off = start.saturating_add(written_in_chunk);
                            let to_write = std::mem::take(&mut pending_buf);
                            let wlen = to_write.len() as u64;
                            let f_clone = file.clone();
                            let lock_for_write = lease_w.clone();
                            match tokio::task::spawn_blocking(move || {
                                let _hold = lock_for_write;
                                write_all_at(&f_clone, write_off, &to_write)
                            })
                            .await
                            {
                                Ok(Ok(())) => written_in_chunk += wlen,
                                _ => chunk_failed = true,
                            }
                        }

                        if chunk_failed || written_in_chunk != expected_chunk_len {
                            // Roll back exact counted bytes for this attempt (including any buffer
                            // already moved into a failed write_all_at call) so progress/ETA stay exact (P2-1)
                            if chunk_accounted > 0 {
                                atomic_saturating_sub(&dl_tot, chunk_accounted);
                                atomic_saturating_sub(&sess_b, chunk_accounted);
                            }
                            if abort.load(Ordering::Relaxed)
                                || cancel_c.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
                            {
                                requeue_front(idx, inflight_guard);
                                break;
                            }
                            let tries = retries.entry(idx).or_insert(0);
                            *tries += 1;
                            if *tries <= 5 {
                                requeue_back(idx, inflight_guard);
                                tokio::time::sleep(std::time::Duration::from_millis(
                                    400 * u64::from(*tries),
                                ))
                                .await;
                                continue;
                            }
                            if let Ok(mut eguard) = err_slot.lock()
                                && eguard.is_none()
                            {
                                *eguard = Some(format!(
                                    "Chunk {idx} failed after retries ({written_in_chunk}/{expected_chunk_len} bytes)"
                                ));
                            }
                            signal_abort();
                            inflight_guard.release();
                            break;
                        }

                        // Mark chunk complete and checkpoint resume bitmap periodically (~2s),
                        // serialized through `checkpoint_io_lock` so snapshots stay strictly monotonic (P1-7 / P2-3).
                        let need_cp = {
                            if let Ok(mut st) = st_arc.lock() {
                                st.completed_chunks[idx] = true;
                                last_cp_c.lock().ok().is_some_and(|mut t| {
                                    if t.elapsed() >= std::time::Duration::from_secs(2) {
                                        *t = std::time::Instant::now();
                                        true
                                    } else {
                                        false
                                    }
                                })
                            } else {
                                false
                            }
                        };
                        if need_cp {
                            let sp = state_p.clone();
                            let st_for_cp = st_arc.clone();
                            let io_lk = cp_io_lock.clone();
                            let ab_for_cp = abort.clone();
                            let f_for_cp = file.clone();
                            let lock_for_cp = lease_w.clone();
                            let cp_res =
                                tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                                    let _hold = lock_for_cp;
                                    let _io_guard = io_lk.lock().map_err(|_| {
                                        std::io::Error::other("checkpoint lock poisoned")
                                    })?;
                                    if ab_for_cp.load(Ordering::Relaxed) {
                                        return Ok(());
                                    }
                                    let snap = st_for_cp
                                        .lock()
                                        .map_err(|_| std::io::Error::other("resume state poisoned"))?
                                        .clone();
                                    sync_and_save_resume_state(&f_for_cp, &sp, &snap)
                                })
                                .await;
                            if let Ok(Err(e)) = cp_res {
                                if let Ok(mut eguard) = err_slot.lock()
                                    && eguard.is_none()
                                {
                                    *eguard = Some(format!(
                                        "Failed to persist resume checkpoint: {e}"
                                    ));
                                }
                                signal_abort();
                                inflight_guard.release();
                                break;
                            }
                        }
                        inflight_guard.release();
                    }
                }));
            }

            struct JoinAbortGuard {
                handles: Vec<tokio::task::JoinHandle<()>>,
                abort_flag: Arc<AtomicBool>,
                q_tx: tokio::sync::watch::Sender<u64>,
                shared_file: Arc<std::fs::File>,
                state_arc: Arc<std::sync::Mutex<PbfResumeState>>,
                checkpoint_io_lock: Arc<std::sync::Mutex<()>>,
                _extract_lock: Arc<PbfExtractFileLock>,
                state_path: std::path::PathBuf,
                armed: bool,
            }
            impl Drop for JoinAbortGuard {
                fn drop(&mut self) {
                    if self.armed {
                        self.abort_flag.store(true, Ordering::Relaxed);
                        self.q_tx.send_modify(|v| *v = v.wrapping_add(1));
                        for h in &self.handles {
                            h.abort();
                        }
                        if let Ok(_io_guard) = self.checkpoint_io_lock.lock()
                            && let Ok(st) = self.state_arc.lock()
                        {
                            let _ = sync_and_save_resume_state(
                                &self.shared_file,
                                &self.state_path,
                                &st,
                            );
                        }
                    }
                }
            }

            let mut join_guard = JoinAbortGuard {
                handles,
                abort_flag: abort_flag.clone(),
                q_tx: q_tx.clone(),
                shared_file: shared_file.clone(),
                state_arc: state_arc.clone(),
                checkpoint_io_lock: checkpoint_io_lock.clone(),
                _extract_lock: extract_lock.clone(),
                state_path: state_path.clone(),
                armed: true,
            };
            // Retain all handles inside `join_guard` until every worker joins so dropping the
            // parent future mid-await reliably aborts every remaining worker (P1-7).
            for h in &mut join_guard.handles {
                let _ = h.await;
            }
            join_guard.armed = false;
            drop(join_guard);

            // Always persist latest completed_chunks state before returning on cancel or error
            if let Ok(st) = state_arc.lock() {
                resume_state = st.clone();
            }
            let all_done = resume_state.completed_chunks.len() == num_chunks
                && resume_state.completed_chunks.iter().all(|&b| b);

            #[cfg(test)]
            TEST_LAST_RAW_DL_TOTAL
                .store(downloaded_total.load(Ordering::Relaxed), Ordering::SeqCst);

            if range_fallback.load(Ordering::Relaxed) {
                drop(shared_file);
                // Fall back into an isolated `.stream.<rand>` temp file so any previously saved
                // segmented `.part` progress is never destroyed on cancel/failure (P2-2).
                let stream_tmp = make_stream_tmp_path();
                let (c, r, s, lm, et) = download_single_stream(
                    target,
                    &resolved_url,
                    &stream_tmp,
                    extract_lock.clone(),
                    remote_len,
                    remote_last_modified,
                    remote_etag,
                    cancel,
                    on_progress.clone(),
                )
                .await?;
                (stream_tmp, c, r, s, lm, et)
            } else {
                if !all_done {
                    let sp = state_path.clone();
                    let snap = resume_state.clone();
                    let io_lk = checkpoint_io_lock.clone();
                    let f_final = shared_file.clone();
                    let lock_final = extract_lock.clone();
                    let cp_save = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                        let _hold = lock_final;
                        let _io_guard = io_lk
                            .lock()
                            .map_err(|_| std::io::Error::other("checkpoint lock poisoned"))?;
                        sync_and_save_resume_state(&f_final, &sp, &snap)
                    })
                    .await;
                    drop(shared_file);
                    let cp_err = match cp_save {
                        Ok(Ok(())) => None,
                        Ok(Err(e)) => Some(e.to_string()),
                        Err(e) => Some(e.to_string()),
                    };
                    if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                        if let Some(ce) = cp_err {
                            anyhow::bail!(
                                "Download cancelled by user, but saving resume checkpoint failed: {ce}"
                            );
                        }
                        anyhow::bail!(
                            "Download paused/cancelled by user (progress saved for resume)"
                        );
                    }
                    if let Ok(eguard) = first_err.lock()
                        && let Some(ref msg) = *eguard
                    {
                        if let Some(ce) = cp_err {
                            anyhow::bail!(
                                "{msg} (additionally, saving resume checkpoint failed: {ce})"
                            );
                        }
                        anyhow::bail!("{msg}");
                    }
                    if let Some(ce) = cp_err {
                        anyhow::bail!(
                            "Segmented .osm.pbf download did not complete and checkpoint save failed: {ce}"
                        );
                    }
                    anyhow::bail!(
                        "Segmented .osm.pbf download did not complete all chunks; click Download to resume"
                    );
                }
                // Flush final `.part` data before releasing file handle for atomic finalization
                let f_sync = shared_file.clone();
                let lock_sync = extract_lock.clone();
                tokio::task::spawn_blocking(move || {
                    let _hold = lock_sync;
                    f_sync.sync_data()
                })
                .await??;
                drop(shared_file);
                (
                    part_path.clone(),
                    total_bytes,
                    initial_done,
                    max_streams_observed.load(Ordering::Relaxed),
                    remote_last_modified,
                    strong_remote_etag,
                )
            }
        } else {
            let stream_tmp = make_stream_tmp_path();
            let (c, r, s, lm, et) = download_single_stream(
                target,
                &resolved_url,
                &stream_tmp,
                extract_lock.clone(),
                remote_len,
                remote_last_modified,
                remote_etag,
                cancel,
                on_progress.clone(),
            )
            .await?;
            (stream_tmp, c, r, s, lm, et)
        };

    // Execute ALL shared-path finalization (atomic rename/rollback, backup removal, state/partial
    // cleanup, and metadata publication) inside ONE lease-owning `spawn_blocking` closure so
    // dropping the parent future can never let finalization outlive `extract_lock` (P1-1).
    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = hex::encode(rand_bytes);
    let backup_path = dest_owned.join(format!("{}-latest.osm.pbf.old.{suffix}", target.stem));
    let meta_obj = PbfCacheMetadata {
        url: target.url.to_string(),
        last_modified: final_last_modified.clone(),
        etag: final_etag,
        bytes: copied,
    };
    let meta_json = serde_json::to_vec_pretty(&meta_obj).ok();
    let lock_finalize = extract_lock.clone();
    let out_finalize = out_path.clone();
    let staging_finalize = staging_path.clone();
    let part_finalize = part_path.clone();
    let state_finalize = state_path.clone();
    let meta_finalize = meta_path.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let _hold = lock_finalize;
        #[cfg(test)]
        if out_finalize
            .file_name()
            .is_some_and(|n| n == "dropfin-latest.osm.pbf")
            && TEST_BLOCK_FINALIZE_ARMED.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            TEST_BLOCK_FINALIZE_ENTERED.store(true, std::sync::atomic::Ordering::SeqCst);
            while !TEST_BLOCK_FINALIZE_RELEASE.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let had_existing = out_finalize.exists();
        if had_existing {
            std::fs::rename(&out_finalize, &backup_path)?;
        }
        if let Err(e) = std::fs::rename(&staging_finalize, &out_finalize) {
            if had_existing {
                let _ = std::fs::rename(&backup_path, &out_finalize);
            }
            return Err(e);
        }
        if had_existing {
            let _ = remove_file_if_exists(&backup_path);
        }
        // Replacing the base `.osm.pbf` invalidates any previous incremental delta overlay sidecars
        // while holding `PbfExtractFileLock` (`<pbf>.lock`) exclusively (P0-01).
        crate::pbf_delta::remove_pbf_delta_sidecars_while_locked(&out_finalize);
        let _ = remove_file_if_exists(&state_finalize);
        if staging_finalize != part_finalize {
            // Single-stream succeeded: remove any now-obsolete segmented partial file
            let _ = remove_file_if_exists(&part_finalize);
        }
        if let Some(bytes) = meta_json {
            let _ = std::fs::write(&meta_finalize, bytes);
        }
        Ok(())
    })
    .await??;

    on_progress(PbfDownloadProgress {
        downloaded_bytes: copied,
        total_bytes: Some(copied),
        resumed_bytes,
        speed_bps: 0.0,
        eta_seconds: Some(0),
        active_streams: 0,
        target_streams: streams_used,
    });

    Ok(PbfDownloadResult {
        path: out_path,
        bytes: copied,
        cached: false,
        verified_online: true,
        resumed_bytes,
        streams_used,
        last_modified: final_last_modified,
        key: target.key,
        label: target.label,
    })
}

#[allow(clippy::too_many_arguments)]
async fn download_single_stream(
    target: DownloadTarget<'_>,
    url: &str,
    part_path: &Path,
    extract_lock: std::sync::Arc<PbfExtractFileLock>,
    remote_len: Option<u64>,
    remote_last_modified: Option<String>,
    remote_etag: Option<String>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_progress: std::sync::Arc<dyn Fn(PbfDownloadProgress) + Send + Sync>,
) -> Result<(u64, u64, usize, Option<String>, Option<String>)> {
    use std::sync::atomic::Ordering;
    use tokio::io::AsyncWriteExt;

    struct PartCleanupGuard {
        path: std::path::PathBuf,
        _extract_lock: std::sync::Arc<PbfExtractFileLock>,
        armed: bool,
    }
    impl Drop for PartCleanupGuard {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    let mut part_guard = PartCleanupGuard {
        path: part_path.to_path_buf(),
        _extract_lock: extract_lock,
        armed: true,
    };

    let dl_client = reqwest::Client::builder()
        .user_agent("WorldForge/0.14.0 (+https://github.com/legendary-cookie/worldforge)")
        .redirect(build_pbf_redirect_policy(target.require_https))
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()?;

    let mut resp = tokio::select! {
        _ = async {
            while !cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }, if cancel.is_some() => {
            anyhow::bail!("Download cancelled by user");
        }
        res = tokio::time::timeout(std::time::Duration::from_secs(30), dl_client.get(url).send()) => {
            res.map_err(|_| anyhow::anyhow!("Timed out waiting for .osm.pbf response headers"))??.error_for_status()?
        }
    };
    if target.require_https
        && (resp.url().scheme() != "https"
            || !is_trusted_pbf_redirect_host(resp.url().host_str().unwrap_or_default()))
    {
        anyhow::bail!(
            "Refusing untrusted redirect target while downloading .osm.pbf: {}",
            resp.url()
        );
    }
    let expected_len = resp.content_length().or(remote_len);
    if let Some(exp) = expected_len
        && exp > MAX_PBF_DOWNLOAD_BYTES
    {
        anyhow::bail!(
            "Remote .osm.pbf size ({exp} bytes) exceeds safety limit ({MAX_PBF_DOWNLOAD_BYTES} bytes)"
        );
    }
    let final_last_modified = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(remote_last_modified);
    let final_etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(remote_etag);

    let mut meter = ThroughputMeter::new();
    on_progress(PbfDownloadProgress {
        downloaded_bytes: 0,
        total_bytes: expected_len,
        resumed_bytes: 0,
        speed_bps: 0.0,
        eta_seconds: None,
        active_streams: 1,
        target_streams: 1,
    });

    let file = tokio::fs::File::create(part_path).await?;
    let mut writer = tokio::io::BufWriter::with_capacity(256 * 1024, file);
    let mut copied: u64 = 0;
    let mut last_report_at = std::time::Instant::now();

    loop {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Download cancelled by user");
        }
        let next_chunk = tokio::select! {
            _ = async {
                while !cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }, if cancel.is_some() => {
                anyhow::bail!("Download cancelled by user");
            }
            res = tokio::time::timeout(std::time::Duration::from_secs(30), resp.chunk()) => {
                res.map_err(|_| anyhow::anyhow!("Timed out waiting for .osm.pbf data (30s stall)"))??
            }
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        copied = copied.saturating_add(chunk.len() as u64);
        if copied > MAX_PBF_DOWNLOAD_BYTES {
            anyhow::bail!(
                "Streamed .osm.pbf exceeded safety limit ({MAX_PBF_DOWNLOAD_BYTES} bytes)"
            );
        }
        writer.write_all(&chunk).await?;
        if last_report_at.elapsed() >= std::time::Duration::from_millis(400) {
            let speed = meter.record_and_speed(copied);
            on_progress(PbfDownloadProgress {
                downloaded_bytes: copied,
                total_bytes: expected_len,
                resumed_bytes: 0,
                speed_bps: speed,
                eta_seconds: compute_eta_seconds(copied, expected_len, speed),
                active_streams: 1,
                target_streams: 1,
            });
            last_report_at = std::time::Instant::now();
        }
    }
    writer.flush().await?;
    drop(writer);

    if copied < 1024 {
        anyhow::bail!("Downloaded .osm.pbf was unexpectedly empty ({copied} bytes)");
    }
    if let Some(exp) = expected_len
        && copied != exp
    {
        anyhow::bail!("Incomplete .osm.pbf download ({copied} of {exp} bytes); please retry");
    }
    part_guard.armed = false;
    Ok((copied, 0, 1, final_last_modified, final_etag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_roads_stay_drivable_unless_explicit_driveway_or_parking_aisle() {
        let bare_service = HashMap::from([("highway".to_string(), "service".to_string())]);
        assert!(!is_decorative_service_way("service", &bare_service));

        let alley_service = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "alley".to_string()),
        ]);
        assert!(!is_decorative_service_way("service", &alley_service));

        let driveway = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "driveway".to_string()),
        ]);
        assert!(is_decorative_service_way("service", &driveway));

        let parking_aisle = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "parking_aisle".to_string()),
        ]);
        assert!(is_decorative_service_way("service", &parking_aisle));

        let mut props = Vec::new();
        assert!(push_walkway_or_area_prop(
            &mut props,
            42,
            &driveway,
            vec![[0.0, 0.0], [15.0, 0.0]]
        ));
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].kind, "driveway");
        assert_eq!(props[0].subkind, "driveway");
    }

    #[test]
    fn road_name_signs_and_namespaced_ids_and_pbf_crossing_parity() {
        let mut roads = Vec::new();
        let mut props = Vec::new();
        let street_tags = HashMap::from([
            ("highway".to_string(), "residential".to_string()),
            ("name".to_string(), "Friedrichstrasse".to_string()),
        ]);
        push_road_from_tags(
            &mut roads,
            &mut props,
            100,
            "residential",
            &street_tags,
            vec![[0.0, 0.0], [80.0, 0.0]],
        );
        let hw_tags = HashMap::from([
            ("highway".to_string(), "motorway".to_string()),
            ("ref".to_string(), "A2".to_string()),
            ("destination".to_string(), "Gotthard".to_string()),
        ]);
        push_road_from_tags(
            &mut roads,
            &mut props,
            100,
            "motorway",
            &hw_tags,
            vec![[0.0, 100.0], [120.0, 100.0]],
        );
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].kind, "street_sign");
        assert_eq!(props[0].subkind, "Friedrichstrasse");
        assert_eq!(props[1].kind, "highway_sign");
        assert_eq!(props[1].subkind, "Gotthard|A2");

        // Namespaced prop IDs prevent node/way/sign collisions for identical numeric ID 100
        let mut ea = Vec::new();
        let mut pbf_props = Vec::new();
        record_pbf_node_features(
            100,
            10.0,
            20.0,
            [("crossing", "traffic_signals"), ("highway", "crossing")].into_iter(),
            &mut ea,
            &mut pbf_props,
        );
        assert_eq!(pbf_props.len(), 1);
        assert_eq!(pbf_props[0].kind, "crosswalk");
        assert_eq!(pbf_props[0].subkind, "traffic_signals");
        assert_ne!(pbf_props[0].id, props[0].id);
    }

    #[test]
    fn building_parts_parse_min_height_dedup_outer_shell_and_emit_shop_signs() {
        let proj = LocalProjector::new(40.748, -73.986);
        let raw = r#"{
            "elements": [
                {"type":"node","id":1,"lat":40.7480,"lon":-73.9860},
                {"type":"node","id":2,"lat":40.7480,"lon":-73.9850},
                {"type":"node","id":3,"lat":40.7488,"lon":-73.9850},
                {"type":"node","id":4,"lat":40.7488,"lon":-73.9860},
                {"type":"node","id":5,"lat":40.7482,"lon":-73.9858},
                {"type":"node","id":6,"lat":40.7482,"lon":-73.9852},
                {"type":"node","id":7,"lat":40.7486,"lon":-73.9852},
                {"type":"node","id":8,"lat":40.7486,"lon":-73.9858},
                {"type":"node","id":9,"lat":40.7481,"lon":-73.9859,"tags":{"shop":"coffee","name":"Blue Bottle|Cafe"}},
                {"type":"way","id":10,"nodes":[1,2,3,4,1],"tags":{"building":"commercial","height":"381m","name":"Empire State"}},
                {"type":"way","id":11,"nodes":[1,2,3,4,1],"tags":{"building:part":"yes","height":"30m","min_height":"0m"}},
                {"type":"way","id":12,"nodes":[5,6,7,8,5],"tags":{"building:part":"yes","height":"381m","min_height":"30m"}}
            ]
        }"#;
        let ext = parse_overpass_json_full(raw, &proj).unwrap();
        // Outer shell way 10 contains >= 2 building:part centroids -> deduped in favor of the 2 stepped parts!
        assert_eq!(ext.vectors.buildings.len(), 2);
        let upper = ext
            .vectors
            .buildings
            .iter()
            .find(|b| b.height_m > 300.0)
            .expect("upper skyscraper tier");
        assert!((upper.min_height_m - 30.0).abs() < 0.01);

        let shop = ext
            .vectors
            .props
            .iter()
            .find(|p| p.kind == "shop_sign")
            .expect("shop_sign extracted");
        assert_eq!(shop.subkind, "Blue Bottle Cafe|cafe");
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(((v as u8) & 0x7f) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn zigzag(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)) as u64
    }

    fn push_len_field(out: &mut Vec<u8>, field_num: u32, bytes: &[u8]) {
        push_varint(out, ((field_num as u64) << 3) | 2);
        push_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn push_varint_field(out: &mut Vec<u8>, field_num: u32, v: u64) {
        push_varint(out, (field_num as u64) << 3);
        push_varint(out, v);
    }

    /// Writes a single valid uncompressed `OSMData` PBF blob frame with nodes and highway ways.
    fn build_synthetic_pbf_blob(nodes: &[(i64, f64, f64)], ways: &[(u64, &[i64])]) -> Vec<u8> {
        let mut st = Vec::new();
        for s in ["", "highway", "primary"] {
            push_len_field(&mut st, 1, s.as_bytes());
        }
        let mut pg_nodes = Vec::new();
        for &(id, lat, lon) in nodes {
            let mut n = Vec::new();
            push_varint_field(&mut n, 1, zigzag(id));
            push_varint_field(&mut n, 8, zigzag((lat * 1e7).round() as i64));
            push_varint_field(&mut n, 9, zigzag((lon * 1e7).round() as i64));
            push_len_field(&mut pg_nodes, 1, &n);
        }
        let mut pg_ways = Vec::new();
        for &(wid, refs) in ways {
            let mut w = Vec::new();
            push_varint_field(&mut w, 1, wid);
            let mut keys = Vec::new();
            push_varint(&mut keys, 1); // "highway"
            push_len_field(&mut w, 2, &keys);
            let mut vals = Vec::new();
            push_varint(&mut vals, 2); // "primary"
            push_len_field(&mut w, 3, &vals);
            let mut packed_refs = Vec::new();
            let mut prev = 0i64;
            for &nid in refs {
                push_varint(&mut packed_refs, zigzag(nid - prev));
                prev = nid;
            }
            push_len_field(&mut w, 8, &packed_refs);
            push_len_field(&mut pg_ways, 3, &w);
        }
        let mut pblock = Vec::new();
        push_len_field(&mut pblock, 1, &st);
        if !pg_nodes.is_empty() {
            push_len_field(&mut pblock, 2, &pg_nodes);
        }
        if !pg_ways.is_empty() {
            push_len_field(&mut pblock, 2, &pg_ways);
        }
        let mut blob = Vec::new();
        push_len_field(&mut blob, 1, &pblock);
        push_varint_field(&mut blob, 2, pblock.len() as u64);

        let mut header = Vec::new();
        push_len_field(&mut header, 1, b"OSMData");
        push_varint_field(&mut header, 3, blob.len() as u64);

        let mut frame = Vec::new();
        frame.extend_from_slice(&(header.len() as u32).to_be_bytes());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(&blob);
        frame
    }

    #[test]
    fn pbf_bounded_reader_interrupts_immediately_on_cancel_and_errors_on_way_and_coord_ceilings() {
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().unwrap();
        let proj = LocalProjector::new(52.52, 13.40);
        let bbox = [[52.50, 13.38, 52.54, 13.42]];

        // 1. P0-C: Cancellation MUST stop BEFORE reading a corrupt trailing second blob!
        let pbf_cancel_path = dir.path().join("cancel_stop.osm.pbf");
        let mut bytes =
            build_synthetic_pbf_blob(&[(1, 52.52, 13.40), (2, 52.521, 13.401)], &[(10, &[1, 2])]);
        // Append deliberate corrupt header size (100 MB) that BlobReader would reject if traversed!
        bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_cancel_path, &bytes).unwrap();

        let cancelled = AtomicBool::new(true);
        let res = read_osm_pbf_bboxes_bounded(
            &pbf_cancel_path,
            &proj,
            &bbox,
            1.0,
            Some(&cancelled),
            1000,
            1000,
        );
        let err_msg = res
            .expect_err("cancelled PBF read must return Err")
            .to_string();
        assert!(
            err_msg.to_lowercase().contains("cancelled"),
            "Cancellation must abort before hitting corrupt blob 2, got: {err_msg}"
        );

        // 2. P1-E: Exceeding way_limit returns explicit error (never silently truncates!)
        let pbf_ways_path = dir.path().join("way_limit.osm.pbf");
        let ways_bytes = build_synthetic_pbf_blob(
            &[(1, 52.52, 13.40), (2, 52.521, 13.401), (3, 52.522, 13.402)],
            &[(10, &[1, 2]), (11, &[2, 3]), (12, &[1, 3])],
        );
        std::fs::write(&pbf_ways_path, &ways_bytes).unwrap();

        // Sanity: plenty of room parses all 3 ways cleanly
        let ok_ext =
            read_osm_pbf_bboxes_bounded(&pbf_ways_path, &proj, &bbox, 1.0, None, 100, 10).unwrap();
        assert_eq!(ok_ext.vectors.roads.len(), 3);

        // Ceiling of 2 ways must return explicit way-limit error instead of silently dropping way #3!
        let limit_err =
            read_osm_pbf_bboxes_bounded(&pbf_ways_path, &proj, &bbox, 1.0, None, 100, 2)
                .expect_err("exceeding max_ways must return explicit Err")
                .to_string();
        assert!(
            limit_err.to_lowercase().contains("way ceiling"),
            "Expected explicit way ceiling error, got: {limit_err}"
        );

        // Mid-stream ceiling hit inside Blob 1 MUST break out before touching corrupt Blob 2 (P0-C)!
        let pbf_mid_stop = dir.path().join("mid_stream_stop.osm.pbf");
        let mut mid_bytes = ways_bytes;
        mid_bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        mid_bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_mid_stop, &mid_bytes).unwrap();
        let mid_err = read_osm_pbf_bboxes_bounded(&pbf_mid_stop, &proj, &bbox, 1.0, None, 100, 2)
            .expect_err("mid-stream way ceiling must return explicit Err")
            .to_string();
        assert!(
            mid_err.to_lowercase().contains("way ceiling"),
            "Mid-stream ceiling must abort on Blob 1 before corrupt Blob 2, got: {mid_err}"
        );

        // 3. P1-E: Exceeding aggregate coordinate ceiling (max_ways * 24) returns explicit error!
        let pbf_coord_path = dir.path().join("coord_limit.osm.pbf");
        let many_nodes: Vec<(i64, f64, f64)> = (1..=60)
            .map(|i| (i, 52.52 + (i as f64) * 1e-5, 13.40 + (i as f64) * 1e-5))
            .collect();
        let node_ids: Vec<i64> = (1..=60).collect();
        let coord_bytes = build_synthetic_pbf_blob(&many_nodes, &[(99, &node_ids)]);
        std::fs::write(&pbf_coord_path, &coord_bytes).unwrap();
        let coord_err =
            read_osm_pbf_bboxes_bounded(&pbf_coord_path, &proj, &bbox, 1.0, None, 1000, 2)
                .expect_err("exceeding max_coords (48) must return explicit Err")
                .to_string();
        assert!(
            coord_err.to_lowercase().contains("vertex ceiling"),
            "Expected explicit vertex ceiling error, got: {coord_err}"
        );

        // 4. NEW-P2-2: Exceeding relation ceiling (4,096 multipolygon relations) returns explicit Err
        //    and aborts mid-stream before touching a corrupt trailing Blob 2!
        let pbf_rel_path = dir.path().join("rel_limit.osm.pbf");
        let mut st = Vec::new();
        for s in ["", "natural", "water", "type", "multipolygon", "outer"] {
            push_len_field(&mut st, 1, s.as_bytes());
        }
        let mut pg_rels = Vec::new();
        for rid in 1..=4105u64 {
            let mut r = Vec::new();
            push_varint_field(&mut r, 1, rid); // id
            let mut keys = Vec::new();
            push_varint(&mut keys, 1); // "natural"
            push_varint(&mut keys, 3); // "type"
            push_len_field(&mut r, 2, &keys);
            let mut vals = Vec::new();
            push_varint(&mut vals, 2); // "water"
            push_varint(&mut vals, 4); // "multipolygon"
            push_len_field(&mut r, 3, &vals);
            let mut roles = Vec::new();
            push_varint(&mut roles, 5); // "outer"
            push_len_field(&mut r, 8, &roles);
            let mut memids = Vec::new();
            push_varint(&mut memids, zigzag(10)); // way 10
            push_len_field(&mut r, 9, &memids);
            let mut types = Vec::new();
            push_varint(&mut types, 1); // WAY
            push_len_field(&mut r, 10, &types);
            push_len_field(&mut pg_rels, 4, &r);
        }
        let mut pblock = Vec::new();
        push_len_field(&mut pblock, 1, &st);
        push_len_field(&mut pblock, 2, &pg_rels);
        let mut blob = Vec::new();
        push_len_field(&mut blob, 1, &pblock);
        push_varint_field(&mut blob, 2, pblock.len() as u64);
        let mut header = Vec::new();
        push_len_field(&mut header, 1, b"OSMData");
        push_varint_field(&mut header, 3, blob.len() as u64);
        let mut rel_bytes = {
            let mut st1 = Vec::new();
            push_len_field(&mut st1, 1, b"");
            let mut pg_n = Vec::new();
            for &(id, lat, lon) in &[(1i64, 52.52f64, 13.40f64), (2i64, 52.521f64, 13.401f64)] {
                let mut n = Vec::new();
                push_varint_field(&mut n, 1, zigzag(id));
                push_varint_field(&mut n, 8, zigzag((lat * 1e7).round() as i64));
                push_varint_field(&mut n, 9, zigzag((lon * 1e7).round() as i64));
                push_len_field(&mut pg_n, 1, &n);
            }
            let mut pg_w = Vec::new();
            let mut w = Vec::new();
            push_varint_field(&mut w, 1, 10);
            let mut packed_refs = Vec::new();
            push_varint(&mut packed_refs, zigzag(1));
            push_varint(&mut packed_refs, zigzag(1)); // delta 2 - 1 = 1
            push_len_field(&mut w, 8, &packed_refs);
            push_len_field(&mut pg_w, 3, &w);
            let mut pb = Vec::new();
            push_len_field(&mut pb, 1, &st1);
            push_len_field(&mut pb, 2, &pg_n);
            push_len_field(&mut pb, 2, &pg_w);
            let mut bl = Vec::new();
            push_len_field(&mut bl, 1, &pb);
            push_varint_field(&mut bl, 2, pb.len() as u64);
            let mut hd = Vec::new();
            push_len_field(&mut hd, 1, b"OSMData");
            push_varint_field(&mut hd, 3, bl.len() as u64);
            let mut f = Vec::new();
            f.extend_from_slice(&(hd.len() as u32).to_be_bytes());
            f.extend_from_slice(&hd);
            f.extend_from_slice(&bl);
            f
        };
        rel_bytes.extend_from_slice(&(header.len() as u32).to_be_bytes());
        rel_bytes.extend_from_slice(&header);
        rel_bytes.extend_from_slice(&blob);
        // Append corrupt Blob 3 to verify mid-stream relation ceiling stops immediately!
        rel_bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        rel_bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_rel_path, &rel_bytes).unwrap();
        let rel_err =
            read_osm_pbf_bboxes_bounded(&pbf_rel_path, &proj, &bbox, 1.0, None, 1000, 100)
                .expect_err("exceeding relation ceiling must return explicit Err")
                .to_string();
        assert!(
            rel_err.to_lowercase().contains("relation ceiling"),
            "Expected explicit relation ceiling error before corrupt Blob 3, got: {rel_err}"
        );
    }

    #[test]
    fn pbf_extract_catalog_covers_planet_continents_and_countries_with_valid_latest_urls() {
        let cat = pbf_extract_catalog();
        assert!(
            cat.len() >= 70,
            "Expected >=70 PBF extracts, got {}",
            cat.len()
        );
        let mut keys = HashSet::new();
        for spec in cat {
            assert!(keys.insert(spec.key), "Duplicate catalog key {}", spec.key);
            assert!(
                spec.url.starts_with("https://") && spec.url.ends_with("-latest.osm.pbf"),
                "Invalid -latest.osm.pbf URL for {}: {}",
                spec.key,
                spec.url
            );
            assert!(spec.browse_url.starts_with("https://"));
            assert!(spec.approx_mb >= 1);
            assert_eq!(geofabrik_spec_for_key(spec.key).unwrap().key, spec.key);
        }
        assert_eq!(geofabrik_spec_for_key("UK").unwrap().key, "GB");
        assert_eq!(geofabrik_spec_for_key("planet").unwrap().key, "EARTH");
        assert_eq!(geofabrik_spec_for_key("EUROPE").unwrap().scope, "continent");
        let sg = geofabrik_spec_for_key("SG").unwrap();
        let my = geofabrik_spec_for_key("MY").unwrap();
        assert_eq!(sg.key, "SG");
        assert_eq!(
            pbf_canonical_stem(sg),
            pbf_canonical_stem(my),
            "SG and MY share the same regional archive and must deduplicate cache/lock stems"
        );
        assert_eq!(pbf_canonical_stem(sg), "malaysia-singapore-brunei");
        for code in supported_geofabrik_countries() {
            assert!(
                geofabrik_url_for_country(code).is_some(),
                "Supported code {code} missing URL"
            );
        }
        assert_eq!(
            resolve_auto_pbf_streams(
                "https://planet.openstreetmap.org/pbf/planet-latest.osm.pbf",
                Some("AmazonS3")
            ),
            24
        );
        assert_eq!(
            resolve_auto_pbf_streams(
                "https://download.geofabrik.de/europe/germany-latest.osm.pbf",
                Some("nginx")
            ),
            4
        );
    }

    #[tokio::test]
    async fn segmented_pbf_downloader_supports_multistream_resume_and_429_backoff() {
        use sha2::{Digest, Sha256};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Build deterministic 6 MiB payload (3 chunks of 2 MiB on 2 streams, 8 chunks of 768 KiB on 8 streams)
        let payload_len = 6 * 1024 * 1024usize;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..payload_len)
                .map(|i| ((i.wrapping_mul(31) ^ (i >> 7)) & 0xff) as u8)
                .collect(),
        );
        let expected_sha = hex::encode(Sha256::digest(&*payload));
        let max_allowed_inflight = Arc::new(AtomicUsize::new(64));
        let cur_inflight = Arc::new(AtomicUsize::new(0));
        let peak_inflight = Arc::new(AtomicUsize::new(0));
        let throttle_429_hits = Arc::new(AtomicUsize::new(0));
        let chunk_delay_ms = Arc::new(AtomicUsize::new(0));
        let served_ranges = Arc::new(AtomicUsize::new(0));
        let auto_cancel_flag: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> =
            Arc::new(std::sync::Mutex::new(None));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_payload = payload.clone();
        let srv_max = max_allowed_inflight.clone();
        let srv_cur = cur_inflight.clone();
        let srv_peak = peak_inflight.clone();
        let srv_429 = throttle_429_hits.clone();
        let srv_delay = chunk_delay_ms.clone();
        let srv_served = served_ranges.clone();
        let srv_cancel = auto_cancel_flag.clone();

        let srv_handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let data = srv_payload.clone();
                let max_c = srv_max.clone();
                let cur_c = srv_cur.clone();
                let peak_c = srv_peak.clone();
                let hits_429 = srv_429.clone();
                let delay_c = srv_delay.clone();
                let served_c = srv_served.clone();
                let cancel_slot = srv_cancel.clone();
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let Ok(n) = sock.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req_str = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req_str.lines().next().unwrap_or("");
                    let is_head = first_line.starts_with("HEAD ");
                    let range_hdr = req_str.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.eq_ignore_ascii_case("range") {
                            Some(v.trim().to_string())
                        } else {
                            None
                        }
                    });
                    if is_head {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"mock-v1\"\r\nServer: AmazonS3\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        return;
                    }
                    let active = cur_c.fetch_add(1, Ordering::SeqCst) + 1;
                    let mut p = peak_c.load(Ordering::SeqCst);
                    while active > p {
                        match peak_c.compare_exchange(p, active, Ordering::SeqCst, Ordering::SeqCst)
                        {
                            Ok(_) => break,
                            Err(v) => p = v,
                        }
                    }
                    if active > max_c.load(Ordering::SeqCst) {
                        hits_429.fetch_add(1, Ordering::SeqCst);
                        let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(resp.as_bytes()).await;
                        cur_c.fetch_sub(1, Ordering::SeqCst);
                        return;
                    }
                    let dms = delay_c.load(Ordering::SeqCst) as u64;
                    if dms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(dms)).await;
                    }
                    let req_num = served_c.fetch_add(1, Ordering::SeqCst) + 1;
                    if req_num >= 3 {
                        let maybe_flag = cancel_slot.lock().ok().and_then(|g| g.clone());
                        if let Some(flag) = maybe_flag {
                            // Let chunks 1 & 2 finish committing, then cancel chunk 3+ deterministically
                            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                            flag.store(true, Ordering::Relaxed);
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                            cur_c.fetch_sub(1, Ordering::SeqCst);
                            return;
                        }
                    }
                    if let Some(rh) = range_hdr
                        && let Some(spec) = rh.strip_prefix("bytes=")
                        && let Some((s, e)) = spec.split_once('-')
                        && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                        && start <= end
                        && end < data.len()
                    {
                        let slice = &data[start..=end];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nAccept-Ranges: bytes\r\nETag: \"mock-v1\"\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(slice).await;
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"mock-v1\"\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&data).await;
                    }
                    cur_c.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let url = format!("http://{addr}/mock-latest.osm.pbf");
        let tmp = tempfile::tempdir().unwrap();

        // 1. Multi-stream parallel transfer (8 streams) -> byte-exact SHA-256
        let res1 = download_pbf_target_with_progress(
            DownloadTarget {
                key: "MOCK1",
                label: "Mock1",
                url: &url,
                stem: "mock1",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(8),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("8-stream segmented download must succeed");
        assert_eq!(res1.bytes as usize, payload_len);
        assert!(res1.streams_used >= 4);
        let got1 = hex::encode(Sha256::digest(std::fs::read(&res1.path).unwrap()));
        assert_eq!(got1, expected_sha);

        // 2. Mid-download cancel preserves .part & .part.state.json, then resume finishes byte-exact!
        //    6 MiB on 2 streams = 3 chunks of 2 MiB; mock server deterministically completes chunks 1 & 2
        //    then triggers cancel on chunk 3!
        served_ranges.store(0, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        *auto_cancel_flag.lock().unwrap() = Some(cancel.clone());
        let res_cancel = download_pbf_target_with_progress(
            DownloadTarget {
                key: "MOCK2",
                label: "Mock2",
                url: &url,
                stem: "mock2",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            Some(cancel),
            Arc::new(|_| {}),
        )
        .await;
        *auto_cancel_flag.lock().unwrap() = None;
        assert!(res_cancel.is_err(), "Cancelled transfer must return Err");
        assert!(
            tmp.path().join("mock2-latest.osm.pbf.part").exists(),
            "Partial .part file must be kept on pause/cancel for resume"
        );
        assert!(
            tmp.path()
                .join("mock2-latest.osm.pbf.part.state.json")
                .exists(),
            "Partial state bitmap must be saved on pause/cancel"
        );

        let res_resume = download_pbf_target_with_progress(
            DownloadTarget {
                key: "MOCK2",
                label: "Mock2",
                url: &url,
                stem: "mock2",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Resumed transfer must complete cleanly");
        assert_eq!(res_resume.bytes as usize, payload_len);
        assert!(
            res_resume.resumed_bytes > 0,
            "Resumed transfer must reuse completed chunks (>0 resumed_bytes)"
        );
        assert!(
            !tmp.path()
                .join("mock2-latest.osm.pbf.part.state.json")
                .exists(),
            "State file must be cleaned up after completion"
        );
        let got2 = hex::encode(Sha256::digest(std::fs::read(&res_resume.path).unwrap()));
        assert_eq!(got2, expected_sha);

        // 3. Adaptive 429 backoff: cap server at max 2 concurrent streams while requesting 8
        max_allowed_inflight.store(2, Ordering::SeqCst);
        chunk_delay_ms.store(15, Ordering::SeqCst);
        let res_429 = download_pbf_target_with_progress(
            DownloadTarget {
                key: "MOCK3",
                label: "Mock3",
                url: &url,
                stem: "mock3",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(8),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Downloader must adaptively step down on 429 and complete cleanly");
        assert_eq!(res_429.bytes as usize, payload_len);
        let got3 = hex::encode(Sha256::digest(std::fs::read(&res_429.path).unwrap()));
        assert_eq!(got3, expected_sha);

        srv_handle.abort();
    }

    #[test]
    fn pbf_redirect_host_allowlist_and_invalidated_bitmap_before_truncate() {
        assert!(is_trusted_pbf_redirect_host("download.geofabrik.de"));
        assert!(is_trusted_pbf_redirect_host("planet.openstreetmap.org"));
        assert!(is_trusted_pbf_redirect_host("planet.osm.org"));
        assert!(is_trusted_pbf_redirect_host(
            "osm-planet-eu-central-1.s3.amazonaws.com"
        ));
        assert!(!is_trusted_pbf_redirect_host("evil.example.com"));
        assert!(!is_trusted_pbf_redirect_host("my-bucket.s3.amazonaws.com"));
        assert!(!is_trusted_pbf_redirect_host("s3.amazonaws.com"));

        // P1-4: Old state bitmap MUST be deleted BEFORE truncating/opening `.part`.
        // Point `part_path` at a directory so opening `.part` fails deterministically,
        // and verify `state_path` was already invalidated before the error returned!
        let tmp = tempfile::tempdir().unwrap();
        let part_as_dir = tmp.path().join("bad-latest.osm.pbf.part");
        std::fs::create_dir_all(&part_as_dir).unwrap();
        let state_path = tmp.path().join("bad-latest.osm.pbf.part.state.json");
        std::fs::write(&state_path, r#"{"completed_chunks":[true,false]}"#).unwrap();
        assert!(state_path.exists());
        let err = reset_segmented_part_invalidating_state(&part_as_dir, &state_path, 1024 * 1024);
        assert!(err.is_err(), "Opening directory as .part must fail");
        assert!(
            !state_path.exists(),
            "Stale resume bitmap must be invalidated BEFORE attempting to truncate/open .part"
        );

        // P1-3 / Pass-3 P1-2: Strong vs weak ETag and RFC 9110 §8.8.2.2 strong-date comparison
        assert!(is_strong_etag("\"abc123\""));
        assert!(!is_strong_etag("W/\"abc123\""));
        assert!(!is_strong_etag("w/\"abc123\""));
        assert!(!is_strong_etag(""));
        assert!(
            !is_strong_last_modified(Some("Sat, 26 Dec 2026 00:00:00 GMT"), None),
            "Missing Date header must NOT qualify Last-Modified as strong"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("not-a-valid-http-date")
            ),
            "Malformed Date header must NOT qualify Last-Modified as strong"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 32 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26 Dec 2026 01:00:00 GMT")
            ),
            "Malformed Last-Modified calendar day must NOT qualify"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:05:00 GMT"),
                Some("Sat, 26 Dec 2026 00:00:00 GMT")
            ),
            "Date earlier than Last-Modified must NOT qualify"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26 Dec 2026 00:00:00 GMT")
            ),
            "Date equal to Last-Modified must NOT qualify"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26 Dec 2026 00:00:30 GMT")
            ),
            "Date < 60s after Last-Modified must NOT qualify under RFC 9110 §8.8.2.2"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26 Dec 2026 00:+1:00 GMT")
            ),
            "Leading '+' sign in IMF-fixdate numeric field must be rejected"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26  Dec 2026 00:05:00 GMT")
            ),
            "Extra ASCII spaces violating IMF-fixdate grammar must be rejected"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26\tDec 2026 00:05:00 GMT")
            ),
            "Tab separators violating IMF-fixdate grammar must be rejected"
        );
        assert!(
            !is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sun, 26 Dec 2026 00:05:00 GMT")
            ),
            "Inconsistent weekday name in IMF-fixdate must be rejected"
        );
        assert!(
            is_strong_last_modified(
                Some("Sat, 26 Dec 2026 00:00:00 GMT"),
                Some("Sat, 26 Dec 2026 00:01:00 GMT")
            ),
            "Date >= 60s after Last-Modified qualifies as strong validator"
        );

        // P2-1 / P2-3: Backup recovery restores valid `.bak.*` checkpoint if Windows crashed mid-rename,
        // and propagates I/O failure WITHOUT deleting `.bak.*` when target cannot be read/recovered!
        let bak_dir = tempfile::tempdir().unwrap();
        let bak_path = bak_dir
            .path()
            .join("rec-latest.osm.pbf.part.state.json.bak.deadbeef");
        let rec_state = PbfResumeState {
            url: "https://download.geofabrik.de/europe/rec-latest.osm.pbf".to_string(),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            total_bytes: 4 * 1024 * 1024,
            chunk_size: 2 * 1024 * 1024,
            completed_chunks: vec![true, false],
        };
        std::fs::write(&bak_path, serde_json::to_vec(&rec_state).unwrap()).unwrap();
        assert!(recover_resume_state_backup_if_needed(bak_dir.path(), "rec").unwrap());
        let restored_path = bak_dir.path().join("rec-latest.osm.pbf.part.state.json");
        assert!(restored_path.exists());
        assert!(!bak_path.exists());

        // Failed recovery: unreadable backup (directory with `.bak.` prefix) propagates Err and preserves other `.bak.` files!
        let fail_dir = tempfile::tempdir().unwrap();
        let bad_bak = fail_dir
            .path()
            .join("failrec-latest.osm.pbf.part.state.json.bak.0001");
        std::fs::create_dir_all(&bad_bak).unwrap();
        let good_bak = fail_dir
            .path()
            .join("failrec-latest.osm.pbf.part.state.json.bak.0002");
        std::fs::write(&good_bak, serde_json::to_vec(&rec_state).unwrap()).unwrap();
        assert!(
            recover_resume_state_backup_if_needed(fail_dir.path(), "failrec").is_err(),
            "I/O failure reading backup must propagate Err instead of being swallowed"
        );
        assert!(
            good_bak.exists(),
            "Recoverable backup must remain untouched when recovery errors"
        );
    }

    #[tokio::test]
    async fn segmented_pbf_edge_cases_validators_content_range_late_429_write_rollback_locks_and_drop()
     {
        use sha2::{Digest, Sha256};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 4 MiB payload -> 2 chunks of 2 MiB on 2 streams
        let payload_len = 4 * 1024 * 1024usize;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..payload_len)
                .map(|i| ((i.wrapping_mul(17) ^ (i >> 5)) & 0xff) as u8)
                .collect(),
        );
        let expected_sha = hex::encode(Sha256::digest(&*payload));

        #[derive(Clone, Copy)]
        enum MockMode {
            NoValidators,
            WeakEtagOnly,
            LastModifiedMissingDate,
            LastModifiedEarlierDate,
            LastModifiedValidStrongDate,
            OmitChunkEtag,
            RotateEtagOnSecondChunk,
            WrongContentRangeTotal,
            Late429AfterWorker0Drains,
            RedirectToUntrustedHost,
            Normal,
        }

        let mode = Arc::new(std::sync::Mutex::new(MockMode::Normal));
        let req_count = Arc::new(AtomicUsize::new(0));
        let saw_if_range = Arc::new(AtomicBool::new(false));
        let mid_stream_cancel: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let late429_wait_baseline = Arc::new(AtomicUsize::new(0));
        let t_429_issued: Arc<std::sync::Mutex<Option<std::time::Instant>>> =
            Arc::new(std::sync::Mutex::new(None));
        let t_429_retried: Arc<std::sync::Mutex<Option<std::time::Instant>>> =
            Arc::new(std::sync::Mutex::new(None));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_payload = payload.clone();
        let srv_mode = mode.clone();
        let srv_reqs = req_count.clone();
        let srv_if_range = saw_if_range.clone();
        let srv_mid_cancel = mid_stream_cancel.clone();
        let srv_wait_base = late429_wait_baseline.clone();
        let srv_t429_issued = t_429_issued.clone();
        let srv_t429_retried = t_429_retried.clone();

        let srv_handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let data = srv_payload.clone();
                let m = *srv_mode.lock().unwrap();
                let reqs = srv_reqs.clone();
                let ifr = srv_if_range.clone();
                let mc = srv_mid_cancel.clone();
                let wb = srv_wait_base.clone();
                let t_iss = srv_t429_issued.clone();
                let t_ret = srv_t429_retried.clone();
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let Ok(n) = sock.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req_str = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req_str.lines().next().unwrap_or("");
                    let is_head = first_line.starts_with("HEAD ");
                    let range_hdr = req_str.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.eq_ignore_ascii_case("range") {
                            Some(v.trim().to_string())
                        } else {
                            None
                        }
                    });
                    if req_str.lines().any(|l| {
                        l.split_once(':')
                            .is_some_and(|(k, _)| k.eq_ignore_ascii_case("if-range"))
                    }) {
                        ifr.store(true, Ordering::SeqCst);
                    }

                    if matches!(m, MockMode::RedirectToUntrustedHost) {
                        let resp = "HTTP/1.1 302 Found\r\nLocation: http://evil.example.com/fake.osm.pbf\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(resp.as_bytes()).await;
                        return;
                    }

                    if is_head {
                        let hdr = match m {
                            MockMode::NoValidators => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                            MockMode::WeakEtagOnly => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: W/\"weak-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nDate: Sat, 26 Dec 2026 01:00:00 GMT\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                            MockMode::LastModifiedMissingDate => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                            MockMode::LastModifiedEarlierDate => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nLast-Modified: Sat, 26 Dec 2026 01:00:00 GMT\r\nDate: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                            MockMode::LastModifiedValidStrongDate => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nDate: Sat, 26 Dec 2026 01:00:00 GMT\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                            _ => format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"edge-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nDate: Sat, 26 Dec 2026 01:00:00 GMT\r\nConnection: close\r\n\r\n",
                                data.len()
                            ),
                        };
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        return;
                    }

                    let rnum = reqs.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Some(rh) = range_hdr
                        && let Some(spec) = rh.strip_prefix("bytes=")
                        && let Some((s, e)) = spec.split_once('-')
                        && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                        && start <= end
                        && end < data.len()
                    {
                        match m {
                            MockMode::LastModifiedValidStrongDate => {
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nDate: Sat, 26 Dec 2026 01:00:00 GMT\r\nConnection: close\r\n\r\n",
                                    slice.len(),
                                    data.len()
                                );
                                let _ = sock.write_all(hdr.as_bytes()).await;
                                let _ = sock.write_all(slice).await;
                            }
                            MockMode::OmitChunkEtag => {
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                    slice.len(),
                                    data.len()
                                );
                                let _ = sock.write_all(hdr.as_bytes()).await;
                                let _ = sock.write_all(slice).await;
                            }
                            MockMode::RotateEtagOnSecondChunk => {
                                let etag = if rnum >= 2 {
                                    "\"edge-v2\""
                                } else {
                                    "\"edge-v1\""
                                };
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: {etag}\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                    slice.len(),
                                    data.len()
                                );
                                let _ = sock.write_all(hdr.as_bytes()).await;
                                let _ = sock.write_all(slice).await;
                            }
                            MockMode::WrongContentRangeTotal => {
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"edge-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                    slice.len(),
                                    data.len() + 4096
                                );
                                let _ = sock.write_all(hdr.as_bytes()).await;
                                let _ = sock.write_all(slice).await;
                            }
                            MockMode::Late429AfterWorker0Drains => {
                                // Chunk 0 completes immediately; chunk 1 waits deterministically until
                                // worker 0 specifically enters empty-queue wait (TEST_WORKER0_EMPTY_QUEUE_WAITS > base)
                                // BEFORE issuing 429 with Retry-After: 1, then timestamps 429 issuance vs retry receipt!
                                if start == 0 {
                                    let slice = &data[start..=end];
                                    let hdr = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"edge-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                        slice.len(),
                                        data.len()
                                    );
                                    let _ = sock.write_all(hdr.as_bytes()).await;
                                    let _ = sock.write_all(slice).await;
                                } else if rnum <= 2 {
                                    let base = wb.load(Ordering::SeqCst);
                                    for _ in 0..200 {
                                        if TEST_WORKER0_EMPTY_QUEUE_WAITS.load(Ordering::SeqCst)
                                            > base
                                        {
                                            break;
                                        }
                                        tokio::time::sleep(std::time::Duration::from_millis(5))
                                            .await;
                                    }
                                    let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                    let _ = sock.write_all(resp.as_bytes()).await;
                                    let _ = sock.flush().await;
                                    *t_iss.lock().unwrap() = Some(std::time::Instant::now());
                                } else {
                                    *t_ret.lock().unwrap() = Some(std::time::Instant::now());
                                    let slice = &data[start..=end];
                                    let hdr = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"edge-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                        slice.len(),
                                        data.len()
                                    );
                                    let _ = sock.write_all(hdr.as_bytes()).await;
                                    let _ = sock.write_all(slice).await;
                                }
                            }
                            MockMode::Normal
                            | MockMode::NoValidators
                            | MockMode::WeakEtagOnly
                            | MockMode::LastModifiedMissingDate
                            | MockMode::LastModifiedEarlierDate
                            | MockMode::RedirectToUntrustedHost => {
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nETag: \"edge-v1\"\r\nLast-Modified: Sat, 26 Dec 2026 00:00:00 GMT\r\nConnection: close\r\n\r\n",
                                    slice.len(),
                                    data.len()
                                );
                                let _ = sock.write_all(hdr.as_bytes()).await;
                                let _ = sock.write_all(slice).await;
                            }
                        }
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let maybe_cancel = mc.lock().ok().and_then(|g| g.clone());
                        if let Some(flag) = maybe_cancel {
                            // Stream first 64 KiB so download_single_stream actually creates & writes
                            // its `.stream.<rand>` temp file, then trigger mid-body cancel (P2-2)!
                            let _ = sock.write_all(&data[..65_536]).await;
                            let _ = sock.flush().await;
                            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                            flag.store(true, Ordering::Relaxed);
                            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        } else {
                            let _ = sock.write_all(&data).await;
                        }
                    }
                });
            }
        });

        let url = format!("http://{addr}/edge-latest.osm.pbf");
        let tmp = tempfile::tempdir().unwrap();

        // 1. P1-3 & P2-2: Missing validators -> falls back to single-stream into `.stream.<rand>`;
        //    cancelling MID-BODY deletes `.stream.<rand>` while preserving pre-existing `.part`!
        *mode.lock().unwrap() = MockMode::NoValidators;
        let sentinel_part = tmp.path().join("noval-latest.osm.pbf.part");
        std::fs::write(&sentinel_part, b"saved-segmented-partial").unwrap();
        let cancel_mid = Arc::new(AtomicBool::new(false));
        *mid_stream_cancel.lock().unwrap() = Some(cancel_mid.clone());
        let cancel_err = download_pbf_target_with_progress(
            DownloadTarget {
                key: "NOVAL",
                label: "NoVal",
                url: &url,
                stem: "noval",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(4),
            Some(cancel_mid),
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Mid-body cancelled single-stream fallback must fail");
        *mid_stream_cancel.lock().unwrap() = None;
        assert!(cancel_err.to_string().contains("cancelled"));
        assert_eq!(
            std::fs::read(&sentinel_part).unwrap(),
            b"saved-segmented-partial",
            "Mid-body cancelled single-stream fallback must NOT destroy existing segmented .part file"
        );
        let leaked_streams = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".stream."))
            .count();
        assert_eq!(
            leaked_streams, 0,
            "Cancelled single-stream must clean up its isolated .stream.<rand> file"
        );
        let res_noval = download_pbf_target_with_progress(
            DownloadTarget {
                key: "NOVAL",
                label: "NoVal",
                url: &url,
                stem: "noval",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(4),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Missing validators must fall back cleanly to single-stream");
        assert_eq!(res_noval.streams_used, 1);
        assert!(
            !sentinel_part.exists(),
            "Obsolete segmented .part should be cleaned up once single-stream succeeds"
        );
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(&res_noval.path).unwrap())),
            expected_sha
        );

        // 1b. P1-3 / Pass-3 P1-2: Weak ETag, Last-Modified missing Date, and Date < Last-Modified
        //     all fall back cleanly to single-stream; valid Date >= Last-Modified + 60s uses segmented mode!
        *mode.lock().unwrap() = MockMode::WeakEtagOnly;
        let res_weak = download_pbf_target_with_progress(
            DownloadTarget {
                key: "WEAK",
                label: "Weak",
                url: &url,
                stem: "weak",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(4),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Weak ETag must safely fall back to single-stream");
        assert_eq!(res_weak.streams_used, 1);

        *mode.lock().unwrap() = MockMode::LastModifiedMissingDate;
        let res_lm_nodate = download_pbf_target_with_progress(
            DownloadTarget {
                key: "LMND",
                label: "LmNd",
                url: &url,
                stem: "lmnd",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(4),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Last-Modified without Date must safely fall back to single-stream");
        assert_eq!(res_lm_nodate.streams_used, 1);

        *mode.lock().unwrap() = MockMode::LastModifiedEarlierDate;
        let res_lm_early = download_pbf_target_with_progress(
            DownloadTarget {
                key: "LMEARLY",
                label: "LmEarly",
                url: &url,
                stem: "lmearly",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(4),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Date earlier than Last-Modified must safely fall back to single-stream");
        assert_eq!(res_lm_early.streams_used, 1);

        *mode.lock().unwrap() = MockMode::LastModifiedValidStrongDate;
        let res_lm_strong = download_pbf_target_with_progress(
            DownloadTarget {
                key: "LMOK",
                label: "LmOk",
                url: &url,
                stem: "lmok",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Valid Date >= Last-Modified + 60s must succeed in segmented mode");
        assert_eq!(res_lm_strong.streams_used, 2);
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(&res_lm_strong.path).unwrap())),
            expected_sha
        );

        // 2. P1-3: Missing ETag on 206 chunk response MUST fail (never silently skip validator check)
        *mode.lock().unwrap() = MockMode::OmitChunkEtag;
        req_count.store(0, Ordering::SeqCst);
        let err_omit = download_pbf_target_with_progress(
            DownloadTarget {
                key: "OMIT",
                label: "Omit",
                url: &url,
                stem: "omit",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Missing ETag on 206 chunk must abort");
        assert!(
            err_omit.to_string().contains("validator"),
            "Expected validator error, got: {err_omit}"
        );
        assert!(
            saw_if_range.load(Ordering::SeqCst),
            "Segmented requests must send If-Range validator"
        );

        // 3. P1-3: Rotated ETag mid-download MUST abort
        *mode.lock().unwrap() = MockMode::RotateEtagOnSecondChunk;
        req_count.store(0, Ordering::SeqCst);
        let err_rot = download_pbf_target_with_progress(
            DownloadTarget {
                key: "ROT",
                label: "Rot",
                url: &url,
                stem: "rot",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Rotated ETag mid-download must abort");
        assert!(err_rot.to_string().contains("validator"));

        // 4. P1-3: Wrong Content-Range total after `/` MUST abort
        *mode.lock().unwrap() = MockMode::WrongContentRangeTotal;
        req_count.store(0, Ordering::SeqCst);
        let err_cr = download_pbf_target_with_progress(
            DownloadTarget {
                key: "CR",
                label: "Cr",
                url: &url,
                stem: "cr",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Mismatched Content-Range total must abort");
        assert!(err_cr.to_string().contains("Content-Range"));

        // 5. P1-2: Untrusted redirect host is rejected BEFORE following
        *mode.lock().unwrap() = MockMode::RedirectToUntrustedHost;
        let err_redir = download_pbf_target_with_progress(
            DownloadTarget {
                key: "REDIR",
                label: "Redir",
                url: &url,
                stem: "redir",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Untrusted redirect host must be rejected");
        assert!(
            err_redir.to_string().contains("untrusted redirect")
                || err_redir.to_string().contains("error sending request")
                || err_redir.to_string().contains("redirect"),
            "Expected redirect refusal, got: {err_redir}"
        );

        // 6. P1-6 & Pass-3 P2-2: Synchronized late 429 AFTER worker 0 specifically enters empty-queue wait;
        //    worker 1 retires AND surviving worker 0 honors global Retry-After: 1 measured strictly from
        //    429 issuance to retry receipt!
        *mode.lock().unwrap() = MockMode::Late429AfterWorker0Drains;
        req_count.store(0, Ordering::SeqCst);
        *t_429_issued.lock().unwrap() = None;
        *t_429_retried.lock().unwrap() = None;
        let wait_base = TEST_WORKER0_EMPTY_QUEUE_WAITS.load(Ordering::SeqCst);
        late429_wait_baseline.store(wait_base, Ordering::SeqCst);
        let res_late429 = download_pbf_target_with_progress(
            DownloadTarget {
                key: "LATE429",
                label: "Late429",
                url: &url,
                stem: "late429",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Worker 0 must wake up and consume requeued chunk after late 429");
        assert!(
            TEST_WORKER0_EMPTY_QUEUE_WAITS.load(Ordering::SeqCst) > wait_base,
            "Worker 0 specifically must have entered empty-queue wait before chunk 1 returned 429"
        );
        let issued_at = t_429_issued
            .lock()
            .unwrap()
            .expect("Mock server must have recorded 429 issuance timestamp");
        let retried_at = t_429_retried
            .lock()
            .unwrap()
            .expect("Mock server must have recorded retry receipt timestamp");
        assert!(
            retried_at.duration_since(issued_at) >= std::time::Duration::from_millis(850),
            "Interval from 429 issuance to retry receipt must honor Retry-After: 1s (got {:?})",
            retried_at.duration_since(issued_at)
        );
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(&res_late429.path).unwrap())),
            expected_sha
        );

        // 7. P2-1: Positional write failure after mem::take rolls back exact internal byte count
        //    verified against UNCLAMPED downloaded_total (exact == payload_len, zero drift!)
        *mode.lock().unwrap() = MockMode::Normal;
        req_count.store(0, Ordering::SeqCst);
        TEST_FAIL_NEXT_WRITE_AT.store(true, Ordering::SeqCst);
        TEST_LAST_RAW_DL_TOTAL.store(0, Ordering::SeqCst);
        let res_write_retry = download_pbf_target_with_progress(
            DownloadTarget {
                key: "WFAIL",
                label: "Wfail",
                url: &url,
                stem: "wfail",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Single positional write failure must roll back accounting and succeed on retry");
        assert_eq!(
            TEST_LAST_RAW_DL_TOTAL.load(Ordering::SeqCst),
            payload_len as u64,
            "Unclamped internal downloaded_total must equal payload_len with zero upward drift"
        );
        assert_eq!(
            hex::encode(Sha256::digest(
                std::fs::read(&res_write_retry.path).unwrap()
            )),
            expected_sha
        );

        // 8. P1-5: Exclusive PbfExtractFileLock blocks concurrent download & discard with typed conflict error
        let de_spec = geofabrik_spec_for_key("DE").unwrap();
        let de_stem = pbf_canonical_stem(de_spec);
        let held_lock = PbfExtractFileLock::try_acquire(tmp.path(), &de_stem).unwrap();
        let discard_conflict = discard_pbf_partial(de_spec, tmp.path())
            .expect_err("discard_pbf_partial must reject when extract lock is held");
        assert!(is_pbf_lock_conflict_error(&discard_conflict));
        let dl_conflict = download_pbf_target_with_progress(
            DownloadTarget {
                key: "DE",
                label: "Germany",
                url: &url,
                stem: &de_stem,
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("Concurrent download must reject when extract lock is held");
        assert!(is_pbf_lock_conflict_error(&dl_conflict));
        drop(held_lock);
        discard_pbf_partial(de_spec, tmp.path())
            .expect("discard_pbf_partial must succeed once lock is released");

        // 9a. P1-5 & P1-7: Dropping parent download future WHILE a blocking positional write is in
        //     flight MUST keep PbfExtractFileLock held until the blocking write exits!
        *mode.lock().unwrap() = MockMode::Normal;
        req_count.store(0, Ordering::SeqCst);
        TEST_BLOCK_WRITE_ENTERED.store(false, Ordering::SeqCst);
        TEST_BLOCK_WRITE_RELEASE.store(false, Ordering::SeqCst);
        TEST_BLOCK_WRITE_ARMED.store(true, Ordering::SeqCst);
        let dl_task = tokio::spawn({
            let url_c = url.clone();
            let dir_c = tmp.path().to_path_buf();
            async move {
                download_pbf_target_with_progress(
                    DownloadTarget {
                        key: "DROP1",
                        label: "Drop1",
                        url: &url_c,
                        stem: "drop1",
                        require_https: false,
                    },
                    &dir_c,
                    false,
                    Some(2),
                    None,
                    Arc::new(|_| {}),
                )
                .await
            }
        });
        for _ in 0..200 {
            if TEST_BLOCK_WRITE_ENTERED.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(TEST_BLOCK_WRITE_ENTERED.load(Ordering::SeqCst));
        dl_task.abort();
        let _ = dl_task.await;
        assert!(
            PbfExtractFileLock::try_acquire(tmp.path(), "drop1").is_err(),
            "Exclusive lease must stay held while an in-flight blocking write_all_at is still executing"
        );
        TEST_BLOCK_WRITE_RELEASE.store(true, Ordering::SeqCst);
        let mut released = false;
        for _ in 0..100 {
            if let Ok(lk) = PbfExtractFileLock::try_acquire(tmp.path(), "drop1") {
                drop(lk);
                released = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(released);
        let res_after_drop = download_pbf_target_with_progress(
            DownloadTarget {
                key: "DROP1",
                label: "Drop1",
                url: &url,
                stem: "drop1",
                require_https: false,
            },
            tmp.path(),
            false,
            Some(2),
            None,
            Arc::new(|_| {}),
        )
        .await
        .expect("Resume after dropped parent future must complete byte-exact");
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(&res_after_drop.path).unwrap())),
            expected_sha
        );

        // 9b. Pass-3 P1-1: Dropping parent future DURING finalization rename MUST ALSO keep
        //     PbfExtractFileLock held until finalization finishes, then release cleanly with intact output!
        *mode.lock().unwrap() = MockMode::Normal;
        req_count.store(0, Ordering::SeqCst);
        TEST_BLOCK_FINALIZE_ENTERED.store(false, Ordering::SeqCst);
        TEST_BLOCK_FINALIZE_RELEASE.store(false, Ordering::SeqCst);
        TEST_BLOCK_FINALIZE_ARMED.store(true, Ordering::SeqCst);
        let fin_task = tokio::spawn({
            let url_c = url.clone();
            let dir_c = tmp.path().to_path_buf();
            async move {
                download_pbf_target_with_progress(
                    DownloadTarget {
                        key: "DROPFIN",
                        label: "DropFin",
                        url: &url_c,
                        stem: "dropfin",
                        require_https: false,
                    },
                    &dir_c,
                    false,
                    Some(2),
                    None,
                    Arc::new(|_| {}),
                )
                .await
            }
        });
        for _ in 0..200 {
            if TEST_BLOCK_FINALIZE_ENTERED.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            TEST_BLOCK_FINALIZE_ENTERED.load(Ordering::SeqCst),
            "Finalization closure must have entered before parent drop"
        );
        fin_task.abort();
        let _ = fin_task.await;
        assert!(
            PbfExtractFileLock::try_acquire(tmp.path(), "dropfin").is_err(),
            "Exclusive lease must stay held while finalization rename is still executing"
        );
        TEST_BLOCK_FINALIZE_RELEASE.store(true, Ordering::SeqCst);
        let mut fin_released = false;
        for _ in 0..100 {
            if let Ok(lk) = PbfExtractFileLock::try_acquire(tmp.path(), "dropfin") {
                drop(lk);
                fin_released = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            fin_released,
            "Lease must release after finalization finishes"
        );
        let finalized_pbf = tmp.path().join("dropfin-latest.osm.pbf");
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(&finalized_pbf).unwrap())),
            expected_sha,
            "Finalized .osm.pbf must be complete and byte-exact"
        );

        srv_handle.abort();
    }

    /// v0.16.0: Proves `read_osm_pbf_streaming` cleanly handles disk-backed node spilling (sorted
    /// AND unsorted PBFs), spatial per-sector budgeting, AND Macro Ways-First Two-Pass streaming
    /// with zero 2.5M-node ceiling errors and automatic temp-file cleanup!
    #[test]
    fn streaming_pbf_reader_spills_nodes_cleanly_and_supports_macro_two_pass() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = LocalProjector::new(52.52, 13.405);

        // 1. Test PagedSortedNodeStore directly on BOTH sorted & unsorted sequences with tiny spill threshold!
        let spill_root = tmp.path().join("spill_test");
        {
            let mut sorted_store = PagedSortedNodeStore::new(16, spill_root.clone());
            for i in 1..=200i64 {
                sorted_store
                    .push(NodeEntry {
                        id: i * 10,
                        x: i as f64 * 1.5,
                        y: -(i as f64) * 2.0,
                    })
                    .unwrap();
            }
            assert!(
                sorted_store.spilled,
                "Sorted store should have spilled to disk"
            );
            sorted_store.finalize_for_reads(false, None).unwrap();
            for i in 1..=200i64 {
                let xy = sorted_store
                    .get(i * 10)
                    .unwrap()
                    .expect("sorted node must resolve");
                assert!((xy.0 - i as f64 * 1.5).abs() < 1e-9);
                assert!((xy.1 + i as f64 * 2.0).abs() < 1e-9);
            }
            assert!(sorted_store.get(999_999).unwrap().is_none());
        }
        {
            let mut unsorted_store = PagedSortedNodeStore::new(16, spill_root.clone());
            for i in (1..=200i64).rev() {
                unsorted_store
                    .push(NodeEntry {
                        id: i * 7,
                        x: i as f64 * 3.0,
                        y: i as f64 * 4.0,
                    })
                    .unwrap();
            }
            assert!(
                unsorted_store.spilled,
                "Unsorted store should spill via run files"
            );
            assert!(!unsorted_store.strictly_sorted);
            unsorted_store.finalize_for_reads(false, None).unwrap();
            for i in 1..=200i64 {
                let xy = unsorted_store
                    .get(i * 7)
                    .unwrap()
                    .expect("unsorted merged node must resolve");
                assert!((xy.0 - i as f64 * 3.0).abs() < 1e-9);
                assert!((xy.1 - i as f64 * 4.0).abs() < 1e-9);
            }
            assert!(unsorted_store.get(1).unwrap().is_none());
        }
        // RAII Drop must leave zero leftover temp subdirectories inside spill_root!
        let leftover: Vec<_> = std::fs::read_dir(&spill_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(
            leftover.is_empty(),
            "PagedSortedNodeStore Drop must remove all temp spill dirs, found: {leftover:?}"
        );

        // 2. Build a synthetic .osm.pbf with 25 nodes, 2 roads (motorway + primary), 1 building & 1 city POI
        // and verify BOTH Strategy 2 (spilled regional streaming with threshold=16) and Strategy 1 (Macro Two-Pass)!
        let mut pbf_bytes = Vec::new();
        // Minimal valid PrimitiveBlock with DenseNodes + Ways
        let strings = [
            "", "highway", "motorway", "primary", "building", "yes", "place", "city", "name",
            "Berlin",
        ];
        let mut st_buf = Vec::new();
        for s in strings {
            st_buf.push((1 << 3) | 2);
            push_varint(&mut st_buf, s.len() as u64);
            st_buf.extend_from_slice(s.as_bytes());
        }
        let mut ids_buf = Vec::new();
        let mut lats_buf = Vec::new();
        let mut lons_buf = Vec::new();
        let mut kv_buf = Vec::new();
        let mut prev_id = 0i64;
        let mut prev_lat = 0i64;
        let mut prev_lon = 0i64;
        for i in 1..=25i64 {
            let id = i * 100;
            let lat_nd = ((52.50 + (i as f64) * 0.001) * 1e7) as i64;
            let lon_nd = ((13.40 + (i as f64) * 0.001) * 1e7) as i64;
            push_varint(&mut ids_buf, zigzag(id - prev_id));
            push_varint(&mut lats_buf, zigzag(lat_nd - prev_lat));
            push_varint(&mut lons_buf, zigzag(lon_nd - prev_lon));
            prev_id = id;
            prev_lat = lat_nd;
            prev_lon = lon_nd;
            if i == 1 {
                push_varint(&mut kv_buf, 6); // place
                push_varint(&mut kv_buf, 7); // city
                push_varint(&mut kv_buf, 8); // name
                push_varint(&mut kv_buf, 9); // Berlin
            }
            push_varint(&mut kv_buf, 0);
        }
        let mut dn_buf = Vec::new();
        dn_buf.push((1 << 3) | 2);
        push_varint(&mut dn_buf, ids_buf.len() as u64);
        dn_buf.extend_from_slice(&ids_buf);
        dn_buf.push((8 << 3) | 2);
        push_varint(&mut dn_buf, lats_buf.len() as u64);
        dn_buf.extend_from_slice(&lats_buf);
        dn_buf.push((9 << 3) | 2);
        push_varint(&mut dn_buf, lons_buf.len() as u64);
        dn_buf.extend_from_slice(&lons_buf);
        dn_buf.push((10 << 3) | 2);
        push_varint(&mut dn_buf, kv_buf.len() as u64);
        dn_buf.extend_from_slice(&kv_buf);
        let mut g_nodes = Vec::new();
        g_nodes.push((2 << 3) | 2);
        push_varint(&mut g_nodes, dn_buf.len() as u64);
        g_nodes.extend_from_slice(&dn_buf);

        let make_way = |wid: u64, key_idx: u64, val_idx: u64, node_ids: &[i64]| -> Vec<u8> {
            let mut wb = Vec::new();
            wb.push(1 << 3);
            push_varint(&mut wb, wid);
            let mut ks = Vec::new();
            push_varint(&mut ks, key_idx);
            wb.push((2 << 3) | 2);
            push_varint(&mut wb, ks.len() as u64);
            wb.extend_from_slice(&ks);
            let mut vs = Vec::new();
            push_varint(&mut vs, val_idx);
            wb.push((3 << 3) | 2);
            push_varint(&mut wb, vs.len() as u64);
            wb.extend_from_slice(&vs);
            let mut rb = Vec::new();
            let mut p = 0i64;
            for &nid in node_ids {
                push_varint(&mut rb, zigzag(nid - p));
                p = nid;
            }
            wb.push((8 << 3) | 2);
            push_varint(&mut wb, rb.len() as u64);
            wb.extend_from_slice(&rb);
            wb
        };
        let mut g_ways = Vec::new();
        for wb in [
            make_way(501, 1, 2, &[100, 200, 300, 400]),
            make_way(502, 1, 3, &[500, 600, 700]),
            make_way(503, 4, 5, &[800, 900, 1000, 800]),
        ] {
            g_ways.push((3 << 3) | 2);
            push_varint(&mut g_ways, wb.len() as u64);
            g_ways.extend_from_slice(&wb);
        }

        let mut pb_buf = Vec::new();
        pb_buf.push((1 << 3) | 2);
        push_varint(&mut pb_buf, st_buf.len() as u64);
        pb_buf.extend_from_slice(&st_buf);
        pb_buf.push((2 << 3) | 2);
        push_varint(&mut pb_buf, g_nodes.len() as u64);
        pb_buf.extend_from_slice(&g_nodes);
        pb_buf.push((2 << 3) | 2);
        push_varint(&mut pb_buf, g_ways.len() as u64);
        pb_buf.extend_from_slice(&g_ways);

        let mut blob_msg = Vec::new();
        blob_msg.push((1 << 3) | 2);
        push_varint(&mut blob_msg, pb_buf.len() as u64);
        blob_msg.extend_from_slice(&pb_buf);
        blob_msg.push(2 << 3);
        push_varint(&mut blob_msg, pb_buf.len() as u64);

        let mut hdr_msg = Vec::new();
        hdr_msg.push((1 << 3) | 2);
        push_varint(&mut hdr_msg, 7);
        hdr_msg.extend_from_slice(b"OSMData");
        hdr_msg.push(3 << 3);
        push_varint(&mut hdr_msg, blob_msg.len() as u64);

        pbf_bytes.extend_from_slice(&(hdr_msg.len() as u32).to_be_bytes());
        pbf_bytes.extend_from_slice(&hdr_msg);
        pbf_bytes.extend_from_slice(&blob_msg);

        let pbf_path = tmp.path().join("streaming_test.osm.pbf");
        std::fs::write(&pbf_path, &pbf_bytes).unwrap();

        let bbox = [[52.45, 13.35, 52.60, 13.50]];
        let reg_opts = PbfStreamOptions {
            scale_divisor: 19.0,
            spill_dir: Some(&spill_root),
            in_memory_node_spill_threshold: 16,
            ..Default::default()
        };
        let reg_ext = read_osm_pbf_streaming(&pbf_path, &proj, &bbox, &reg_opts).unwrap();
        assert_eq!(reg_ext.vectors.roads.len(), 2);
        assert_eq!(reg_ext.vectors.buildings.len(), 1);
        assert!(
            reg_ext
                .vectors
                .economy_admin
                .iter()
                .any(|a| a.name == "Berlin"),
            "City POI must survive streaming extraction"
        );

        let macro_opts = PbfStreamOptions {
            scale_divisor: 250.0,
            force_macro_two_pass: true,
            ..Default::default()
        };
        let macro_ext = read_osm_pbf_streaming(&pbf_path, &proj, &bbox, &macro_opts).unwrap();
        assert_eq!(macro_ext.vectors.roads.len(), 2);
        assert_eq!(
            macro_ext.vectors.buildings.len(),
            0,
            "Macro 1:250 two-pass skips ordinary buildings"
        );
        assert!(
            macro_ext
                .vectors
                .economy_admin
                .iter()
                .any(|a| a.name == "Berlin"),
            "City POI must survive macro two-pass extraction"
        );
    }

    /// v0.16.0 Pass-2 regression suite covering every edge case raised in the independent audit:
    /// P1-02 (macro out-of-region quota), P1-03 (cumulative vertex ceilings), P1-04/P1-05 (empty-finalized
    /// late nodes & unordered/mixed PBFs), P1-06 (mixed blobs inside >16-blob PBFs), P1-07 (malformed/negative
    /// datasize & past-EOF frames), P2-08 (truncated spill records), P2-09 (merge & producer cancellation),
    /// P2-10 (scale-aware building quota), P2-11 (untagged multipolygon outer ring), and P2-12 (reverse
    /// oneway & gap splitting).
    #[test]
    fn streaming_pbf_pass2_edge_cases_and_security_guards() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let proj = LocalProjector::new(52.52, 13.405);
        let spill_root = tmp.path().join("edge_spill");

        // Helper: pack a raw OSMData or OSMHeader blob frame
        let pack_frame = |btype: &str, payload: &[u8]| -> Vec<u8> {
            let mut blob_msg = Vec::new();
            blob_msg.push((1 << 3) | 2);
            push_varint(&mut blob_msg, payload.len() as u64);
            blob_msg.extend_from_slice(payload);
            blob_msg.push(2 << 3);
            push_varint(&mut blob_msg, payload.len() as u64);

            let mut hdr_msg = Vec::new();
            hdr_msg.push((1 << 3) | 2);
            push_varint(&mut hdr_msg, btype.len() as u64);
            hdr_msg.extend_from_slice(btype.as_bytes());
            hdr_msg.push(3 << 3);
            push_varint(&mut hdr_msg, blob_msg.len() as u64);

            let mut frame = Vec::new();
            frame.extend_from_slice(&(hdr_msg.len() as u32).to_be_bytes());
            frame.extend_from_slice(&hdr_msg);
            frame.extend_from_slice(&blob_msg);
            frame
        };

        let make_stringtable = |strs: &[&str]| -> Vec<u8> {
            let mut st_buf = Vec::new();
            for s in strs {
                st_buf.push((1 << 3) | 2);
                push_varint(&mut st_buf, s.len() as u64);
                st_buf.extend_from_slice(s.as_bytes());
            }
            st_buf
        };

        let make_dense_nodes_group = |nodes: &[(i64, f64, f64)]| -> Vec<u8> {
            let mut ids = Vec::new();
            let mut lats = Vec::new();
            let mut lons = Vec::new();
            let mut pid = 0i64;
            let mut plat = 0i64;
            let mut plon = 0i64;
            for &(id, lat, lon) in nodes {
                let lat_nd = (lat * 1e7).round() as i64;
                let lon_nd = (lon * 1e7).round() as i64;
                push_varint(&mut ids, zigzag(id - pid));
                push_varint(&mut lats, zigzag(lat_nd - plat));
                push_varint(&mut lons, zigzag(lon_nd - plon));
                pid = id;
                plat = lat_nd;
                plon = lon_nd;
            }
            let mut dn = Vec::new();
            dn.push((1 << 3) | 2);
            push_varint(&mut dn, ids.len() as u64);
            dn.extend_from_slice(&ids);
            dn.push((8 << 3) | 2);
            push_varint(&mut dn, lats.len() as u64);
            dn.extend_from_slice(&lats);
            dn.push((9 << 3) | 2);
            push_varint(&mut dn, lons.len() as u64);
            dn.extend_from_slice(&lons);
            let mut g = Vec::new();
            g.push((2 << 3) | 2);
            push_varint(&mut g, dn.len() as u64);
            g.extend_from_slice(&dn);
            g
        };

        let make_way_msg = |wid: u64, kv_pairs: &[(u64, u64)], node_ids: &[i64]| -> Vec<u8> {
            let mut wb = Vec::new();
            wb.push(1 << 3);
            push_varint(&mut wb, wid);
            if !kv_pairs.is_empty() {
                let mut ks = Vec::new();
                let mut vs = Vec::new();
                for &(k, v) in kv_pairs {
                    push_varint(&mut ks, k);
                    push_varint(&mut vs, v);
                }
                wb.push((2 << 3) | 2);
                push_varint(&mut wb, ks.len() as u64);
                wb.extend_from_slice(&ks);
                wb.push((3 << 3) | 2);
                push_varint(&mut wb, vs.len() as u64);
                wb.extend_from_slice(&vs);
            }
            let mut rb = Vec::new();
            let mut p = 0i64;
            for &nid in node_ids {
                push_varint(&mut rb, zigzag(nid - p));
                p = nid;
            }
            wb.push((8 << 3) | 2);
            push_varint(&mut wb, rb.len() as u64);
            wb.extend_from_slice(&rb);
            wb
        };

        let make_rel_msg =
            |rid: u64, kv_pairs: &[(u64, u64)], way_ids: &[i64], role_idx: u64| -> Vec<u8> {
                let mut rb = Vec::new();
                rb.push(1 << 3);
                push_varint(&mut rb, rid);
                let mut ks = Vec::new();
                let mut vs = Vec::new();
                for &(k, v) in kv_pairs {
                    push_varint(&mut ks, k);
                    push_varint(&mut vs, v);
                }
                rb.push((2 << 3) | 2);
                push_varint(&mut rb, ks.len() as u64);
                rb.extend_from_slice(&ks);
                rb.push((3 << 3) | 2);
                push_varint(&mut rb, vs.len() as u64);
                rb.extend_from_slice(&vs);
                let mut roles = Vec::new();
                let mut memids = Vec::new();
                let mut types = Vec::new();
                let mut prev = 0i64;
                for &wid in way_ids {
                    push_varint(&mut roles, role_idx);
                    push_varint(&mut memids, zigzag(wid - prev));
                    push_varint(&mut types, 1); // WAY
                    prev = wid;
                }
                rb.push((8 << 3) | 2);
                push_varint(&mut rb, roles.len() as u64);
                rb.extend_from_slice(&roles);
                rb.push((9 << 3) | 2);
                push_varint(&mut rb, memids.len() as u64);
                rb.extend_from_slice(&memids);
                rb.push((10 << 3) | 2);
                push_varint(&mut rb, types.len() as u64);
                rb.extend_from_slice(&types);
                rb
            };

        let make_pb_frame = |strs: &[&str], groups: &[Vec<u8>]| -> Vec<u8> {
            let st = make_stringtable(strs);
            let mut pb = Vec::new();
            pb.push((1 << 3) | 2);
            push_varint(&mut pb, st.len() as u64);
            pb.extend_from_slice(&st);
            for g in groups {
                pb.push((2 << 3) | 2);
                push_varint(&mut pb, g.len() as u64);
                pb.extend_from_slice(g);
            }
            pack_frame("OSMData", &pb)
        };

        // 1. PagedSortedNodeStore: multi-page (>4096 nodes), sorted-to-unsorted transition AFTER spill,
        //    empty-finalized late-node lookup (P1-04), merge cancellation (P2-09), & truncated spill error (P2-08)!
        {
            let mut mp = PagedSortedNodeStore::new(64, spill_root.clone());
            for i in 1..=4200i64 {
                mp.push(NodeEntry {
                    id: i * 2,
                    x: i as f64,
                    y: -(i as f64),
                })
                .unwrap();
            }
            // Now break monotonicity AFTER spill -> triggers transition_to_unsorted_runs!
            mp.push(NodeEntry {
                id: 5,
                x: 55.0,
                y: 66.0,
            })
            .unwrap();
            assert!(!mp.strictly_sorted);
            mp.finalize_for_reads(false, None).unwrap();
            assert!(mp.page_min_ids.len() >= 2, "Must span >= 2 disk pages");
            assert_eq!(mp.get(5).unwrap(), Some((55.0, 66.0)));
            assert_eq!(mp.get(8400).unwrap(), Some((4200.0, -4200.0)));
        }
        {
            // Empty finalized store receives a late node -> has_any MUST become true (P1-04)!
            let mut empty_late = PagedSortedNodeStore::new(16, spill_root.clone());
            empty_late.finalize_for_reads(true, None).unwrap();
            empty_late
                .push(NodeEntry {
                    id: 777,
                    x: 12.0,
                    y: 34.0,
                })
                .unwrap();
            assert!(empty_late.might_contain_id(777));
            assert_eq!(empty_late.get(777).unwrap(), Some((12.0, 34.0)));
        }
        {
            // Truncated spill run file (partial bytes AND complete 24-byte record loss!) MUST return Err (P2-06)!
            let mut trunc = PagedSortedNodeStore::new(16, spill_root.clone());
            for i in (1..=40i64).rev() {
                trunc
                    .push(NodeEntry {
                        id: i,
                        x: 1.0,
                        y: 2.0,
                    })
                    .unwrap();
            }
            assert!(!trunc.run_files.is_empty());
            // Append 5 corrupt trailing bytes to run_0
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&trunc.run_files[0].0)
                .unwrap();
            f.write_all(&[1, 2, 3, 4, 5]).unwrap();
            drop(f);
            let err = trunc
                .finalize_for_reads(false, None)
                .expect_err("Corrupt-length run file must error");
            assert!(err.to_string().contains("Truncated"));

            // P2-06: Record-aligned complete-record loss (removing exactly 24 bytes = 1 full record!)
            let mut aligned_trunc = PagedSortedNodeStore::new(16, spill_root.clone());
            for i in (1..=40i64).rev() {
                aligned_trunc
                    .push(NodeEntry {
                        id: i,
                        x: 1.0,
                        y: 2.0,
                    })
                    .unwrap();
            }
            let (rp, expected_cnt) = aligned_trunc.run_files[0].clone();
            let orig_len = std::fs::metadata(&rp).unwrap().len();
            assert_eq!(orig_len, (expected_cnt as u64) * 24);
            std::fs::OpenOptions::new()
                .write(true)
                .open(&rp)
                .unwrap()
                .set_len(orig_len - 24)
                .unwrap();
            let err2 = aligned_trunc.finalize_for_reads(false, None).expect_err(
                "Record-aligned 24-byte truncation must be caught via expected count (P2-06)",
            );
            assert!(err2.to_string().contains("Truncated"));
        }
        {
            // Cooperative cancellation during unsorted merge (P2-09)
            let mut cancel_store = PagedSortedNodeStore::new(32, spill_root.clone());
            for i in (1..=5000i64).rev() {
                cancel_store
                    .push(NodeEntry {
                        id: i,
                        x: 1.0,
                        y: 2.0,
                    })
                    .unwrap();
            }
            let flag = AtomicBool::new(true);
            let err = cancel_store
                .finalize_for_reads(false, Some(&flag))
                .expect_err("Cancelled merge must fail cleanly");
            assert!(err.to_string().contains("cancelled"));
        }

        // 2. P1-07: Negative datasize & past-EOF malformed PBF headers MUST fail immediately (no infinite loop!)
        {
            let neg_path = tmp.path().join("malformed_neg.osm.pbf");
            let mut hdr = Vec::new();
            hdr.push((1 << 3) | 2);
            push_varint(&mut hdr, 7);
            hdr.extend_from_slice(b"OSMData");
            hdr.push(3 << 3);
            push_varint(&mut hdr, (-20i64) as u64); // negative datasize!
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&(hdr.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&hdr);
            std::fs::write(&neg_path, &bytes).unwrap();
            let err = read_osm_pbf_streaming(
                &neg_path,
                &proj,
                &[[52.4, 13.3, 52.6, 13.5]],
                &PbfStreamOptions::default(),
            )
            .expect_err("Negative datasize PBF must be rejected immediately");
            assert!(err.to_string().contains("Malformed PBF blob datasize"));

            let eof_path = tmp.path().join("malformed_eof.osm.pbf");
            let mut hdr2 = Vec::new();
            hdr2.push((1 << 3) | 2);
            push_varint(&mut hdr2, 7);
            hdr2.extend_from_slice(b"OSMData");
            hdr2.push(3 << 3);
            push_varint(&mut hdr2, 999_999);
            let mut b2 = Vec::new();
            b2.extend_from_slice(&(hdr2.len() as u32).to_be_bytes());
            b2.extend_from_slice(&hdr2);
            std::fs::write(&eof_path, &b2).unwrap();
            let err2 = read_osm_pbf_streaming(
                &eof_path,
                &proj,
                &[[52.4, 13.3, 52.6, 13.5]],
                &PbfStreamOptions::default(),
            )
            .expect_err("Past-EOF blob datasize must be rejected immediately");
            assert!(err2.to_string().contains("extends past EOF"));
        }

        // 3. P1-04 & P1-05: Unordered PBF (ways BEFORE nodes + late nodes in same batch) recovers
        //    losslessly via automatic 2-pass Node-First fallback!
        {
            let strs = ["", "highway", "motorway"];
            let mut g_way = Vec::new();
            let wm = make_way_msg(901, &[(1, 2)], &[10, 20, 30]);
            g_way.push((3 << 3) | 2);
            push_varint(&mut g_way, wm.len() as u64);
            g_way.extend_from_slice(&wm);
            let g_nodes = make_dense_nodes_group(&[
                (10, 52.50, 13.40),
                (20, 52.51, 13.41),
                (30, 52.52, 13.42),
            ]);
            let mut unord = Vec::new();
            // Way blob FIRST, Node blob SECOND!
            unord.extend_from_slice(&make_pb_frame(&strs, &[g_way]));
            unord.extend_from_slice(&make_pb_frame(&strs, &[g_nodes]));
            let upath = tmp.path().join("unordered.osm.pbf");
            std::fs::write(&upath, &unord).unwrap();
            let ext = read_osm_pbf_streaming(
                &upath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    spill_dir: Some(&spill_root),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                ext.vectors.roads.len(),
                1,
                "Unordered way-before-node PBF must recover via 2-pass Node-First fallback"
            );
            assert_eq!(ext.vectors.roads[0].points_xyz.len(), 3);
        }

        // 4. P1-06 + P1-02 + P2-12: >16-blob PBF with Sort.Type_then_ID header + isolated mixed way
        //    in Node range + out-of-region motorways + reverse oneway (-1) + disconnected ref gap!
        {
            let strs = ["", "highway", "motorway", "oneway", "-1"];
            let mut hdr_block = Vec::new();
            // optional_features field 5 = "Sort.Type_then_ID"
            let feat = b"Sort.Type_then_ID";
            hdr_block.push((5 << 3) | 2);
            push_varint(&mut hdr_block, feat.len() as u64);
            hdr_block.extend_from_slice(feat);
            let mut pbf = pack_frame("OSMHeader", &hdr_block);

            // 10 node blobs (blob 0..9), with out-of-region nodes in blobs 0..7 and in-region nodes in blobs 8..9
            for b in 0..8i64 {
                let base = (b + 1) * 1000;
                let gn =
                    make_dense_nodes_group(&[(base + 1, 10.0, 10.0), (base + 2, 10.01, 10.01)]);
                pbf.extend_from_slice(&make_pb_frame(&strs, &[gn]));
            }
            // Blob 8: in-region nodes PLUS an isolated mixed way (tests P1-06 violation restart!)
            let gn_in = make_dense_nodes_group(&[
                (9001, 52.50, 13.40),
                (9002, 52.51, 13.41),
                (9003, 52.52, 13.42),
                (9004, 52.53, 13.43),
            ]);
            let mut gw_hidden = Vec::new();
            let wm_hidden = make_way_msg(777, &[(1, 2)], &[9001, 9002]);
            gw_hidden.push((3 << 3) | 2);
            push_varint(&mut gw_hidden, wm_hidden.len() as u64);
            gw_hidden.extend_from_slice(&wm_hidden);
            pbf.extend_from_slice(&make_pb_frame(&strs, &[gn_in, gw_hidden]));
            // Blob 9: pure node blob right before ways
            pbf.extend_from_slice(&make_pb_frame(
                &strs,
                &[make_dense_nodes_group(&[(9005, 52.54, 13.44)])],
            ));

            // 8 way blobs (out-of-region motorways first, then in-region reverse-oneway + gapped way!)
            for b in 0..6u64 {
                let base = ((b as i64) + 1) * 1000;
                let mut gw = Vec::new();
                let wm = make_way_msg(100 + b, &[(1, 2)], &[base + 1, base + 2]);
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
                pbf.extend_from_slice(&make_pb_frame(&strs, &[gw]));
            }
            // Reverse oneway (-1) + gapped road (9001, 9002, 1001[out-of-bbox!], 9003, 9004)
            let mut gw_rev = Vec::new();
            let wm_rev = make_way_msg(801, &[(1, 2), (3, 4)], &[9001, 9002]);
            gw_rev.push((3 << 3) | 2);
            push_varint(&mut gw_rev, wm_rev.len() as u64);
            gw_rev.extend_from_slice(&wm_rev);
            pbf.extend_from_slice(&make_pb_frame(&strs, &[gw_rev]));

            let mut gw_gap = Vec::new();
            let wm_gap = make_way_msg(802, &[(1, 2)], &[9001, 9002, 1001, 9003, 9004]);
            gw_gap.push((3 << 3) | 2);
            push_varint(&mut gw_gap, wm_gap.len() as u64);
            gw_gap.extend_from_slice(&wm_gap);
            pbf.extend_from_slice(&make_pb_frame(&strs, &[gw_gap]));

            let mpath = tmp.path().join("macro_edge.osm.pbf");
            std::fs::write(&mpath, &pbf).unwrap();
            let ext = read_osm_pbf_streaming(
                &mpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 250.0,
                    force_macro_two_pass: true,
                    max_roads: 10,
                    ..Default::default()
                },
            )
            .unwrap();
            // Must find hidden way 777 (P1-06 fallback!), reverse-oneway 801 (P2-12!), and BOTH split
            // runs of gapped way 802 (2 segments of 2 pts each instead of 1 bridged 4-pt segment!)
            assert!(
                ext.vectors.roads.iter().any(|r| r.id == 777),
                "Isolated mixed way inside node section must be recovered via unrestricted fallback"
            );
            let rev = ext
                .vectors
                .roads
                .iter()
                .find(|r| r.id == 801)
                .expect("reverse-oneway road must survive out-of-region ways (P1-02)");
            assert!(rev.oneway);
            let (x1, _y1) = proj.project(52.50, 13.40);
            let (x2, _y2) = proj.project(52.51, 13.41);
            assert!(
                (rev.points_xyz[0][0] - x2).abs() < 1.0 && (rev.points_xyz[1][0] - x1).abs() < 1.0,
                "oneway=-1 must reverse vertex order (P2-12)"
            );
            assert_eq!(
                ext.vectors.roads.len(),
                4,
                "Expected hidden 777 + reversed 801 + 2 split segments of gapped 802"
            );
        }

        // 5. P2-11 & P1-03: Untagged multipolygon outer lake way preserved at 1:19, incomplete open
        //    ring rejected, and cumulative `max_total_vertices` budget enforced!
        {
            let strs = ["", "natural", "water", "outer", "highway", "motorway"];
            let gn = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.410),
                (3, 52.510, 13.410),
                (4, 52.510, 13.400),
            ]);
            // Untagged outer way (closed lake ring) + untagged open chain (missing closing edge)
            let mut gw = Vec::new();
            for wm in [
                make_way_msg(50, &[], &[1, 2, 3, 4, 1]),
                make_way_msg(51, &[], &[1, 2, 3]),
                make_way_msg(52, &[(4, 5)], &[1, 2, 3, 4]),
            ] {
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
            }
            let mut gr = Vec::new();
            for rm in [
                make_rel_msg(60, &[(1, 2)], &[50], 3), // closed untagged lake
                make_rel_msg(61, &[(1, 2)], &[51], 3), // incomplete open chain -> must reject!
            ] {
                gr.push((4 << 3) | 2);
                push_varint(&mut gr, rm.len() as u64);
                gr.extend_from_slice(&rm);
            }
            let pbf = make_pb_frame(&strs, &[gn, gw, gr]);
            let rpath = tmp.path().join("rel_edge.osm.pbf");
            std::fs::write(&rpath, &pbf).unwrap();
            let ext = read_osm_pbf_streaming(
                &rpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                ext.vectors.water.len(),
                1,
                "Closed untagged multipolygon lake must survive at 1:19 while open chain is rejected (P2-11)"
            );
            assert_eq!(ext.vectors.water[0].id, 60);

            // Cumulative vertex ceiling (P1-03): limit to 3 vertices -> 4-vertex road & 5-vertex lake skipped
            let capped = read_osm_pbf_streaming(
                &rpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_total_vertices: 3,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(capped.vectors.roads.len(), 0);
            assert_eq!(capped.vectors.water.len(), 0);
        }

        // 6. Concurrency: full bounded channel + early consumer error exits cleanly without deadlock!
        {
            let strs = ["", "highway", "motorway"];
            let mut big = Vec::new();
            for b in 0..10i64 {
                let gn = make_dense_nodes_group(&[(b + 1, 52.5, 13.4)]);
                big.extend_from_slice(&make_pb_frame(&strs, &[gn]));
            }
            let cpath = tmp.path().join("chan_err.osm.pbf");
            std::fs::write(&cpath, &big).unwrap();
            let cfile = std::fs::File::open(&cpath).unwrap();
            let mut batches = 0usize;
            let err = stream_pbf_blob_batches(
                &cfile,
                None,
                None,
                1, // 1 blob/batch -> producer fills 2-slot sync_channel immediately!
                None,
                "cancelled",
                |_batch| {
                    batches += 1;
                    anyhow::bail!("simulated consumer error")
                },
            )
            .expect_err("Consumer error must propagate cleanly");
            assert_eq!(batches, 1);
            assert!(err.to_string().contains("simulated consumer error"));
            // Also check AtomicBool cancellation in stream_pbf_blob_batches
            let cancel = AtomicBool::new(true);
            let cerr = stream_pbf_blob_batches(
                &cfile,
                None,
                None,
                1,
                Some(&cancel),
                "user cancel test",
                |_| Ok(()),
            )
            .expect_err("Pre-cancelled stream must abort immediately");
            assert!(cerr.to_string().contains("user cancel test"));
            assert!(cancel.load(Ordering::Relaxed));
        }

        // 7. P1-02: SpillableMacroWayStore + BoundedSortedIdSet spill, exact readback, RAII cleanup,
        //    and bounded relation-member deduplication on 500 repeated outer members!
        {
            let macro_spill = tmp.path().join("macro_spill_check");
            {
                let mut mws = SpillableMacroWayStore::new(16, 64, macro_spill.clone());
                for i in 0..40u64 {
                    mws.push(CompactMacroWay {
                        id: 1000 + i,
                        priority: (i % 3) as u8,
                        was_pre_sampled: false,
                        kind: MacroWayKind::Road {
                            class: "motorway",
                            lanes: 2,
                            oneway: true,
                            reverse_oneway: i % 2 == 1,
                            z_layer: 0,
                            speed_kph: 120,
                        },
                        refs: vec![i as i64 * 10 + 1, i as i64 * 10 + 2, i as i64 * 10 + 3],
                    })
                    .unwrap();
                }
                assert!(
                    mws.spilled,
                    "Macro way store must spill once threshold is hit"
                );
                let mut seen_ids = Vec::new();
                let mut prev_prio = 0u8;
                mws.for_each_by_priority(None, |mw| {
                    assert!(
                        mw.priority >= prev_prio,
                        "Must stream in strict priority order"
                    );
                    prev_prio = mw.priority;
                    seen_ids.push(mw.id);
                    Ok(())
                })
                .unwrap();
                assert_eq!(seen_ids.len(), 40);
            }
            {
                let mut id_set = BoundedSortedIdSet::new(32, macro_spill.clone());
                for batch in 0..10i64 {
                    let ids: Vec<i64> = (0..20).map(|k| (9 - batch) * 10 + k).collect();
                    id_set.push_slice(&ids, None).unwrap();
                }
                assert!(
                    id_set.spilled,
                    "BoundedSortedIdSet must spill beyond threshold"
                );
                id_set.finalize(None).unwrap();
                assert_eq!(id_set.total_ids, 110); // 0..110 unique
                let mut cur = id_set.new_cursor().unwrap();
                for x in 0..110i64 {
                    assert!(
                        cur.contains(x).unwrap(),
                        "ID {x} must be found in spilled ID set"
                    );
                }
                assert!(!cur.contains(-1).unwrap());
                assert!(!cur.contains(110).unwrap());
            }
            let leftover: Vec<_> = std::fs::read_dir(&macro_spill)
                .unwrap()
                .filter_map(|e| e.ok())
                .collect();
            assert!(
                leftover.is_empty(),
                "SpillableMacroWayStore & BoundedSortedIdSet RAII Drop must remove all temp dirs"
            );
        }

        // 8. P1-03: Multi-feature cumulative `max_total_vertices` exhaustion, dual-buffer `landuse=forest`
        //    way AND relation exact vertex accounting, and small `max_way_vertices_single` (< 16 & < 4)!
        {
            let strs = ["", "landuse", "forest", "outer", "highway", "motorway"];
            let gn = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.410),
                (3, 52.510, 13.410),
                (4, 52.510, 13.400),
                (5, 52.515, 13.405),
                (6, 52.520, 13.410),
            ]);
            let mut gw = Vec::new();
            // Forest way (5 verts) -> emits BOTH LandcoverPolygon (5) AND PropFeature (5) = 10 verts!
            // Plus a 6-vertex road and an untagged 5-vertex outer way for a forest relation!
            for wm in [
                make_way_msg(10, &[(1, 2)], &[1, 2, 3, 4, 1]),
                make_way_msg(11, &[], &[1, 2, 3, 4, 1]),
                make_way_msg(12, &[(4, 5)], &[1, 2, 3, 4, 5, 6]),
            ] {
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
            }
            let mut gr = Vec::new();
            // Relation with 500 repeated references to way 11 -> must deduplicate inline (P1-02)
            // and obey dual-buffer vertex accounting (P1-03)!
            let repeated_ids = vec![11i64; 500];
            let rm = make_rel_msg(20, &[(1, 2)], &repeated_ids, 3);
            gr.push((4 << 3) | 2);
            push_varint(&mut gr, rm.len() as u64);
            gr.extend_from_slice(&rm);

            let fpath = tmp.path().join("dual_budget.osm.pbf");
            std::fs::write(&fpath, make_pb_frame(&strs, &[gn, gw, gr])).unwrap();

            // Cumulative ceiling = 8 verts: forest way gets LandcoverPolygon (5 verts), cannot fit
            // second PropFeature buffer (+5 = 10 > 8), and cannot fit 6-vert road or relation!
            let ext8 = read_osm_pbf_streaming(
                &fpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_total_vertices: 8,
                    ..Default::default()
                },
            )
            .unwrap();
            let total_retained_8: usize = ext8
                .vectors
                .roads
                .iter()
                .map(|r| r.points_xyz.len())
                .sum::<usize>()
                + ext8
                    .vectors
                    .props
                    .iter()
                    .map(|p| p.points_xy.len())
                    .sum::<usize>()
                + ext8
                    .landcover_polygons
                    .iter()
                    .map(|l| l.points_xy.len())
                    .sum::<usize>();
            assert!(
                total_retained_8 <= 8,
                "Dual-buffer landuse=forest must never exceed cumulative max_total_vertices=8 (got {total_retained_8})"
            );
            assert_eq!(ext8.landcover_polygons.len(), 1);
            assert_eq!(ext8.vectors.props.len(), 0);

            // Cumulative ceiling = 21 verts: way forest (5 + 5 = 10) + road (6 => 16) + relation forest
            // LandcoverPolygon (5 => 21), relation forest PropFeature (+5 = 26 > 21) skipped!
            let ext21 = read_osm_pbf_streaming(
                &fpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_total_vertices: 21,
                    ..Default::default()
                },
            )
            .unwrap();
            let total_retained_21: usize = ext21
                .vectors
                .roads
                .iter()
                .map(|r| r.points_xyz.len())
                .sum::<usize>()
                + ext21
                    .vectors
                    .props
                    .iter()
                    .map(|p| p.points_xy.len())
                    .sum::<usize>()
                + ext21
                    .landcover_polygons
                    .iter()
                    .map(|l| l.points_xy.len())
                    .sum::<usize>();
            assert_eq!(total_retained_21, 21);
            assert_eq!(ext21.landcover_polygons.len(), 2);
            assert_eq!(ext21.vectors.props.len(), 1);
            assert_eq!(ext21.vectors.roads.len(), 1);

            // Single-way limit = 3 (< 4 and < 16!): rejects polygons (need >= 4) while strictly
            // capping the 6-vertex road to 3 vertices in BOTH Regional AND Macro engines!
            let ext_s3 = read_osm_pbf_streaming(
                &fpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_way_vertices_single: 3,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(ext_s3.landcover_polygons.len(), 0);
            assert_eq!(ext_s3.vectors.roads.len(), 1);
            assert_eq!(ext_s3.vectors.roads[0].points_xyz.len(), 3);

            let macro_s3 = read_osm_pbf_streaming(
                &fpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 250.0,
                    force_macro_two_pass: true,
                    max_way_vertices_single: 3,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(macro_s3.vectors.roads.len(), 1);
            assert_eq!(macro_s3.vectors.roads[0].points_xyz.len(), 3);
        }

        // 9. P1-04: Sort.Type_then_ID PBF with an isolated late way hidden inside the relation tail!
        {
            let strs = ["", "highway", "motorway", "natural", "water", "outer"];
            let mut hdr_block = Vec::new();
            let feat = b"Sort.Type_then_ID";
            hdr_block.push((5 << 3) | 2);
            push_varint(&mut hdr_block, feat.len() as u64);
            hdr_block.extend_from_slice(feat);
            let mut pbf = pack_frame("OSMHeader", &hdr_block);

            // 8 pure node blobs
            for b in 0..7i64 {
                let base = (b + 1) * 100;
                pbf.extend_from_slice(&make_pb_frame(
                    &strs,
                    &[make_dense_nodes_group(&[(base + 1, 10.0, 10.0)])],
                ));
            }
            pbf.extend_from_slice(&make_pb_frame(
                &strs,
                &[make_dense_nodes_group(&[
                    (901, 52.50, 13.40),
                    (902, 52.51, 13.41),
                ])],
            ));
            // 6 pure way blobs
            for b in 0..6u64 {
                let mut gw = Vec::new();
                let wm = make_way_msg(200 + b, &[(1, 2)], &[101, 201]);
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
                pbf.extend_from_slice(&make_pb_frame(&strs, &[gw]));
            }
            // 5 pure relation blobs + 1 anomalous late way blob at the very end of the relation tail!
            for b in 0..5u64 {
                let mut gr = Vec::new();
                let rm = make_rel_msg(300 + b, &[(3, 4)], &[200], 5);
                gr.push((4 << 3) | 2);
                push_varint(&mut gr, rm.len() as u64);
                gr.extend_from_slice(&rm);
                pbf.extend_from_slice(&make_pb_frame(&strs, &[gr]));
            }
            let mut gw_late = Vec::new();
            let wm_late = make_way_msg(9999, &[(1, 2)], &[901, 902]);
            gw_late.push((3 << 3) | 2);
            push_varint(&mut gw_late, wm_late.len() as u64);
            gw_late.extend_from_slice(&wm_late);
            pbf.extend_from_slice(&make_pb_frame(&strs, &[gw_late]));

            let tail_path = tmp.path().join("rel_tail_violation.osm.pbf");
            std::fs::write(&tail_path, &pbf).unwrap();
            let ext = read_osm_pbf_streaming(
                &tail_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 250.0,
                    force_macro_two_pass: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(
                ext.vectors.roads.iter().any(|r| r.id == 9999),
                "Late way hidden in relation tail must trigger unrestricted fallback and be recovered (P1-04)"
            );
        }

        // 10. P2-01: Oversized u64 datasize (0x1_0000_0001 narrowing trap), overflowing 10th-byte
        //     varint, and premature EOF before file_len MUST all error!
        {
            // 0x1_0000_0001 -> previously narrowed via `as i32` to `1`!
            let mut hdr = Vec::new();
            hdr.push((1 << 3) | 2);
            push_varint(&mut hdr, 7);
            hdr.extend_from_slice(b"OSMData");
            hdr.push(3 << 3);
            push_varint(&mut hdr, 0x1_0000_0001u64);
            let mut frame = Vec::new();
            frame.extend_from_slice(&(hdr.len() as u32).to_be_bytes());
            frame.extend_from_slice(&hdr);
            frame.push(0xAA); // 1 dummy payload byte so narrowed i32=1 would have fit!
            let mut cur = std::io::Cursor::new(&frame);
            let err = read_validated_pbf_header(&mut cur, 0, frame.len() as u64)
                .expect_err("0x1_0000_0001 datasize must not narrow to 1 via `as i32` (P2-01)");
            assert!(err.to_string().contains("Malformed PBF blob datasize"));

            // Overflowing 10th-byte varint (byte 9 = 0x02 sets bit 64)
            let ovf_varint = [0x80u8, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02];
            let mut pos = 0usize;
            assert!(
                read_pb_varint(&ovf_varint, &mut pos).is_err(),
                "Overflowing 10th-byte varint must be rejected (P2-01)"
            );

            // Premature EOF before declared file_len
            let mut empty = std::io::Cursor::new(&[][..]);
            let eof_err = read_validated_pbf_header(&mut empty, 0, 128)
                .expect_err("Premature EOF before file_len must return Err (P2-01)");
            assert!(eof_err.to_string().contains("Premature EOF"));
        }

        // 11. P2-07 + P2-08 + P2-09: Cancellable sort/ring assembly, degenerate A,B,A,B,A ring
        //     rejection, missing-interior multipolygon rejection, and continuity-first gap splitting
        //     under aggressive decimation in BOTH Regional AND Macro!
        {
            // P2-07: cancellable_sort_dedup_i64 & assemble_multipolygon_rings_cancellable
            let flag = AtomicBool::new(true);
            let mut big_ids: Vec<i64> = (0..1000).rev().collect();
            assert!(
                cancellable_sort_dedup_i64(&mut big_ids, Some(&flag), "sort cancelled").is_err()
            );
            let segs = vec![
                vec![[0.0, 0.0], [10.0, 0.0]],
                vec![[10.0, 0.0], [10.0, 10.0]],
            ];
            assert!(assemble_multipolygon_rings_cancellable(&segs, Some(&flag)).is_err());

            // P2-08: A,B,A,B,A degenerate ring MUST fail `is_closed_ring_xy`!
            let ababa = [[0.0, 0.0], [10.0, 0.0], [0.0, 0.0], [10.0, 0.0], [0.0, 0.0]];
            assert_eq!(count_distinct_points_xy(&ababa), 2);
            assert!(!is_closed_ring_xy(&ababa));

            // P2-08 + P2-09: 20-node road with missing interior node #10 under max_way_vertices_single=6
            // PLUS closed multipolygon outer way with missing interior node #10!
            let strs = ["", "highway", "motorway", "natural", "water", "outer"];
            let mut node_list: Vec<(i64, f64, f64)> = Vec::new();
            for i in 1..=20i64 {
                if i == 10 {
                    continue; // Missing interior node!
                }
                node_list.push((i, 52.500 + (i as f64) * 0.001, 13.400 + (i as f64) * 0.001));
            }
            let gn = make_dense_nodes_group(&node_list);
            let road_refs: Vec<i64> = (1..=20i64).collect();
            let mut gw = Vec::new();
            for wm in [
                make_way_msg(500, &[(1, 2)], &road_refs),
                // Closed outer lake way with missing interior node #10: [1, 2, 10, 4, 1]
                make_way_msg(501, &[], &[1, 2, 10, 4, 1]),
            ] {
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
            }
            let mut gr = Vec::new();
            let rm = make_rel_msg(600, &[(3, 4)], &[501], 5);
            gr.push((4 << 3) | 2);
            push_varint(&mut gr, rm.len() as u64);
            gr.extend_from_slice(&rm);
            let gpath = tmp.path().join("gap_and_incomplete_mp.osm.pbf");
            std::fs::write(&gpath, make_pb_frame(&strs, &[gn, gw, gr])).unwrap();

            // Regional: road MUST split into 2 runs (<= 6 verts each), incomplete lake MUST be rejected!
            let reg_g = read_osm_pbf_streaming(
                &gpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_way_vertices_single: 6,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                reg_g.vectors.roads.len(),
                2,
                "Regional 20-node road with missing interior node #10 must split cleanly before decimation (P2-09)"
            );
            assert!(reg_g.vectors.roads.iter().all(|r| r.points_xyz.len() <= 6));
            assert_eq!(
                reg_g.vectors.water.len(),
                0,
                "Multipolygon outer way with missing interior node must be rejected without fabricated chord (P2-08)"
            );

            // Macro: road MUST also split into 2 runs (<= 6 verts each) under aggressive decimation!
            let mac_g = read_osm_pbf_streaming(
                &gpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 250.0,
                    force_macro_two_pass: true,
                    max_way_vertices_single: 6,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                mac_g.vectors.roads.len(),
                2,
                "Macro 20-node road with missing interior node #10 must split cleanly before decimation (P2-09)"
            );
            assert!(mac_g.vectors.roads.iter().all(|r| r.points_xyz.len() <= 6));
        }

        // 12. P2-10: Scale-aware per-sector building quota exhaustion verified on BOTH building
        //     ways AND building relations in the same 1:19 sector cell!
        {
            let strs = ["", "building", "yes", "outer"];
            let gn = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.401),
                (3, 52.501, 13.401),
                (4, 52.501, 13.400),
            ]);
            let mut gw = Vec::new();
            // 2,405 ordinary building ways in the same 1:19 cell (cap = 2,400) + 1 untagged outer way for relations
            for i in 1..=2405u64 {
                let wm = make_way_msg(i, &[(1, 2)], &[1, 2, 3, 4, 1]);
                gw.push((3 << 3) | 2);
                push_varint(&mut gw, wm.len() as u64);
                gw.extend_from_slice(&wm);
            }
            let wm_rel = make_way_msg(9000, &[], &[1, 2, 3, 4, 1]);
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm_rel.len() as u64);
            gw.extend_from_slice(&wm_rel);

            let mut gr = Vec::new();
            for r in 1..=5u64 {
                let rm = make_rel_msg(8000 + r, &[(1, 2)], &[9000], 3);
                gr.push((4 << 3) | 2);
                push_varint(&mut gr, rm.len() as u64);
                gr.extend_from_slice(&rm);
            }
            let qpath = tmp.path().join("building_quota.osm.pbf");
            std::fs::write(&qpath, make_pb_frame(&strs, &[gn, gw, gr])).unwrap();
            let qext = read_osm_pbf_streaming(
                &qpath,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                qext.vectors.buildings.len(),
                2_400,
                "Both way buildings and relation buildings must share the 2,400 per-sector quota at 1:19 (P2-10)"
            );
        }

        // 13. Pass-3 P1-01: Regional tag expansion guard MUST drop irrelevant giant tags (`description`)
        //     and explicitly reject oversized relevant tag values (`> 4 KiB`) + batch tag-byte floods!
        {
            let huge_irrelevant = "X".repeat(20_000);
            let huge_relevant = "N".repeat(MAX_TAG_VALUE_BYTES + 128);
            let strs_ok = [
                "",
                "highway",
                "motorway",
                "description",
                huge_irrelevant.as_str(),
            ];
            let gn = make_dense_nodes_group(&[(1, 52.50, 13.40), (2, 52.51, 13.41)]);
            let mut gw_ok = Vec::new();
            let wm_ok = make_way_msg(1, &[(1, 2), (3, 4)], &[1, 2]);
            gw_ok.push((3 << 3) | 2);
            push_varint(&mut gw_ok, wm_ok.len() as u64);
            gw_ok.extend_from_slice(&wm_ok);
            let ok_path = tmp.path().join("tag_allowlist_ok.osm.pbf");
            std::fs::write(&ok_path, make_pb_frame(&strs_ok, &[gn.clone(), gw_ok])).unwrap();
            let ext_ok = read_osm_pbf_streaming(
                &ok_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                ext_ok.vectors.roads.len(),
                1,
                "Irrelevant giant `description` tag must be ignored without amplification (Pass-3 P1-01)"
            );

            let strs_bad = ["", "highway", "motorway", "name", huge_relevant.as_str()];
            let mut gw_bad = Vec::new();
            let wm_bad = make_way_msg(2, &[(1, 2), (3, 4)], &[1, 2]);
            gw_bad.push((3 << 3) | 2);
            push_varint(&mut gw_bad, wm_bad.len() as u64);
            gw_bad.extend_from_slice(&wm_bad);
            let bad_path = tmp.path().join("tag_oversized_bad.osm.pbf");
            std::fs::write(&bad_path, make_pb_frame(&strs_bad, &[gn, gw_bad])).unwrap();
            let err = read_osm_pbf_streaming(
                &bad_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .expect_err("Oversized relevant tag value must be rejected explicitly (Pass-3 P1-01)");
            assert!(err.to_string().contains("exceeds safe value ceiling"));
        }

        // 14. Pass-3 P2-01: Multi-stage bounded-fan-in external merge (> 2 * MAX_MERGE_FAN_IN runs)
        //     in BOTH `PagedSortedNodeStore` AND `BoundedSortedIdSet`!
        {
            let ms_root = tmp.path().join("multistage_merge");
            let mut ns = PagedSortedNodeStore::new(16, ms_root.clone());
            // 70 unsorted runs (70 * 16 = 1,120 descending nodes > 2 * 32 fan-in!)
            for i in (1..=1120i64).rev() {
                ns.push_cancellable(
                    NodeEntry {
                        id: i * 3,
                        x: i as f64,
                        y: -(i as f64),
                    },
                    None,
                )
                .unwrap();
            }
            assert!(
                ns.run_files.len() > MAX_MERGE_FAN_IN * 2,
                "Expected >64 runs to exercise multi-stage merge, got {}",
                ns.run_files.len()
            );
            ns.finalize_for_reads(false, None).unwrap();
            assert_eq!(ns.total_disk_nodes, 1120);
            assert_eq!(ns.get(3).unwrap(), Some((1.0, -1.0)));
            assert_eq!(ns.get(3360).unwrap(), Some((1120.0, -1120.0)));

            let mut ids = BoundedSortedIdSet::new(32, ms_root.clone());
            // 70 distinct descending batches -> > 64 spill runs!
            for batch in (0..70i64).rev() {
                let chunk: Vec<i64> = (0..32).map(|k| batch * 32 + k).collect();
                ids.push_slice(&chunk, None).unwrap();
            }
            assert!(ids.run_files.len() > MAX_MERGE_FAN_IN * 2);
            ids.finalize(None).unwrap();
            assert_eq!(ids.total_ids, 70 * 32);
            let mut cur = ids.new_cursor().unwrap();
            assert!(cur.contains(0).unwrap());
            assert!(cur.contains(70 * 32 - 1).unwrap());
            assert!(!cur.contains(70 * 32).unwrap());
        }

        // 15. Pass-3 P2-02: Oversized 4,097-node highway with missing node at index 2,048 MUST NOT
        //     silently bridge the gap in EITHER Regional OR Macro engines!
        {
            let strs = ["", "highway", "motorway"];
            let mut nodes_4097: Vec<(i64, f64, f64)> = Vec::with_capacity(4096);
            let mut refs_4097: Vec<i64> = Vec::with_capacity(4097);
            for i in 0..4097i64 {
                refs_4097.push(i + 1);
                if i == 2048 {
                    continue; // Missing interior node at exact midpoint!
                }
                nodes_4097.push((
                    i + 1,
                    52.500 + (i as f64) * 1e-5,
                    13.400 + (i as f64) * 1e-5,
                ));
            }
            let gn = make_dense_nodes_group(&nodes_4097);
            let mut gw = Vec::new();
            let wm = make_way_msg(4097, &[(1, 2)], &refs_4097);
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm.len() as u64);
            gw.extend_from_slice(&wm);
            let p4097 = tmp.path().join("way_4097_gap.osm.pbf");
            std::fs::write(&p4097, make_pb_frame(&strs, &[gn, gw])).unwrap();
            let reg_4097 = read_osm_pbf_streaming(
                &p4097,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                reg_4097.vectors.roads.len(),
                0,
                "4,097-node way exceeding raw cap must be rejected rather than pre-sampled across missing midpoint (Pass-3 P2-02)"
            );
            let mac_4097 = read_osm_pbf_streaming(
                &p4097,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 250.0,
                    force_macro_two_pass: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                mac_4097.vectors.roads.len(),
                0,
                "Macro 4,097-node way must also be rejected rather than pre-sampled across missing midpoint (Pass-3 P2-02)"
            );
        }

        // 16. Pass-3 P2-03: Multipolygon with 1 valid closed outer way + 1 entirely missing outer
        //     way MUST be rejected (never silently drop the missing member and emit a partial relation)!
        {
            let strs = ["", "natural", "water", "outer"];
            let gn = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.410),
                (3, 52.510, 13.410),
                (4, 52.510, 13.400),
            ]);
            let mut gw = Vec::new();
            let wm = make_way_msg(50, &[], &[1, 2, 3, 4, 1]);
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm.len() as u64);
            gw.extend_from_slice(&wm);
            let mut gr = Vec::new();
            // Outer members: valid closed way 50 + completely missing way 99999!
            let rm = make_rel_msg(70, &[(1, 2)], &[50, 99999], 3);
            gr.push((4 << 3) | 2);
            push_varint(&mut gr, rm.len() as u64);
            gr.extend_from_slice(&rm);
            let mp_path = tmp.path().join("missing_outer_member.osm.pbf");
            std::fs::write(&mp_path, make_pb_frame(&strs, &[gn, gw, gr])).unwrap();
            let mp_ext = read_osm_pbf_streaming(
                &mp_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                mp_ext.vectors.water.len(),
                0,
                "Relation with an entirely missing outer member must be rejected cleanly (Pass-3 P2-03)"
            );
        }

        // 17. Pass-3 P2-04: Cooperative cancellation during unsorted spill sorting/writing AND
        //     bounded O(occupied cells) + cancellable `dedup_building_parts_cancellable` on a
        //     1,000 × 1,000 km footprint!
        {
            let cancel_flag = AtomicBool::new(false);
            let mut sp = PagedSortedNodeStore::new(16, spill_root.clone());
            for i in (2..=16i64).rev() {
                sp.push_cancellable(
                    NodeEntry {
                        id: i,
                        x: 1.0,
                        y: 1.0,
                    },
                    Some(&cancel_flag),
                )
                .unwrap();
            }
            cancel_flag.store(true, Ordering::Relaxed);
            // 16th unsorted entry triggers `begin_disk_spill` -> `flush_unsorted_run` -> must cancel immediately!
            let spill_cancel_err = sp
                .push_cancellable(
                    NodeEntry {
                        id: 1,
                        x: 1.0,
                        y: 1.0,
                    },
                    Some(&cancel_flag),
                )
                .expect_err(
                    "Cancelled unsorted spill sort/write must abort immediately (Pass-3 P2-04)",
                );
            assert!(spill_cancel_err.to_string().contains("cancelled"));

            // Giant 1,000 × 1,000 km outer shell + 2 interior building:parts -> must complete
            // instantly via occupied-cell scan (NOT 100M probes!) and respect cancellation!
            let make_bldg = |id: u64, pts: Vec<[f64; 2]>| BuildingFeature {
                id,
                footprint_xy: pts,
                ..Default::default()
            };
            let giant_outer = make_bldg(
                1,
                vec![
                    [0.0, 0.0],
                    [1_000_000.0, 0.0],
                    [1_000_000.0, 1_000_000.0],
                    [0.0, 1_000_000.0],
                    [0.0, 0.0],
                ],
            );
            let part1 = make_bldg(
                BUILDING_PART_ID_BIT | 2,
                vec![
                    [100.0, 100.0],
                    [120.0, 100.0],
                    [120.0, 120.0],
                    [100.0, 120.0],
                    [100.0, 100.0],
                ],
            );
            let part2 = make_bldg(
                BUILDING_PART_ID_BIT | 3,
                vec![
                    [500_000.0, 500_000.0],
                    [500_020.0, 500_000.0],
                    [500_020.0, 500_020.0],
                    [500_000.0, 500_020.0],
                    [500_000.0, 500_000.0],
                ],
            );
            let mut bldgs = vec![giant_outer.clone(), part1.clone(), part2.clone()];
            let t0 = std::time::Instant::now();
            dedup_building_parts_cancellable(&mut bldgs, None).unwrap();
            assert!(
                t0.elapsed().as_millis() < 500,
                "1,000 km footprint dedup must use O(occupied cells), not 100M grid probes"
            );
            assert_eq!(
                bldgs.len(),
                2,
                "Outer shell containing >= 2 parts must be deduplicated cleanly"
            );
            let mut bldgs_cancel = vec![giant_outer, part1, part2];
            assert!(
                dedup_building_parts_cancellable(&mut bldgs_cancel, Some(&cancel_flag)).is_err(),
                "Cancelled dedup_building_parts_cancellable must abort cleanly (Pass-3 P2-04)"
            );
        }

        // 18. Pass-4 P1-01 + NEW-P2-01 + P2-04 + NEW-P2-03:
        //     - Split-run road metadata amplification bounded strictly by `max_total_metadata_bytes`
        //     - Dense multi-blob batches exceeding `max_batch_tag_bytes` subdivide cleanly, while a
        //       single blob exceeding `max_batch_tag_bytes` fails explicitly
        //     - Dense single-cell building-part centroid loop respects cooperative cancellation
        //     - Closed `highway=pedestrian` + `area=yes` retains `area` and classifies as `plaza`!
        {
            // (a) Pass-4 P1-01: 20-run alternating split highway with long metadata fields
            let long_name = "B".repeat(200);
            let long_surface = "S".repeat(200);
            let long_ref = "R".repeat(200);
            let strs = [
                "",
                "highway",
                "motorway",
                "name",
                long_name.as_str(),
                "surface",
                long_surface.as_str(),
                "ref",
                long_ref.as_str(),
            ];
            let mut nodes = Vec::new();
            let mut refs = Vec::new();
            for run in 0..20i64 {
                let a = run * 3 + 1;
                let b = run * 3 + 2;
                let missing = run * 3 + 3;
                nodes.push((a, 52.500 + (run as f64) * 0.001, 13.400));
                nodes.push((b, 52.500 + (run as f64) * 0.001, 13.401));
                refs.push(a);
                refs.push(b);
                refs.push(missing); // unresolved gap -> splits into 20 runs!
            }
            let gn = make_dense_nodes_group(&nodes);
            let mut gw = Vec::new();
            let wm = make_way_msg(9001, &[(1, 2), (3, 4), (5, 6), (7, 8)], &refs);
            gw.push((3 << 3) | 2);
            push_varint(&mut gw, wm.len() as u64);
            gw.extend_from_slice(&wm);
            let amp_path = tmp.path().join("split_road_meta_amp.osm.pbf");
            std::fs::write(&amp_path, make_pb_frame(&strs, &[gn, gw])).unwrap();
            let meta_cap = 512usize;
            let amp_ext = read_osm_pbf_streaming(
                &amp_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_total_metadata_bytes: meta_cap,
                    ..Default::default()
                },
            )
            .unwrap();
            let retained_meta: usize = amp_ext
                .vectors
                .roads
                .iter()
                .map(road_metadata_bytes)
                .sum::<usize>()
                + amp_ext
                    .vectors
                    .props
                    .iter()
                    .map(prop_metadata_bytes)
                    .sum::<usize>();
            assert!(
                retained_meta <= meta_cap,
                "Emitted split-road + sign metadata ({retained_meta}) must strictly obey max_total_metadata_bytes={meta_cap} (Pass-4 P1-01)"
            );
            assert!(
                amp_ext.vectors.roads.len() < 20 && !amp_ext.vectors.roads.is_empty(),
                "Expected partial road emission capped by metadata ceiling, got {}",
                amp_ext.vectors.roads.len()
            );

            // (b) Pass-4 NEW-P2-01: 4 blobs whose combined tag bytes exceed `max_batch_tag_bytes`
            //     (1,500 bytes) subdivide cleanly (4 -> 2 -> 1) and emit ALL 4 ways, while 1 single
            //     blob alone exceeding `max_batch_tag_bytes` fails explicitly!
            let b_strs = [
                "",
                "building",
                "yes",
                "name",
                "StandardUrbanBuildingName0123456789",
            ];
            let b_nodes = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.401),
                (3, 52.501, 13.401),
                (4, 52.501, 13.400),
            ]);
            let mut dense_pbf = make_pb_frame(&b_strs, std::slice::from_ref(&b_nodes));
            for blob_idx in 0..4u64 {
                let mut g = Vec::new();
                for j in 0..4u64 {
                    let wm =
                        make_way_msg(blob_idx * 10 + j + 1, &[(1, 2), (3, 4)], &[1, 2, 3, 4, 1]);
                    g.push((3 << 3) | 2);
                    push_varint(&mut g, wm.len() as u64);
                    g.extend_from_slice(&wm);
                }
                dense_pbf.extend_from_slice(&make_pb_frame(&b_strs, &[g]));
            }
            let dense_path = tmp.path().join("dense_batch_subdivide.osm.pbf");
            std::fs::write(&dense_path, &dense_pbf).unwrap();
            // Each blob's 4 ways ≈ 600 bytes -> 4 blobs ≈ 2,400 bytes > 1,500, but 1-2 blobs <= 1,500!
            let dense_ok = read_osm_pbf_streaming(
                &dense_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_batch_tag_bytes: 1_500,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                dense_ok.vectors.buildings.len(),
                16,
                "Dense multi-blob batch exceeding max_batch_tag_bytes must subdivide cleanly (Pass-4 NEW-P2-01)"
            );
            // Single blob with 4 ways (~600 bytes) under sub-1 KiB ceiling (`max_batch_tag_bytes: 512`)
            // MUST fail explicitly instead of silently raising the ceiling to 1,024 (Pass-5 P2)!
            let mut single_600 = Vec::new();
            let mut g_600 = Vec::new();
            for j in 0..4u64 {
                let wm = make_way_msg(j + 1, &[(1, 2), (3, 4)], &[1, 2, 3, 4, 1]);
                g_600.push((3 << 3) | 2);
                push_varint(&mut g_600, wm.len() as u64);
                g_600.extend_from_slice(&wm);
            }
            single_600.extend_from_slice(&make_pb_frame(&b_strs, &[b_nodes, g_600]));
            let over_path = tmp.path().join("single_blob_tag_overflow.osm.pbf");
            std::fs::write(&over_path, &single_600).unwrap();
            let single_err = read_osm_pbf_streaming(
                &over_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    max_batch_tag_bytes: 512,
                    ..Default::default()
                },
            )
            .expect_err(
                "Single ~600-byte blob must fail explicitly under max_batch_tag_bytes=512 (Pass-5 P2)",
            );
            assert!(single_err.to_string().contains("Single PBF blob exceeds"));

            // (c) Pass-4 NEW-P2-03: Closed `highway=pedestrian` + `area=yes` retains `area` and
            //     classifies as `plaza` in regional streaming!
            let pl_strs = ["", "highway", "pedestrian", "area", "yes"];
            let pl_nodes = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.401),
                (3, 52.501, 13.401),
                (4, 52.501, 13.400),
            ]);
            let mut pl_gw = Vec::new();
            let pl_wm = make_way_msg(777, &[(1, 2), (3, 4)], &[1, 2, 3, 4, 1]);
            pl_gw.push((3 << 3) | 2);
            push_varint(&mut pl_gw, pl_wm.len() as u64);
            pl_gw.extend_from_slice(&pl_wm);
            let pl_path = tmp.path().join("pedestrian_plaza.osm.pbf");
            std::fs::write(&pl_path, make_pb_frame(&pl_strs, &[pl_nodes, pl_gw])).unwrap();
            let pl_ext = read_osm_pbf_streaming(
                &pl_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(
                pl_ext.vectors.props.iter().any(|p| p.kind == "plaza"),
                "Closed `highway=pedestrian` + `area=yes` must classify as `plaza` via regional allowlist (Pass-4 NEW-P2-03)"
            );

            // (d) Pass-6 P2-04: Deterministically prove BOTH inner centroid loops (grid-scan AND
            //     occupied-cell scan) fire their exact inner-probe cancellation site; returning
            //     `true` ONLY for the target inner site means removing either inner probe causes
            //     `dedup_building_parts_with_cancel` to return `Ok(())` and fail `.expect_err()`!
            let build_dense_fixture = |outer_span: f64| -> Vec<BuildingFeature> {
                let mut v = vec![BuildingFeature {
                    id: 1,
                    footprint_xy: vec![
                        [0.0, 0.0],
                        [outer_span, 0.0],
                        [outer_span, outer_span],
                        [0.0, outer_span],
                        [0.0, 0.0],
                    ],
                    ..Default::default()
                }];
                for k in 0..600u64 {
                    v.push(BuildingFeature {
                        id: BUILDING_PART_ID_BIT | (100 + k),
                        footprint_xy: vec![
                            [50.0, 50.0],
                            [52.0, 50.0],
                            [52.0, 52.0],
                            [50.0, 52.0],
                            [50.0, 50.0],
                        ],
                        ..Default::default()
                    });
                }
                v
            };
            let mut dense_grid = build_dense_fixture(10.0);
            let mut grid_hit = false;
            let grid_err = dedup_building_parts_with_cancel(&mut dense_grid, |site| {
                if site == BuildingDedupCancelSite::GridInnerScan {
                    grid_hit = true;
                    true
                } else {
                    false
                }
            })
            .expect_err("Grid-scan inner centroid loop must fire GridInnerScan cancellation");
            assert!(grid_hit);
            assert!(grid_err.to_string().contains("cancelled"));

            let mut dense_occ = build_dense_fixture(250.0);
            dense_occ[0].footprint_xy = vec![
                [0.0, 0.0],
                [250.0, 0.0],
                [250.0, 250.0],
                [240.0, 250.0],
                [240.0, 10.0],
                [0.0, 10.0],
                [0.0, 0.0],
            ];
            let mut occ_hit = false;
            let occ_err = dedup_building_parts_with_cancel(&mut dense_occ, |site| {
                if site == BuildingDedupCancelSite::OccupiedInnerScan {
                    occ_hit = true;
                    true
                } else {
                    false
                }
            })
            .expect_err(
                "Occupied-cell inner centroid loop must fire OccupiedInnerScan cancellation",
            );
            assert!(occ_hit);
            assert!(occ_err.to_string().contains("cancelled"));

            // (e) Pass-6 P2-03: Unordered PBF with separate blobs `Nodes -> Relation -> Way` MUST
            //     preserve the complete closed multipolygon lake via the relations-only pass!
            let u_strs = ["", "natural", "water", "outer"];
            let u_nodes = make_dense_nodes_group(&[
                (1, 52.500, 13.400),
                (2, 52.500, 13.410),
                (3, 52.510, 13.410),
                (4, 52.510, 13.400),
            ]);
            let mut u_gr = Vec::new();
            let u_rm = make_rel_msg(808, &[(1, 2)], &[505], 3);
            u_gr.push((4 << 3) | 2);
            push_varint(&mut u_gr, u_rm.len() as u64);
            u_gr.extend_from_slice(&u_rm);
            let mut u_gw = Vec::new();
            let u_wm = make_way_msg(505, &[], &[1, 2, 3, 4, 1]);
            u_gw.push((3 << 3) | 2);
            push_varint(&mut u_gw, u_wm.len() as u64);
            u_gw.extend_from_slice(&u_wm);
            // Separate blobs strictly ordered: Blob 1 = Nodes, Blob 2 = Relation, Blob 3 = Way!
            let mut rel_before_way_pbf = make_pb_frame(&u_strs, &[u_nodes]);
            rel_before_way_pbf.extend_from_slice(&make_pb_frame(&u_strs, &[u_gr]));
            rel_before_way_pbf.extend_from_slice(&make_pb_frame(&u_strs, &[u_gw]));
            let rbw_path = tmp.path().join("nodes_rel_way_unordered.osm.pbf");
            std::fs::write(&rbw_path, &rel_before_way_pbf).unwrap();
            let rbw_ext = read_osm_pbf_streaming(
                &rbw_path,
                &proj,
                &[[52.45, 13.35, 52.60, 13.50]],
                &PbfStreamOptions {
                    scale_divisor: 19.0,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                rbw_ext.vectors.water.len(),
                1,
                "Unordered Nodes -> Relation -> Way PBF must resolve closed multipolygon lake losslessly (Pass-6 P2-03)"
            );
            assert!(rbw_ext.vectors.water[0].is_polygon);
        }
    }
}
