use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{BlobDecode, BlobReader, Element, RelMemberType};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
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
    const EPS2: f64 = 1e-4; // ~1 cm squared in local meters
    fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
    }

    let mut remaining: Vec<Vec<[f64; 2]>> =
        segments.iter().filter(|s| s.len() >= 2).cloned().collect();
    let mut rings = Vec::new();

    while !remaining.is_empty() {
        let mut current = remaining.swap_remove(0);
        while let Some(&start) = current.first() {
            let Some(&end) = current.last() else { break };
            if current.len() >= 4 && dist2(start, end) <= EPS2 {
                break;
            }
            let mut best_match: Option<(usize, bool, f64)> = None;
            for (i, seg) in remaining.iter().enumerate() {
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
    rings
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
    let Some(name) = pick_display_name(tags) else {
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
    const CELL_M: f64 = 100.0;
    let mut part_grid: HashMap<(i32, i32), Vec<[f64; 2]>> = HashMap::new();
    let mut part_count = 0usize;
    for b in buildings.iter() {
        if (b.id & BUILDING_PART_ID_BIT) == 0 || b.footprint_xy.len() < 3 {
            continue;
        }
        let n = b.footprint_xy.len() as f64;
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n;
        let cy = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n;
        let gx = (cx / CELL_M).floor() as i32;
        let gy = (cy / CELL_M).floor() as i32;
        part_grid.entry((gx, gy)).or_default().push([cx, cy]);
        part_count += 1;
    }
    if part_count < 2 {
        return;
    }
    buildings.retain(|b| {
        if (b.id & BUILDING_PART_ID_BIT) != 0 || b.footprint_xy.len() < 3 {
            return true;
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
        let gx0 = (min_x / CELL_M).floor() as i32;
        let gx1 = (max_x / CELL_M).floor() as i32;
        let gy0 = (min_y / CELL_M).floor() as i32;
        let gy1 = (max_y / CELL_M).floor() as i32;
        let mut inside_parts = 0usize;
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                if let Some(cell) = part_grid.get(&(gx, gy)) {
                    for c in cell {
                        if c[0] >= min_x
                            && c[0] <= max_x
                            && c[1] >= min_y
                            && c[1] <= max_y
                            && point_in_poly_2d(c[0], c[1], &b.footprint_xy)
                        {
                            inside_parts += 1;
                            if inside_parts >= 2 {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        true
    });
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
    let surface = tags
        .get("surface")
        .cloned()
        .unwrap_or_else(|| "asphalt".to_string());
    let name = pick_display_name(tags).unwrap_or_default();
    let route_ref = tags
        .get("ref")
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .unwrap_or_default();
    let bridge_structure = tags
        .get("bridge:structure")
        .map(|s| s.trim().to_ascii_lowercase())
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
        raw_use
    };
    let wall_col = tags
        .get("building:colour")
        .map(|s| s.trim().to_ascii_lowercase());
    let roof_col = tags
        .get("roof:colour")
        .map(|s| s.trim().to_ascii_lowercase());
    let combined_color = match (wall_col.as_deref(), roof_col.as_deref()) {
        (Some(w), Some(r)) if !w.is_empty() && !r.is_empty() => format!("wall:{w}|roof:{r}"),
        (Some(w), _) if !w.is_empty() => format!("wall:{w}"),
        (_, Some(r)) if !r.is_empty() => format!("roof:{r}"),
        _ => String::new(),
    };
    let material = tags
        .get("building:material")
        .or_else(|| tags.get("building:facade:material"))
        .or_else(|| tags.get("roof:material"))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let bld_name = pick_display_name(tags).unwrap_or_default();
    let house_no = tags.get("addr:housenumber").map(|s| s.trim()).unwrap_or("");
    let street = tags.get("addr:street").map(|s| s.trim()).unwrap_or("");
    let address = match (house_no.is_empty(), street.is_empty()) {
        (false, false) => format!("{house_no} {street}"),
        (true, false) => street.to_string(),
        _ => String::new(),
    };
    BuildingFeature {
        id,
        height_m,
        min_height_m,
        ground_y: 0.0,
        floors,
        roof_shape: tags
            .get("roof:shape")
            .cloned()
            .unwrap_or_else(|| "flat".to_string()),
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
                    vectors.rails.push(RailFeature {
                        id,
                        electrified: tags.get("electrified").map(|v| v != "no").unwrap_or(false),
                        z_layer: tags
                            .get("layer")
                            .and_then(|v| v.parse::<i8>().ok())
                            .unwrap_or(0),
                        points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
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
    })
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
    let mut place_name = None;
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
        } else if (k == "name:en" || ((k == "int_name" || k == "name") && place_name.is_none()))
            && !v.trim().is_empty()
        {
            place_name = Some(v.trim().to_string());
        } else if (k == "addr:country" || k == "is_in:country_code") && country_code.is_empty() {
            country_code = v.trim().to_string();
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
            poi_kind = Some(("monument", v.to_string()));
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
            crossing_sub = Some(v.trim().to_string());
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
            vectors.rails.push(RailFeature {
                id,
                electrified: tags.get("electrified").map(|v| v != "no").unwrap_or(false),
                z_layer: tags
                    .get("layer")
                    .and_then(|v| v.parse::<i8>().ok())
                    .unwrap_or(0),
                points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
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
    })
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
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary|tertiary_link|residential|unclassified|living_street|service|pedestrian|footway|cycleway|steps\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});way[\"building:part\"]({south},{west},{north},{east});relation[\"building\"]({south},{west},{north},{east});relation[\"building:part\"]({south},{west},{north},{east});way[\"railway\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east});way[\"natural\"~\"water|wood|scrub|heath|bare_rock|sand|beach|glacier|wetland|grassland\"]({south},{west},{north},{east});relation[\"natural\"~\"water|wood|beach|sand\"]({south},{west},{north},{east});way[\"landuse\"~\"forest|farmland|residential|industrial|commercial|retail|railway|meadow|grass|village_green|recreation_ground|cemetery|quarry|vineyard|orchard\"]({south},{west},{north},{east});relation[\"landuse\"~\"forest|industrial|commercial|retail|railway|meadow|grass|village_green|cemetery\"]({south},{west},{north},{east});way[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});relation[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});way[\"barrier\"~\"hedge|fence|wall\"]({south},{west},{north},{east});way[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});relation[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});way[\"place\"=\"square\"]({south},{west},{north},{east});relation[\"place\"=\"square\"]({south},{west},{north},{east});node[\"place\"~\"city|town|village|suburb|quarter|neighbourhood|hamlet\"]({south},{west},{north},{east});node[\"amenity\"~\"fuel|ferry_terminal|fountain|cafe|bicycle_parking|restaurant|bank|pharmacy|cinema|hospital|school|university|theatre|pub\"]({south},{west},{north},{east});node[\"highway\"~\"services|rest_area|bus_stop|crossing\"]({south},{west},{north},{east});node[\"historic\"~\"monument|memorial\"]({south},{west},{north},{east});node[\"tourism\"~\"monument|artwork|hotel|museum\"]({south},{west},{north},{east});node[\"leisure\"=\"playground\"]({south},{west},{north},{east});node[\"shop\"][\"name\"]({south},{west},{north},{east});node[\"shop\"=\"kiosk\"]({south},{west},{north},{east}););(._;>;);out body;"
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

/// Cross-process exclusive filesystem lease for a single canonical `.osm.pbf` extract stem.
/// Serializes downloads, partial-file discards, and finalization across concurrent tasks and
/// separate app instances (P1-5). Shared via `Arc` into every blocking write/checkpoint task so
/// the lock is never released while any mutating I/O remains in flight (P1-5 / P1-7).
struct PbfExtractFileLock {
    file: std::fs::File,
}

impl PbfExtractFileLock {
    fn try_acquire(dest_dir: &Path, stem: &str) -> Result<Self> {
        std::fs::create_dir_all(dest_dir)?;
        let lock_path = pbf_lock_path(dest_dir, stem);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                anyhow::anyhow!("Failed to open PBF lock file {}: {e}", lock_path.display())
            })?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(anyhow::Error::new(PbfLockConflictError(format!(
                    "Another download or partial-cleanup operation is already active for '{stem}'"
                ))))
            }
            Err(std::fs::TryLockError::Error(e)) => anyhow::bail!(
                "Failed to acquire exclusive lock for '{stem}' ({}): {e}",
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

/// Rolling 5-second throughput meter producing smooth MB/s and ETA values without biasing
/// against bytes already present from a resumed partial download.
struct ThroughputMeter {
    started_at: std::time::Instant,
    samples: std::collections::VecDeque<(std::time::Instant, u64)>,
}

impl ThroughputMeter {
    fn new() -> Self {
        let now = std::time::Instant::now();
        let mut samples = std::collections::VecDeque::with_capacity(64);
        samples.push_back((now, 0));
        Self {
            started_at: now,
            samples,
        }
    }

    fn record_and_speed(&mut self, session_bytes: u64) -> f64 {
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

fn compute_eta_seconds(downloaded: u64, total: Option<u64>, speed_bps: f64) -> Option<u64> {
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
                                let _ = dl_tot.fetch_update(
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                    |cur| Some(cur.saturating_sub(chunk_accounted)),
                                );
                                let _ = sess_b.fetch_update(
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                    |cur| Some(cur.saturating_sub(chunk_accounted)),
                                );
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
        if TEST_BLOCK_FINALIZE_ARMED.swap(false, std::sync::atomic::Ordering::SeqCst) {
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
}
